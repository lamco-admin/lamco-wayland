//! PipeWire Thread Manager
//!
//! Manages PipeWire operations on a dedicated thread to handle non-Send types.
//!
//! # Problem Statement
//!
//! PipeWire's Rust bindings use `Rc<>` for internal reference counting and `NonNull<>`
//! for FFI pointers. These types are explicitly `!Send`, meaning Rust's type system
//! prevents them from being transferred across thread boundaries. This creates a
//! fundamental challenge when integrating with async Rust code that expects `Send + Sync`.
//!
//! # Solution: Dedicated Thread Architecture
//!
//! This module implements the industry-standard pattern for non-Send libraries:
//!
//! 1. **Dedicated Thread:** Spawn a `std::thread` that owns all PipeWire types
//! 2. **Thread Confinement:** MainLoop, Context, Core, and Streams never leave this thread
//! 3. **Message Passing:** Commands sent via `std::sync::mpsc` channel
//! 4. **Frame Delivery:** Captured frames sent back via `std::sync::mpsc` channel
//! 5. **Safe Wrapper:** `PipeWireThreadManager` is Send + Sync (via unsafe impl with guarantees)
//!
//! # Architecture
//!
//! ```text
//! Async Runtime (Tokio)       PipeWire Thread (std::thread)
//! ━━━━━━━━━━━━━━━━━━━━       ━━━━━━━━━━━━━━━━━━━━━━━━━━━━
//!
//! PipeWireThreadManager ──Commands──> run_pipewire_main_loop()
//!  (Send + Sync)             │
//!    │                 ├─ MainLoop::new()
//!    │                 ├─ Context::new()
//!    │                 ├─ Core::connect_fd()
//!    │                 │
//!    │                 ├─ Process Commands:
//!    │                 │  ├─ CreateStream
//!    │                 │  ├─ DestroyStream
//!    │                 │  └─ GetStreamState
//!    │                 │
//!    │                 ├─ MainLoop.iterate()
//!    │                 │  └─ Stream callbacks
//!    │                 │    └─ process() extracts frames
//!    │                 │
//!    │ <──────Frames─────────────────────┘
//!    │
//!  recv_frame_timeout()
//! ```
//!
//! # Safety Guarantees
//!
//! The `unsafe impl Send` and `unsafe impl Sync` for `PipeWireThreadManager` are safe because:
//!
//! 1. All PipeWire types are confined to the PipeWire thread
//! 2. No PipeWire types are ever sent across threads
//! 3. Communication uses only Send types (commands and frames)
//! 4. Thread join on Drop ensures cleanup before manager is destroyed
//!
//! # Example
//!
//! ```ignore
//! use lamco_pipewire::{PipeWireThreadManager, PipeWireThreadCommand};
//! use lamco_pipewire::stream::StreamConfig;
//!
//! // Create thread manager with FD from portal
//! let pipewire_fd = 42; // Obtained from lamco-portal
//! let manager = PipeWireThreadManager::new(pipewire_fd)?;
//!
//! // Create a stream (command sent to PipeWire thread)
//! let (response_tx, response_rx) = std::sync::mpsc::sync_channel(1);
//! let config = StreamConfig::new("monitor-0".to_string())
//!   .with_resolution(1920, 1080)
//!   .with_framerate(60);
//!
//! manager.send_command(PipeWireThreadCommand::CreateStream {
//!   stream_id: 1,
//!   node_id: 42,
//!   config,
//! })?;
//!
//! // Receive frames via the channel returned by manager
//! loop {
//!   if let Some(frame) = manager.try_recv_frame() {
//!     println!("Got frame: {}x{}", frame.width, frame.height);
//!     // Process frame...
//!   }
//! }
//! ```
//!
//! # Performance
//!
//! Design targets, not measurements. Nothing in the crate benchmarks them.
//!
//! - **Frame latency:** under 2ms per frame
//! - **Memory usage:** under 100MB per stream
//! - **CPU usage:** under 5% per stream
//! - **Thread overhead:** about 0.5ms per iteration
//! - **Refresh rates:** Sized for up to 144Hz

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc as StdArc, mpsc as std_mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use pipewire::context::ContextBox;
use pipewire::loop_::Timeout;
use pipewire::main_loop::MainLoopBox;
use pipewire::properties::PropertiesBox;
use pipewire::spa::param::video::{VideoFlags, VideoInfoRaw};
use pipewire::spa::param::{ParamType, format_utils};
use pipewire::spa::pod::Pod;
use pipewire::spa::utils::Direction;
use pipewire::stream::{StreamBox, StreamFlags, StreamState};
use tracing::{debug, error, info, trace, warn};

use crate::error::{PipeWireError, Result};
use crate::format::PixelFormat;
use crate::frame::{FrameFlags, VideoFrame};
use crate::orientation::{CopyOrientation, RowOrder, append_rows};
use crate::stream::{PwStreamState, StreamConfig, StreamStateEvent};

/// Longest the PipeWire thread blocks in the loop before checking its command
/// and shutdown channels. Commands (stream create and destroy) only come at
/// connect, resize and rebind, so 20 ms is invisible there.
const COMMAND_POLL: Duration = Duration::from_millis(20);

/// Frame queue sender that wakes the async consumer after every queued frame.
#[derive(Clone)]
struct FrameSender {
    tx: std_mpsc::SyncSender<VideoFrame>,
    ready: StdArc<tokio::sync::Notify>,
}

impl FrameSender {
    fn new(tx: std_mpsc::SyncSender<VideoFrame>) -> (Self, StdArc<tokio::sync::Notify>) {
        let ready = StdArc::new(tokio::sync::Notify::new());
        (
            Self {
                tx,
                ready: StdArc::clone(&ready),
            },
            ready,
        )
    }

    /// The rejected frame is dropped: every caller discards it anyway.
    fn try_send(&self, frame: VideoFrame) -> std::result::Result<(), std_mpsc::TrySendError<()>> {
        self.tx.try_send(frame).map_err(|e| match e {
            std_mpsc::TrySendError::Full(_) => std_mpsc::TrySendError::Full(()),
            std_mpsc::TrySendError::Disconnected(_) => std_mpsc::TrySendError::Disconnected(()),
        })?;
        self.ready.notify_one();
        Ok(())
    }
}

/// A cached mmap base pointer for a DMA-BUF FD.
///
/// Wrapped so the cache can be held behind a lock that is `Send`: the stream
/// callbacks that read frames and the code that destroys streams and unmaps
/// both reach it.
#[derive(Clone, Copy)]
struct CachedMmap(NonNull<libc::c_void>);

// SAFETY: the wrapped pointer refers to a `MAP_SHARED` mapping, which is valid
// across threads. Every access to the map holding it is serialized by the
// `Mutex` in `DmaBufCache`, and the mapping is only `munmap`ped under that same
// lock, so the pointer is never used after it has been unmapped.
unsafe impl Send for CachedMmap {}

/// DMA-BUF mmap cache: FD -> (mapped pointer, size).
///
/// `Arc<Mutex<…>>`, not `Rc<RefCell<…>>`: which thread calls `process()` is
/// PipeWire's choice (the main loop today, since the stream is connected
/// without `RT_PROCESS`), so every access stays synchronized.
type DmaBufCache = StdArc<parking_lot::Mutex<HashMap<RawFd, (CachedMmap, usize)>>>;

/// Commands sent to the PipeWire thread
pub enum PipeWireThreadCommand {
    /// Create and connect a stream to a PipeWire node
    CreateStream {
        stream_id: u32,
        node_id: u32,
        config: StreamConfig,
        /// Response channel
        response_tx: std_mpsc::SyncSender<Result<()>>,
    },

    /// Destroy a stream
    DestroyStream {
        stream_id: u32,
        response_tx: std_mpsc::SyncSender<Result<()>>,
    },

    /// Get stream state
    GetStreamState {
        stream_id: u32,
        response_tx: std_mpsc::SyncSender<Option<StreamState>>,
    },

    /// Turn DMA-BUF passthrough (and keeping the buffers, see [`StreamConfig::hold_buffers`]) on or
    /// off for a stream that is running, and renegotiate the layouts it offers. `Some(layouts)`
    /// hands DMA-BUFs over in those layouts; `None` goes back to copying pixels, in linear
    /// layouts the CPU can read. The switch itself takes effect from the next frame.
    SetDmabufLane {
        stream_id: u32,
        modifiers: Option<Vec<u64>>,
    },

    /// Publish `SPA_PARAM_Tag` back toward the producer.
    ///
    /// A consumer states a preference this way: Mutter, for example, reads
    /// `org.gnome.preferred-scale` off the stream and uses it to pick the
    /// virtual monitor's scale. The pod is built on the caller's side and the
    /// stream is updated here, because `update_params` has to run on the
    /// PipeWire thread.
    SetStreamTags {
        stream_id: u32,
        items: Vec<(String, String)>,
        response_tx: std_mpsc::SyncSender<Result<()>>,
    },

    /// Shutdown the PipeWire thread
    Shutdown,
}

/// Stream data managed on PipeWire thread
///
/// Some fields are prepared for future functionality (metrics, stats).
#[allow(dead_code)]
struct ManagedStream {
    /// Stream ID
    id: u32,

    /// PipeWire stream (lives on PipeWire thread only)
    /// SAFETY: 'static lifetime is safe because we manually enforce drop order:
    /// streams are cleared before core is dropped in run_pipewire_main_loop().
    stream: StreamBox<'static>,

    /// Stream event listener (must be kept alive)
    _listener: pipewire::stream::StreamListener<()>,

    /// Configuration
    config: StreamConfig,

    /// Current state
    state: StreamState,

    /// Frame counter
    frame_count: u64,

    /// Frame channel for sending captured frames
    frame_tx: FrameSender,

    /// The buffers this stream keeps for its consumer (see [`crate::hold`])
    holds: crate::hold::Holds,

    /// Whether the stream asks for PipeWire explicit sync, and the check that turns it off
    sync_policy: StdArc<crate::explicit_sync::SyncPolicy>,

    /// Whether frames go out as DMA-BUFs, read by the process callback on every frame.
    passthrough: StdArc<AtomicBool>,
}

/// Switches DMA-BUF passthrough for a manager's streams from any thread.
///
/// A handle on the PipeWire thread's command queue, so it can be called from a synchronous
/// closure and kept after the manager has moved. It does nothing once the thread has gone.
#[derive(Clone)]
pub struct DmabufSwitch {
    command_tx: std_mpsc::SyncSender<PipeWireThreadCommand>,
}

impl DmabufSwitch {
    /// Turns passthrough on, offering `modifiers`, or off for `stream_id`; see
    /// [`PipeWireThreadManager::set_dmabuf_lane`].
    pub fn set(&self, stream_id: u32, modifiers: Option<Vec<u64>>) {
        if let Err(e) = self
            .command_tx
            .try_send(PipeWireThreadCommand::SetDmabufLane { stream_id, modifiers })
        {
            debug!("Stream {stream_id}: the passthrough switch didn't reach the PipeWire thread: {e}");
        }
    }
}

/// PipeWire thread manager
///
/// Manages a dedicated thread that runs the PipeWire MainLoop and handles
/// all PipeWire API operations. Communicates with async code via channels.
pub struct PipeWireThreadManager {
    /// Thread handle
    thread_handle: Option<JoinHandle<()>>,

    /// Command channel sender
    command_tx: std_mpsc::SyncSender<PipeWireThreadCommand>,

    /// Frame channel receiver
    frame_rx: std_mpsc::Receiver<VideoFrame>,

    /// Signalled after each frame lands in `frame_rx`; see `frame_notify()`.
    frame_ready: StdArc<tokio::sync::Notify>,

    /// Stream state event receiver (state changes from PipeWire callbacks)
    state_event_rx: std_mpsc::Receiver<StreamStateEvent>,

    /// Shutdown flag
    shutdown_tx: Option<std_mpsc::SyncSender<()>>,

    /// Shutdown gate for the direct-frame-adapter path. None when using the
    /// regular PipeWire main loop (which uses `shutdown_tx` instead). The
    /// adapter thread polls this flag and exits its recv_timeout loop when
    /// set — see `new_direct()` for the rationale.
    direct_shutdown_flag: Option<StdArc<AtomicBool>>,

    /// Running count of buffers the producer marked SPA_CHUNK_FLAG_CORRUPTED.
    /// Corrupted buffers usually carry size 0, so they are dropped before a
    /// frame is built and are otherwise invisible to consumers: a compositor
    /// emitting nothing but corrupted buffers looks exactly like an idle
    /// desktop. Sampling this counter separates the two.
    corrupted_buffers: StdArc<AtomicU64>,
    /// Tags the producer last published on the stream (`SPA_PARAM_Tag`).
    stream_tags: StdArc<parking_lot::RwLock<crate::tags::StreamTags>>,
    /// The gate streams created from now on consult before copying a frame;
    /// see [`PipeWireThreadManager::set_frame_gate`].
    frame_gate: StdArc<parking_lot::RwLock<Option<crate::gate::FrameGate>>>,
    /// Whether streams created from now on reuse their frames' pixel buffers;
    /// see [`PipeWireThreadManager::set_frame_buffer_reuse`].
    frame_buffer_reuse: StdArc<AtomicBool>,
    /// The row order every stream's copy writes; see
    /// [`PipeWireThreadManager::copy_orientation`].
    copy_orientation: CopyOrientation,
}

impl PipeWireThreadManager {
    /// Create and start PipeWire thread manager
    ///
    /// # Arguments
    ///
    /// * `fd` - File descriptor from portal
    ///
    /// # Returns
    ///
    /// A new PipeWireThreadManager with running thread
    ///
    /// # Errors
    ///
    /// Returns error if thread creation fails
    pub fn new(fd: RawFd) -> Result<Self> {
        info!("Creating PipeWire thread manager for FD {}", fd);

        // Create channels for commands and frames
        // Using std::sync::mpsc (not tokio) because PipeWire thread is not async
        let (command_tx, command_rx) = std_mpsc::sync_channel::<PipeWireThreadCommand>(100);
        // Frame channel: increased from 64 to 256 to handle burst traffic
        // At 60 FPS capture / 30 FPS target = 2:1 ratio needs buffer
        let (frame_tx, frame_rx) = std_mpsc::sync_channel::<VideoFrame>(256);
        let (frame_tx, frame_ready) = FrameSender::new(frame_tx);
        // State event channel for health monitoring (bounded to prevent unbounded growth)
        let (state_event_tx, state_event_rx) = std_mpsc::sync_channel::<StreamStateEvent>(256);
        let (shutdown_tx, shutdown_rx) = std_mpsc::sync_channel::<()>(1);

        let corrupted_buffers = StdArc::new(AtomicU64::new(0));
        let corrupted_for_thread = StdArc::clone(&corrupted_buffers);
        let stream_tags: StdArc<parking_lot::RwLock<crate::tags::StreamTags>> =
            StdArc::new(parking_lot::RwLock::new(crate::tags::StreamTags::default()));
        let tags_for_thread = StdArc::clone(&stream_tags);
        let frame_gate = StdArc::new(parking_lot::RwLock::new(None));
        let gate_for_thread = StdArc::clone(&frame_gate);
        let frame_buffer_reuse = StdArc::new(AtomicBool::new(false));
        let reuse_for_thread = StdArc::clone(&frame_buffer_reuse);
        let copy_orientation = CopyOrientation::default();
        let orientation_for_thread = copy_orientation.clone();

        // Spawn dedicated PipeWire thread
        let thread_handle = thread::Builder::new()
            .name("pipewire-main".to_string())
            .spawn(move || {
                run_pipewire_main_loop(
                    fd,
                    command_rx,
                    frame_tx,
                    state_event_tx,
                    shutdown_rx,
                    corrupted_for_thread,
                    tags_for_thread,
                    gate_for_thread,
                    reuse_for_thread,
                    orientation_for_thread,
                );
            })
            .map_err(|e| PipeWireError::InitializationFailed(format!("Thread spawn failed: {}", e)))?;

        info!("PipeWire thread started successfully");

        Ok(Self {
            thread_handle: Some(thread_handle),
            command_tx,
            frame_rx,
            frame_ready,
            state_event_rx,
            shutdown_tx: Some(shutdown_tx),
            direct_shutdown_flag: None,
            corrupted_buffers,
            stream_tags,
            frame_gate,
            frame_buffer_reuse,
            copy_orientation,
        })
    }

    /// Let the consumer decline frames of streams created after this call,
    /// before their pixels are copied; see [`crate::gate`].
    pub fn set_frame_gate(&self, gate: crate::gate::FrameGate) {
        *self.frame_gate.write() = Some(gate);
    }

    /// Choose whether streams created after this call reuse their frames' pixel buffers.
    ///
    /// Off by default: each CPU-copied frame then gets a newly allocated buffer that belongs to
    /// the consumer alone.
    /// When on, a stream keeps the last few buffers it handed out (four) and copies the next
    /// frame into one no frame still holds, so in steady state capture allocates nothing per
    /// frame.
    /// That matters on glibc, which keeps a buffer freed on another thread in the allocating
    /// thread's arena, so a long session's resident memory otherwise keeps its freed frames.
    ///
    /// With reuse on, a frame's [`FrameBuffer::Memory`](crate::frame::FrameBuffer::Memory) `Arc`
    /// is shared with the stream that captured it.
    /// `Arc::try_unwrap` and `Arc::get_mut` on it fail, `Arc::make_mut` copies the frame, and the
    /// stream holds up to four frame-sized buffers for as long as it runs.
    /// A consumer that keeps frames alive longer than it needs them makes the stream allocate,
    /// as it would with reuse off.
    /// DMA-BUF frames passed through without a copy are unaffected.
    pub fn set_frame_buffer_reuse(&self, enabled: bool) {
        self.frame_buffer_reuse.store(enabled, Ordering::Release);
    }

    /// The handle that says which way up this manager's streams write their copies.
    ///
    /// A consumer that has found its memory frames arrive bottom-up sets it to
    /// [`FrameTransform::VerticalFlip`](lamco_frame_orientation::FrameTransform::VerticalFlip),
    /// and from the next frame the copy out of PipeWire's buffer writes the rows in reverse
    /// order, at the cost of the copy it already makes. Each frame reports what its copy did
    /// in [`VideoFrame::applied`]. Until it is set the copy is unchanged.
    ///
    /// DMA-BUF frames passed through without a copy are unaffected, and so are frames from a
    /// direct channel, which this crate doesn't copy.
    pub fn copy_orientation(&self) -> CopyOrientation {
        self.copy_orientation.clone()
    }

    /// Create a direct-channel frame source (no PipeWire thread).
    ///
    /// Used when the capture backend provides frames through a direct channel
    /// instead of PipeWire (e.g., portal-generic with in-process screencopy).
    /// The frame receiver is adapted to produce `VideoFrame` objects.
    pub fn new_direct(raw_rx: std_mpsc::Receiver<crate::frame::RawFrameData>, width: u32, height: u32) -> Self {
        Self::new_direct_gated(raw_rx, width, height, None)
    }

    /// [`Self::new_direct`], with a gate that declines frames the consumer
    /// doesn't want before they are queued for it. The source has already
    /// copied the pixels by then, so this saves the work downstream of the
    /// channel, not the capture itself.
    pub fn new_direct_gated(
        raw_rx: std_mpsc::Receiver<crate::frame::RawFrameData>,
        width: u32,
        height: u32,
        gate: Option<crate::gate::FrameGate>,
    ) -> Self {
        use std::sync::Arc;
        use std::time::SystemTime;

        let (frame_tx, frame_rx) = std_mpsc::sync_channel::<VideoFrame>(256);
        let (frame_tx, frame_ready) = FrameSender::new(frame_tx);
        let (state_event_tx, state_event_rx) = std_mpsc::sync_channel::<StreamStateEvent>(256);
        let (command_tx, _command_rx) = std_mpsc::sync_channel::<PipeWireThreadCommand>(1);
        // Dedicated shutdown flag for the direct-frame-adapter thread. The
        // PipeWire-backed manager has a shutdown channel; the direct path
        // previously had neither, so the adapter blocked on raw_rx.recv()
        // until the upstream sender was dropped — which never happened on
        // SIGINT because nothing in the shutdown path closed it. Result:
        // the process kept running and dropping frames for minutes after
        // the visible shutdown sequence finished.
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let shutdown_flag_thread = Arc::clone(&shutdown_flag);
        // Notify path: the manager flips the flag, then puts a unit on this
        // channel. The adapter loops on recv_timeout so it wakes on the next
        // iteration to check the flag, but the explicit signal lets a
        // currently-blocked recv return promptly.
        let (notify_shutdown_tx, notify_shutdown_rx) = std_mpsc::sync_channel::<()>(1);

        // Send initial Streaming state event
        let _ = state_event_tx.try_send(StreamStateEvent {
            stream_id: 0,
            state: PwStreamState::Streaming,
        });

        // Spawn converter thread that reads RawFrameData → VideoFrame
        let thread_handle = thread::Builder::new()
            .name("direct-frame-adapter".to_string())
            .spawn(move || {
                let mut frame_count: u64 = 0;
                info!("Direct frame adapter thread started");
                let mut drops_since_log: u64 = 0;
                let mut total_drops: u64 = 0;
                let mut last_drop_log = std::time::Instant::now();
                // Production-rate heartbeat: symmetric to the drop log so the
                // operator can compare ingress (frames received from PipeWire)
                // against egress drops in one place.
                let mut last_rate_log = std::time::Instant::now();
                let mut frames_in_window: u64 = 0;
                let gate_sampler = gate.as_ref().map(crate::gate::FrameGate::sampler);
                loop {
                    if shutdown_flag_thread.load(Ordering::Acquire) {
                        info!("Direct frame adapter received shutdown — exiting loop");
                        break;
                    }
                    // Drain any pending notify signal so it doesn't accumulate.
                    let _ = notify_shutdown_rx.try_recv();
                    let raw = match raw_rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(r) => r,
                        Err(std_mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                            info!("Direct frame adapter: upstream raw_rx disconnected");
                            break;
                        }
                    };
                    // A frame carrying a new pointer image always goes: The source sends
                    // it once.
                    let new_image = raw.cursor.as_ref().is_some_and(|cursor| cursor.bitmap.is_some());
                    let position = raw.cursor.as_ref().map(|c| (c.id, c.position.0, c.position.1));
                    if gate_sampler
                        .as_ref()
                        .is_some_and(|sampler| !sampler.admit(position) && !new_image)
                    {
                        continue;
                    }
                    frame_count += 1;
                    frames_in_window += 1;
                    if last_rate_log.elapsed() >= Duration::from_secs(10) {
                        debug!(
                            frames_in_last_10s = frames_in_window,
                            frames_total = frame_count,
                            drops_total = total_drops,
                            "Direct frame adapter ingress rate"
                        );
                        frames_in_window = 0;
                        last_rate_log = std::time::Instant::now();
                    }
                    // Nanoseconds on `CLOCK_MONOTONIC`, as a PipeWire buffer header gives them.
                    let pts = raw
                        .presentation_time
                        .or_else(monotonic_now)
                        .and_then(|time| u64::try_from(time.as_nanos()).ok())
                        .unwrap_or(0);
                    // The same two forms the PipeWire path gives a frame's damage in.
                    let damage_regions = raw
                        .damage
                        .iter()
                        .map(|d| crate::ffi::DamageRegion::new(d.x, d.y, d.width, d.height))
                        .collect();
                    let mut flags = crate::frame::FrameFlags::new();
                    if raw.cursor_only {
                        flags.set_corrupted();
                    }
                    let frame = VideoFrame {
                        frame_id: frame_count,
                        pts,
                        dts: pts,
                        duration: 33_333_333,
                        width: raw.width.unwrap_or(width),
                        height: raw.height.unwrap_or(height),
                        stride: raw.stride.unwrap_or(width * 4),
                        format: raw.format.unwrap_or(PixelFormat::BGRx),
                        // A single raw_rx channel can multiplex frames from several
                        // upstream streams (a multi-monitor direct-channel source):
                        // use the caller-supplied identity when given. Falls back to
                        // 0 for sources with no per-stream identity to give, which is
                        // also correct for the single-stream case.
                        monitor_index: raw.monitor_index.unwrap_or(0),
                        buffer: match raw.dmabuf {
                            Some(descriptor) => crate::frame::FrameBuffer::DmaBuf(descriptor),
                            None => crate::frame::FrameBuffer::Memory(Arc::new(raw.data)),
                        },
                        capture_time: SystemTime::now(),
                        damage_regions,
                        meta: crate::meta::BufferMeta {
                            damage: raw.damage,
                            cursor: raw.cursor,
                            cursor_only_update: raw.cursor_only,
                            ..crate::meta::BufferMeta::default()
                        },
                        flags,
                    };
                    if frame_tx.try_send(frame).is_err() {
                        // Downstream channel full: the display handler is not
                        // draining fast enough. Drop the frame. Rate-limit the
                        // log so a sustained burst doesn't flood, but keep an
                        // accurate counter so operators can see the magnitude.
                        drops_since_log += 1;
                        total_drops += 1;
                        if last_drop_log.elapsed() >= Duration::from_secs(1) {
                            warn!(
                                drops_in_last_second = drops_since_log,
                                drops_total = total_drops,
                                "Direct frame adapter dropping frames — downstream channel full",
                            );
                            drops_since_log = 0;
                            last_drop_log = std::time::Instant::now();
                        }
                    }
                }
                info!(frame_count, total_drops, "Direct frame adapter thread exited");
            })
            .expect("Failed to spawn direct frame adapter thread");

        Self {
            thread_handle: Some(thread_handle),
            command_tx,
            frame_rx,
            frame_ready,
            state_event_rx,
            shutdown_tx: Some(notify_shutdown_tx),
            direct_shutdown_flag: Some(shutdown_flag),
            // The direct path never sees SPA chunks, so this stays at zero.
            corrupted_buffers: StdArc::new(AtomicU64::new(0)),
            stream_tags: StdArc::new(parking_lot::RwLock::new(crate::tags::StreamTags::default())),
            frame_gate: StdArc::new(parking_lot::RwLock::new(None)),
            // The direct path copies no frames, so there is nothing to reuse.
            frame_buffer_reuse: StdArc::new(AtomicBool::new(false)),
            // Nor a copy to fold a row reversal into.
            copy_orientation: CopyOrientation::default(),
        }
    }

    /// Send a command to the PipeWire thread
    ///
    /// # Arguments
    ///
    /// * `command` - Command to execute
    ///
    /// # Errors
    ///
    /// Returns error if command cannot be sent (thread died)
    pub fn send_command(&self, command: PipeWireThreadCommand) -> Result<()> {
        self.command_tx
            .send(command)
            .map_err(|_| PipeWireError::ThreadCommunicationFailed("Command send failed".to_string()))
    }

    /// Try to receive a frame (non-blocking)
    ///
    /// # Returns
    ///
    /// Some(VideoFrame) if a frame is available, None otherwise
    pub fn try_recv_frame(&self) -> Option<VideoFrame> {
        self.frame_rx.try_recv().ok()
    }

    /// Signalled after each queued frame, so an async consumer can await
    /// `notified()` once `try_recv_frame()` comes back empty instead of
    /// polling. The permit is kept when nobody is waiting, so a frame that
    /// lands between the drain and the await still wakes the consumer.
    pub fn frame_notify(&self) -> StdArc<tokio::sync::Notify> {
        StdArc::clone(&self.frame_ready)
    }

    /// Total buffers seen with `SPA_CHUNK_FLAG_CORRUPTED` since the manager
    /// started, across all streams.
    ///
    /// Most corrupted buffers carry `chunk->size == 0` and are dropped before
    /// a `VideoFrame` exists, so they never reach `try_recv_frame`. A consumer
    /// that sees no frames can sample this to tell "compositor has nothing new
    /// to send" (counter flat) from "compositor is producing only corrupted
    /// buffers" (counter climbing), which is the observable signature of the
    /// Mutter direct-scanout screencast freeze, GNOME/mutter#3903.
    pub fn corrupted_buffer_count(&self) -> u64 {
        self.corrupted_buffers.load(Ordering::Relaxed)
    }

    /// Tags the producer last published on the stream (`SPA_PARAM_Tag`).
    ///
    /// A snapshot of live state: the producer republishes the whole set when
    /// anything changes, and the values describe the stream as it is now. Do
    /// not cache the result past the stream it came from.
    ///
    /// Empty until the producer publishes tags, and empty for producers that
    /// never do.
    pub fn stream_tags(&self) -> crate::tags::StreamTags {
        self.stream_tags.read().clone()
    }

    /// Publish tags back toward the producer.
    ///
    /// This is how a consumer states a preference rather than only observing
    /// one: Mutter reads `org.gnome.preferred-scale` off the stream and uses it
    /// to choose the virtual monitor's scale. Values are strings on the wire,
    /// so numeric preferences are formatted by the caller.
    ///
    /// Blocks until the PipeWire thread has applied the update, because
    /// `update_params` has to run there.
    ///
    /// # Errors
    ///
    /// Returns an error if the stream is unknown, the pod cannot be built, the
    /// update is rejected, or the PipeWire thread is gone.
    pub fn set_stream_tags(&self, stream_id: u32, items: Vec<(String, String)>) -> Result<()> {
        let (response_tx, response_rx) = std_mpsc::sync_channel(1);
        self.send_command(PipeWireThreadCommand::SetStreamTags {
            stream_id,
            items,
            response_tx,
        })?;
        response_rx.recv().map_err(|_| {
            PipeWireError::ThreadCommunicationFailed("PipeWire thread dropped the tag response".to_string())
        })?
    }

    /// Switches a running stream between handing the consumer DMA-BUFs in the layouts `modifiers`
    /// names and copying their pixels (`None`).
    ///
    /// The stream must have been created with `use_dmabuf`; a producer that sends no DMA-BUFs
    /// is unaffected. Frames already sent stay valid. The producer renegotiates the layout, so
    /// the first frames after a switch may be skipped.
    ///
    /// # Errors
    ///
    /// Returns an error if the PipeWire thread is gone.
    pub fn set_dmabuf_lane(&self, stream_id: u32, modifiers: Option<Vec<u64>>) -> Result<()> {
        self.send_command(PipeWireThreadCommand::SetDmabufLane { stream_id, modifiers })
    }

    /// A handle that switches passthrough without holding the manager.
    pub fn dmabuf_switch(&self) -> DmabufSwitch {
        DmabufSwitch {
            command_tx: self.command_tx.clone(),
        }
    }

    /// Try to receive a stream state event (non-blocking)
    ///
    /// Returns the next state change event if one is available.
    pub fn try_recv_state_event(&self) -> Option<StreamStateEvent> {
        self.state_event_rx.try_recv().ok()
    }

    /// Drain all pending stream state events
    ///
    /// Returns all queued state change events, useful for batch processing
    /// in a frame loop. Events are ordered chronologically.
    pub fn drain_state_events(&self) -> Vec<StreamStateEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.state_event_rx.try_recv() {
            events.push(event);
        }
        events
    }

    /// Receive a frame (blocking with timeout)
    ///
    /// # Arguments
    ///
    /// * `timeout` - Maximum time to wait for a frame
    ///
    /// # Returns
    ///
    /// Some(VideoFrame) if received within timeout, None otherwise
    pub fn recv_frame_timeout(&self, timeout: Duration) -> Option<VideoFrame> {
        self.frame_rx.recv_timeout(timeout).ok()
    }

    /// Shutdown the PipeWire thread gracefully
    pub fn shutdown(&mut self) -> Result<()> {
        info!("Shutting down PipeWire thread");

        // Direct-channel adapter path: flip the AtomicBool so the adapter
        // loop exits on its next recv_timeout cycle (≤250ms). The notify
        // signal below wakes it immediately if it's currently blocked.
        // Without this, the adapter would block on raw_rx.recv() until
        // upstream closed — observed in the field as a 4-minute zombie
        // after SIGINT completed its visible shutdown sequence.
        if let Some(flag) = self.direct_shutdown_flag.take() {
            flag.store(true, Ordering::Release);
        }

        // Send shutdown command. If this fails, the receiver has already
        // exited (its main loop returned and dropped command_rx) — which is
        // benign and means we'll use the dedicated shutdown_tx path below.
        // Logged at DEBUG (not WARN) because it's a normal race, not a fault.
        if let Err(e) = self.send_command(PipeWireThreadCommand::Shutdown) {
            debug!(
                "PipeWire command_rx already closed (thread exited first): {} — falling back to shutdown_tx signal",
                e
            );
        }

        // Signal shutdown via dedicated channel (PipeWire main loop path)
        // or notify the direct-channel adapter to break out of recv_timeout.
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.try_send(());
        }

        // Wait for thread to finish (with timeout)
        if let Some(handle) = self.thread_handle.take()
            && handle.join().is_err()
        {
            error!("PipeWire thread panicked during shutdown");
            return Err(PipeWireError::ThreadPanic("Thread panicked".to_string()));
        }

        info!("PipeWire thread shut down successfully");
        Ok(())
    }
}

impl Drop for PipeWireThreadManager {
    fn drop(&mut self) {
        debug!("Dropping PipeWireThreadManager");
        let _ = self.shutdown();
    }
}

/// Main loop function that runs on the dedicated PipeWire thread
///
/// This function owns all PipeWire types (MainLoop, Context, Core, Streams)
/// and processes commands from the async runtime.
fn run_pipewire_main_loop(
    fd: RawFd,
    command_rx: std_mpsc::Receiver<PipeWireThreadCommand>,
    frame_tx: FrameSender,
    state_event_tx: std_mpsc::SyncSender<StreamStateEvent>,
    shutdown_rx: std_mpsc::Receiver<()>,
    corrupted_buffers: StdArc<AtomicU64>,
    stream_tags: StdArc<parking_lot::RwLock<crate::tags::StreamTags>>,
    frame_gate: StdArc<parking_lot::RwLock<Option<crate::gate::FrameGate>>>,
    frame_buffer_reuse: StdArc<AtomicBool>,
    copy_orientation: CopyOrientation,
) {
    info!("PipeWire main loop thread started");

    // Initialize PipeWire library. Shared acquire — see crate::pw_lifecycle
    // for why this goes through the shared acquire()/release() pair instead
    // of pipewire::init() directly.
    crate::pw_lifecycle::acquire();

    // Create main loop
    let main_loop = match MainLoopBox::new(None) {
        Ok(ml) => ml,
        Err(e) => {
            error!("Failed to create MainLoop: {}", e);
            return;
        }
    };

    // Create context (0.9 API: takes &Loop reference + optional properties)
    let context = match ContextBox::new(main_loop.loop_(), None) {
        Ok(ctx) => ctx,
        Err(e) => {
            error!("Failed to create Context: {}", e);
            return;
        }
    };

    // Connect core using portal FD
    info!("Connecting PipeWire Core to Portal FD {}", fd);
    // SAFETY: The FD was provided by XDG Desktop Portal via lamco-portal.
    // We take exclusive ownership - the FD is not used anywhere else.
    let owned_fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let core = match context.connect_fd(owned_fd, None) {
        Ok(c) => {
            info!("Core.connect_fd() succeeded");
            c
        }
        Err(e) => {
            error!("Failed to connect Core with FD {}: {}", fd, e);
            return;
        }
    };

    info!("PipeWire Core connected successfully to Portal FD {}", fd);
    info!("This is a PRIVATE PipeWire connection - node IDs only valid on this FD");

    // Stream storage (all streams live on this thread)
    let mut streams: HashMap<u32, ManagedStream> = HashMap::new();

    // DMA-BUF mmap cache: Maps FD -> (ptr, size) to avoid remapping every frame
    // Arc<Mutex<>>: process() and stream destroy both run on this main-loop
    // thread now that the stream has no RT_PROCESS, and the lock keeps the cache
    // correct if PipeWire ever calls process() from another thread.
    let dmabuf_mmap_cache: DmaBufCache = StdArc::new(parking_lot::Mutex::new(HashMap::new()));

    // Main event loop
    let mut loop_iterations = 0u64;
    'main: loop {
        loop_iterations += 1;

        // Log periodic heartbeat
        if loop_iterations.is_multiple_of(1000) {
            info!(
                "PipeWire main loop heartbeat: {} iterations, {} streams active",
                loop_iterations,
                streams.len()
            );
        }

        // Process all pending commands
        while let Ok(command) = command_rx.try_recv() {
            match command {
                PipeWireThreadCommand::CreateStream {
                    stream_id,
                    node_id,
                    config,
                    response_tx,
                } => {
                    info!(
                        " CreateStream command received: stream_id={}, node_id={}",
                        stream_id, node_id
                    );
                    info!(
                        "  Config: {}x{} @ {}fps, dmabuf={}, buffers={}",
                        config.width, config.height, config.framerate, config.use_dmabuf, config.buffer_count
                    );

                    let result = create_stream_on_thread(
                        stream_id,
                        node_id,
                        &core,
                        config,
                        frame_tx.clone(),
                        state_event_tx.clone(),
                        StdArc::clone(&dmabuf_mmap_cache),
                        StdArc::clone(&corrupted_buffers),
                        StdArc::clone(&stream_tags),
                        frame_gate.read().clone(),
                        if frame_buffer_reuse.load(Ordering::Acquire) {
                            crate::frame_pool::FRAME_POOL_CAPACITY
                        } else {
                            0
                        },
                        copy_orientation.clone(),
                    );

                    match result {
                        Ok(managed_stream) => {
                            info!("Storing stream {} in active streams map", stream_id);
                            streams.insert(stream_id, managed_stream);
                            let _ = response_tx.send(Ok(()));
                            info!(
                                " Stream {} fully created - now in streams map (total: {} streams)",
                                stream_id,
                                streams.len()
                            );
                        }
                        Err(e) => {
                            error!("Failed to create stream {}: {}", stream_id, e);
                            let _ = response_tx.send(Err(e));
                        }
                    }
                }

                PipeWireThreadCommand::DestroyStream { stream_id, response_tx } => {
                    debug!("Destroying stream {}", stream_id);

                    if let Some(managed_stream) = streams.remove(&stream_id) {
                        // Clean up any DMA-BUF mmaps associated with this stream.
                        // try_lock avoids a panic if a process callback is currently
                        // borrowing the cache (reentrant PipeWire dispatch).
                        if let Some(mut cache) = dmabuf_mmap_cache.try_lock() {
                            for (fd, (ptr, size)) in cache.drain() {
                                // SAFETY: ptr and size were recorded when mmap succeeded.
                                // drain() ensures we process each entry exactly once.
                                unsafe {
                                    use nix::sys::mman::munmap;
                                    if let Err(e) = munmap(ptr.0, size) {
                                        warn!("Failed to munmap DMA-BUF FD={}: {}", fd, e);
                                    }
                                }
                                debug!("Unmapped DMA-BUF cache entry for FD={}", fd);
                            }
                        } else {
                            warn!("DMA-BUF cache busy during stream destroy, skipping cleanup");
                        }

                        // Stream is dropped here.
                        drop(managed_stream);

                        // #57: the command drain loop (`while let Ok(command) =
                        // command_rx.try_recv()`) processes queued commands
                        // back-to-back with no `loop.iterate()` between them, so a
                        // Destroy immediately followed by a Create never lets the
                        // PipeWire server release the old node first. Pump the loop a
                        // bounded number of times so the teardown is processed
                        // server-side before we report success and the next command
                        // (e.g. CreateStream) runs.
                        let loop_ref = main_loop.loop_();
                        for _ in 0..10 {
                            loop_ref.iterate(Timeout::None);
                            std::thread::sleep(Duration::from_millis(2));
                        }

                        let _ = response_tx.send(Ok(()));
                        info!("Stream {} destroyed, DMA-BUF cache cleared", stream_id);
                    } else {
                        let _ = response_tx.send(Err(PipeWireError::StreamNotFound(stream_id)));
                    }
                }

                PipeWireThreadCommand::GetStreamState { stream_id, response_tx } => {
                    // StreamState doesn't implement Clone, so we match and reconstruct
                    let state = streams.get(&stream_id).map(|s| match &s.state {
                        StreamState::Error(msg) => StreamState::Error(msg.clone()),
                        StreamState::Unconnected => StreamState::Unconnected,
                        StreamState::Connecting => StreamState::Connecting,
                        StreamState::Paused => StreamState::Paused,
                        StreamState::Streaming => StreamState::Streaming,
                    });
                    let _ = response_tx.send(state);
                }

                PipeWireThreadCommand::SetDmabufLane { stream_id, modifiers } => {
                    let Some(managed) = streams.get_mut(&stream_id) else {
                        debug!("Stream {stream_id}: no such stream for the passthrough switch");
                        continue;
                    };
                    let sync_before = managed.sync_policy.wanted(managed.passthrough.load(Ordering::Acquire));
                    managed.passthrough.store(modifiers.is_some(), Ordering::Release);
                    let sync_after = managed.sync_policy.wanted(modifiers.is_some());
                    let layouts = modifiers.unwrap_or_else(crate::stream::linear_modifiers);
                    // Explicit sync is asked for with the buffers, so turning it on or off renegotiates too.
                    if layouts == managed.config.dmabuf_modifiers && sync_before == sync_after {
                        continue;
                    }
                    managed.config.dmabuf_modifiers = layouts;
                    if !managed.config.use_dmabuf {
                        continue;
                    }
                    offer_formats_again(managed);
                }

                PipeWireThreadCommand::SetStreamTags {
                    stream_id,
                    items,
                    response_tx,
                } => {
                    let result = (|| {
                        let managed = streams
                            .get(&stream_id)
                            .ok_or(PipeWireError::StreamNotFound(stream_id))?;
                        let bytes = crate::tags::build_tag_pod(crate::tags::TagDirection::Input, &items)?;
                        let pod = Pod::from_bytes(&bytes).ok_or_else(|| {
                            PipeWireError::InvalidParameter("serialized tag pod was not a valid pod".to_string())
                        })?;
                        managed.stream.update_params(&mut [pod]).map_err(|e| {
                            PipeWireError::InvalidParameter(format!("update_params for tags failed: {e}"))
                        })?;
                        debug!("Stream {stream_id}: published {} tag(s) upstream", items.len());
                        Ok(())
                    })();
                    let _ = response_tx.send(result);
                }

                PipeWireThreadCommand::Shutdown => {
                    info!("Shutdown command received");
                    break 'main;
                }
            }
        }

        // Check for shutdown signal
        if shutdown_rx.try_recv().is_ok() {
            info!("Shutdown signal received");
            break 'main;
        }

        // Block in the loop until PipeWire has something for us, but come back
        // within COMMAND_POLL to pick up queued commands and shutdown. A
        // non-blocking iterate plus a fixed sleep woke this thread 200 times a
        // second on an idle desktop; waiting in iterate() costs no latency,
        // since it returns as soon as an event arrives.
        // A stream with no new frames never runs process(), so buffers its consumer has finished
        // with are given back here as well.
        for managed in streams.values() {
            if managed.sync_policy.take_renegotiation() && managed.config.use_dmabuf {
                offer_formats_again(managed);
            }
            managed.holds.give_back(|address| {
                // SAFETY: `give_back` only hands out buffers this stream kept, on this thread.
                unsafe { crate::hold::requeue(&managed.stream, address) }
            });
        }

        let loop_ref = main_loop.loop_();
        let events_processed = loop_ref.iterate(Timeout::Finite(COMMAND_POLL));

        if loop_iterations.is_multiple_of(1000) {
            trace!(
                "loop.iterate() returned {} (events processed this iteration)",
                events_processed
            );
        }
    }

    // Cleanup
    info!("Cleaning up PipeWire resources");
    streams.clear();
    drop(core);
    drop(context);
    drop(main_loop);

    // Release this thread's share of the process-wide PipeWire user count.
    // See crate::pw_lifecycle: this is bookkeeping only, it does not call
    // the real pipewire::deinit().
    crate::pw_lifecycle::release();

    info!("PipeWire thread exited");
}

/// Pixel format to label a frame with: what the stream negotiated, falling back
/// to the requested format before negotiation completes or when the negotiated
/// one has no `PixelFormat` equivalent.
fn frame_pixel_format(negotiated: &AtomicU32, requested: Option<PixelFormat>) -> PixelFormat {
    let spa = pipewire::spa::param::video::VideoFormat::from_raw(negotiated.load(Ordering::Acquire));
    PixelFormat::from_spa(spa).unwrap_or_else(|| requested.unwrap_or(PixelFormat::BGRx))
}

/// Memory-map a file descriptor to extract buffer data
///
/// Handles both DMA-BUF and MemFd buffers by mapping the FD into process memory.
///
/// # Arguments
///
/// * `fd` - File descriptor to map
/// * `size` - Size of data to read
/// * `offset` - Offset within the mapped region
/// * `height` - Rows in the frame, which a reversed copy needs to find them
/// * `order` - The order to write the rows in
///
/// # Returns
///
/// The order the rows were written in; the pixel data is appended to `out`, or an error is
/// returned if mmap fails
///
/// # Safety
///
/// This uses unsafe mmap operations but is safe because:
/// - We immediately copy data and unmap
/// - FD is owned by PipeWire buffer (valid during callback)
/// - No pointer aliasing (we copy, not reference)
fn mmap_fd_buffer(
    fd: std::os::fd::RawFd,
    size: usize,
    offset: usize,
    height: u32,
    order: RowOrder,
    out: &mut Vec<u8>,
) -> Result<RowOrder> {
    use std::os::fd::BorrowedFd;

    use nix::sys::mman::{MapFlags, ProtFlags, mmap, munmap};

    // Calculate page-aligned mapping
    // SAFETY: sysconf(_SC_PAGESIZE) is safe and always returns a valid value
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let map_offset = (offset / page_size) * page_size;
    let map_size = size + (offset - map_offset);
    let data_offset_in_map = offset - map_offset;

    trace!(
        "mmap: fd={}, size={}, offset={}, page_size={}, map_offset={}, map_size={}",
        fd, size, offset, page_size, map_offset, map_size
    );

    // Memory map the file descriptor
    // SAFETY:
    // - FD is valid (owned by PipeWire buffer during callback)
    // - We immediately copy and unmap (no lifetime issues)
    // - BorrowedFd is only used during mmap call
    let addr = unsafe {
        let borrowed_fd = BorrowedFd::borrow_raw(fd);
        mmap(
            None,
            NonZeroUsize::new(map_size)
                .ok_or_else(|| PipeWireError::FrameExtractionFailed("Invalid map size".to_string()))?,
            ProtFlags::PROT_READ,
            MapFlags::MAP_SHARED,
            borrowed_fd,
            map_offset as i64,
        )
        .map_err(|e| PipeWireError::FrameExtractionFailed(format!("mmap failed: {}", e)))?
    };

    // Copy data from mapped region
    // SAFETY: addr is valid NonNull from successful mmap above, and
    // data_offset_in_map + size <= map_size (calculated correctly above),
    // so the slice covers mapped, readable memory that lives until the munmap below.
    let written = unsafe {
        let src_ptr = (addr.as_ptr() as *const u8).add(data_offset_in_map);
        append_rows(std::slice::from_raw_parts(src_ptr, size), height, order, out)
    };

    // Unmap immediately after copying (no dangling pointers)
    // SAFETY: addr and map_size are from the successful mmap above.
    // We've finished reading, so unmapping is safe.
    unsafe {
        munmap(addr, map_size).map_err(|e| warn!("munmap warning: {}", e)).ok();
    }

    trace!("mmap successful: extracted {} bytes", size);
    Ok(written)
}

/// DMA-BUF mmap with caching for the standard (non-passthrough) path.
///
/// Uses the per-stream DmaBuf mmap cache to avoid repeated mmap syscalls
/// for the same FD. Appends the copied pixel data to `out` and returns the order its rows
/// were written in, or `None` if it couldn't map the buffer.
fn mmap_dmabuf_into(
    fd: std::os::fd::RawFd,
    size: usize,
    offset: usize,
    cache: &DmaBufCache,
    height: u32,
    order: RowOrder,
    out: &mut Vec<u8>,
) -> Option<RowOrder> {
    use std::os::fd::BorrowedFd;

    use nix::sys::mman::{MapFlags, ProtFlags, mmap, munmap};

    let mut cache = cache.lock();

    // SAFETY: sysconf(_SC_PAGESIZE) always returns a valid value
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let map_offset = (offset / page_size) * page_size;
    let map_size = size + (offset - map_offset);

    // A cached mapping is reusable only while it still covers the requested
    // read. remove_buffer evicts entries when PipeWire destroys a buffer, but
    // this second check is what catches a buffer whose geometry grew under the
    // same fd: reusing a short mapping would read past its end.
    let cached_ptr = match cache.get(&fd) {
        Some(&(ptr, cached_size)) if cached_size >= map_size => Some(ptr),
        Some(&(ptr, cached_size)) => {
            warn!(
                "DMA-BUF FD={}: cached mmap is {} bytes but {} are needed, remapping",
                fd, cached_size, map_size
            );
            // SAFETY: ptr and cached_size were recorded when that mmap succeeded.
            unsafe {
                if let Err(e) = munmap(ptr.0, cached_size) {
                    warn!("Failed to munmap undersized DMA-BUF FD={}: {}", fd, e);
                }
            }
            cache.remove(&fd);
            None
        }
        None => None,
    };

    let mapped_ptr_opt = if let Some(ptr) = cached_ptr {
        trace!("DMA-BUF FD={}: using cached mmap", fd);
        Some(ptr)
    } else {
        info!("DMA-BUF buffer: mmapping {} bytes from FD={} (first time)", size, fd);

        match NonZeroUsize::new(map_size) {
            Some(nz_size) => {
                // SAFETY: FD is valid from PipeWire buffer (valid during callback).
                // We cache the mapping for reuse across frames.
                unsafe {
                    let borrowed_fd = BorrowedFd::borrow_raw(fd);
                    match mmap(
                        None,
                        nz_size,
                        ProtFlags::PROT_READ,
                        MapFlags::MAP_SHARED,
                        borrowed_fd,
                        map_offset as i64,
                    ) {
                        Ok(ptr) => {
                            cache.insert(fd, (CachedMmap(ptr), map_size));
                            info!("DMA-BUF mmap cached for FD={}", fd);
                            Some(CachedMmap(ptr))
                        }
                        Err(e) => {
                            warn!("Failed to mmap DMA-BUF FD={}: {}", fd, e);
                            None
                        }
                    }
                }
            }
            None => {
                warn!("Invalid map size for DMA-BUF FD={}", fd);
                None
            }
        }
    };

    if let Some(mapped_ptr) = mapped_ptr_opt {
        // Sync DMA-BUF for CPU read access. Without this, the CPU cache may
        // contain stale data and the mmap read returns zeros on GPU-rendered buffers.
        // Constants from linux/dma-buf.h (not yet in libc crate).
        const DMA_BUF_SYNC_READ: u64 = 1;
        const DMA_BUF_SYNC_START: u64 = 0;
        const DMA_BUF_SYNC_END: u64 = 4;
        // DMA_BUF_IOCTL_SYNC = _IOW('b', 0, struct dma_buf_sync) = 0x40086200
        const DMA_BUF_IOCTL_SYNC: libc::c_ulong = 0x40086200;

        #[repr(C)]
        struct DmaBufSync {
            flags: u64,
        }

        let sync_start = DmaBufSync {
            flags: DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ,
        };
        // SAFETY: fd is a valid DMA-BUF file descriptor from PipeWire.
        unsafe {
            libc::ioctl(fd, DMA_BUF_IOCTL_SYNC, &sync_start);
        }

        // SAFETY: mapped_ptr is valid from successful mmap or cache, and the
        // mapping covers offset + size (the cache check above remaps a short one).
        let written = unsafe {
            let src_ptr = (mapped_ptr.0.as_ptr() as *const u8).add(offset);
            append_rows(std::slice::from_raw_parts(src_ptr, size), height, order, out)
        };

        let sync_end = DmaBufSync {
            flags: DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ,
        };
        // SAFETY: fd is a valid DMA-BUF file descriptor from PipeWire.
        unsafe {
            libc::ioctl(fd, DMA_BUF_IOCTL_SYNC, &sync_end);
        }

        trace!("DMA-BUF: extracted {} bytes from mapping", size);
        Some(written)
    } else {
        warn!("Failed to get DMA-BUF mapping for FD={}", fd);
        None
    }
}

/// Create a stream on the PipeWire thread
///
/// This function performs the complete stream creation, format negotiation,
/// and callback setup as specified in TASK-P1-04.
fn create_stream_on_thread(
    stream_id: u32,
    node_id: u32,
    core: &pipewire::core::Core,
    config: StreamConfig,
    frame_tx: FrameSender,
    state_event_tx: std_mpsc::SyncSender<StreamStateEvent>,
    dmabuf_cache: DmaBufCache,
    corrupted_buffers: StdArc<AtomicU64>,
    stream_tags: StdArc<parking_lot::RwLock<crate::tags::StreamTags>>,
    frame_gate: Option<crate::gate::FrameGate>,
    frame_pool_capacity: usize,
    copy_orientation: CopyOrientation,
) -> Result<ManagedStream> {
    // Built up front (pure function of config, no PipeWire object dependency)
    // so the offered-format summary is available to capture into the
    // state_changed listener below, for logging if negotiation fails.
    let (param_pod_bytes, offered_formats_summary) = build_stream_parameters(&config)?;

    let stream_name = format!("lamco-pw-{}", stream_id);
    // By serial where the portal gave one: a node id can be reused once its node is gone, a
    // serial never is (PipeWire 0.3.64 resolves target.object by serial or name). node.target
    // takes the id otherwise; the session manager reads one or the other, not both.
    let (target_key, node_target) = match config.target_serial {
        Some(serial) => ("target.object", serial.to_string()),
        None => ("node.target", node_id.to_string()),
    };

    // Build stream properties per spec
    info!("Building stream properties for stream {}", stream_id);
    let mut props = PropertiesBox::new();
    props.insert("media.type", "Video");
    props.insert("media.category", "Capture");
    props.insert("media.role", "Screen");
    props.insert("media.name", stream_name.as_str());
    props.insert(target_key, node_target.as_str());
    props.insert("stream.capture-sink", "true");

    info!("Stream properties:");
    info!(" media.type = Video");
    info!(" media.category = Capture");
    info!(" media.role = Screen");
    info!(" media.name = {}", stream_name);
    info!(
        " {} = {} (portal-provided {})",
        target_key,
        node_target,
        if config.target_serial.is_some() {
            "serial"
        } else {
            "node ID"
        }
    );
    info!(" stream.capture-sink = true");

    // Create the stream
    info!("Calling StreamBox::new() with properties");
    // SAFETY: We use 'static lifetime because we manually enforce that the core
    // outlives all streams (streams.clear() before drop(core) in the main loop).
    let stream: StreamBox<'static> = unsafe {
        let stream_box = StreamBox::new(core, &stream_name, props)
            .map_err(|e| PipeWireError::StreamCreationFailed(format!("StreamBox::new failed: {}", e)))?;
        // Transmute lifetime from '_ (tied to core borrow) to 'static.
        // SAFETY: Drop ordering is manually enforced in run_pipewire_main_loop.
        std::mem::transmute::<StreamBox<'_>, StreamBox<'static>>(stream_box)
    };

    info!("Stream::new() succeeded - stream object created");

    // Set up comprehensive stream event listeners
    // Clone frame_tx and dmabuf_cache for use in closures
    let frame_tx_for_process = frame_tx.clone();
    let gate_sampler = frame_gate.as_ref().map(crate::gate::FrameGate::sampler);
    let stream_id_for_callbacks = stream_id;
    let dmabuf_cache_for_process = StdArc::clone(&dmabuf_cache);
    let dmabuf_cache_for_remove = StdArc::clone(&dmabuf_cache);
    let holds = crate::hold::Holds::new(crate::stream::HELD_BUFFERS_MAX);
    let holds_for_process = holds.clone();
    let holds_for_remove = holds.clone();
    let passthrough = StdArc::new(AtomicBool::new(config.dmabuf_passthrough));
    let passthrough_for_process = StdArc::clone(&passthrough);
    let passthrough_for_params = StdArc::clone(&passthrough);
    let sync_policy = StdArc::new(crate::explicit_sync::SyncPolicy::new(config.explicit_sync));
    let sync_for_params = StdArc::clone(&sync_policy);
    let sync_for_process = StdArc::clone(&sync_policy);
    // Only the process callback uses it, always on this thread.
    // With no capacity (reuse off) it allocates every frame and keeps nothing.
    let frame_pool = std::cell::RefCell::new(crate::frame_pool::FramePool::new(frame_pool_capacity));

    info!(
        " Registering stream {} callbacks (state_changed, param_changed, remove_buffer, process)",
        stream_id
    );

    // Shared negotiated resolution — updated by param_changed, read by process
    let negotiated_width = StdArc::new(AtomicU32::new(config.width));
    let negotiated_height = StdArc::new(AtomicU32::new(config.height));
    // Negotiated DMA-BUF modifier — defaults to LINEAR, the only layout we
    // advertise and the only one the CPU mmap path can read correctly
    let negotiated_modifier = StdArc::new(AtomicU64::new(crate::ffi::drm_fourcc::DRM_FORMAT_MOD_LINEAR));
    let param_neg_width = StdArc::clone(&negotiated_width);
    let param_neg_height = StdArc::clone(&negotiated_height);
    // Negotiated SPA video format (raw id, 0 = not negotiated yet). Frames are
    // labelled with this rather than the format we asked for: a producer such
    // as COSMIC's screencast only offers RGBA, and labelling its frames BGRx
    // swaps red and blue downstream.
    let negotiated_format = StdArc::new(AtomicU32::new(0));
    let param_neg_format = StdArc::clone(&negotiated_format);
    let param_neg_modifier = StdArc::clone(&negotiated_modifier);
    let proc_corrupted_buffers = StdArc::clone(&corrupted_buffers);
    let proc_cursor_only_buffers = StdArc::new(AtomicU64::new(0));
    // The shared count spans every stream of this manager (for
    // corrupted_buffer_count()); the log line needs this stream's own.
    let proc_stream_corrupted_buffers = StdArc::new(AtomicU64::new(0));
    let param_stream_tags = StdArc::clone(&stream_tags);
    let proc_neg_width = StdArc::clone(&negotiated_width);
    let proc_neg_height = StdArc::clone(&negotiated_height);
    let proc_neg_modifier = StdArc::clone(&negotiated_modifier);
    let proc_neg_format = StdArc::clone(&negotiated_format);

    let state_tx_for_callback = state_event_tx;
    let offered_formats_summary_for_error = offered_formats_summary.clone();

    let _listener = stream
        .add_local_listener::<()>()
        .state_changed(move |_stream, _user_data, old_state, new_state| {
            info!(
                "Stream {} state changed: {:?} -> {:?}",
                stream_id_for_callbacks, old_state, new_state
            );

            match new_state {
                StreamState::Error(ref err_msg) => {
                    error!("Stream {} entered error state: {}", stream_id_for_callbacks, err_msg);
                    // PipeWire's own error only names the failure mode (e.g. "no more
                    // input formats"), not what either side offered. We can't see the
                    // producer's EnumFormat pods from the stream API, but at least our
                    // own half of the negotiation is unambiguous in the log.
                    error!(
                        "Stream {} format negotiation failure — our {}",
                        stream_id_for_callbacks, offered_formats_summary_for_error
                    );
                }
                StreamState::Streaming => {
                    info!("Stream {} is now streaming", stream_id_for_callbacks);
                }
                StreamState::Paused => {
                    debug!("Stream {} paused", stream_id_for_callbacks);
                }
                _ => {}
            }

            // Emit state event for health monitoring
            // StreamState doesn't implement Clone, so reconstruct PwStreamState manually
            let pw_state = match new_state {
                StreamState::Unconnected => PwStreamState::Unconnected,
                StreamState::Connecting => PwStreamState::Connecting,
                StreamState::Paused => PwStreamState::Paused,
                StreamState::Streaming => PwStreamState::Streaming,
                StreamState::Error(msg) => PwStreamState::Error(msg.to_string()),
            };
            let event = StreamStateEvent {
                stream_id: stream_id_for_callbacks,
                state: pw_state,
            };
            // Non-blocking: drop event if channel full rather than stalling PipeWire
            let _ = state_tx_for_callback.try_send(event);
        })
        .param_changed(move |stream, _user_data, param_id, param| {
            let Some(param) = param else { return; };

            // Tags are how a producer annotates the stream with things that are
            // neither format nor buffer layout. Mutter publishes the logical
            // monitor's scale this way on a virtual-monitor stream. They arrive
            // on this same callback, so reading them costs no extra plumbing.
            if param_id == libspa_sys::SPA_PARAM_Tag {
                if let Some(tags) = crate::tags::parse_tag_pod(param) {
                    if !tags.is_empty() {
                        info!(
                            "Stream {} tags: {:?}",
                            stream_id_for_callbacks,
                            tags.items()
                        );
                    }
                    // Replaced wholesale: the producer publishes a complete set
                    // rather than a delta, and this is live state with no
                    // meaning past the stream that published it.
                    *param_stream_tags.write() = tags;
                } else {
                    debug!(
                        "Stream {}: SPA_PARAM_Tag pod could not be parsed, ignoring",
                        stream_id_for_callbacks
                    );
                }
                return;
            }

            if param_id != ParamType::Format.as_raw() { return; }

            // Validate media type before parsing video specifics
            match format_utils::parse_format(param) {
                Ok((media_type, media_subtype)) => {
                    info!(
                        "Stream {} format negotiated: type={:?} subtype={:?}",
                        stream_id_for_callbacks, media_type, media_subtype
                    );
                }
                Err(e) => {
                    warn!("Stream {} param_changed: failed to parse media type: {e}", stream_id_for_callbacks);
                    return;
                }
            }

            // Parse the actual negotiated video format from the Pod
            let mut video_info = VideoInfoRaw::new();
            if let Err(e) = video_info.parse(param) {
                warn!("Stream {} param_changed: failed to parse VideoInfoRaw: {e}", stream_id_for_callbacks);
                return;
            }

            let size = video_info.size();
            let format = video_info.format();
            // `modifier()` reads the raw field regardless of whether a
            // modifier property was actually present in the negotiated pod.
            // `VideoInfoRaw` zero-initializes it, and 0 is ALSO the real
            // value of DRM_FORMAT_MOD_LINEAR — so a bare `modifier=0x0` log
            // is ambiguous between "SHM fallback pod selected, no modifier
            // property at all" and "DmaBuf pod selected with MOD_LINEAR".
            // The MODIFIER flag is what actually distinguishes them.
            let has_modifier = video_info.flags().contains(VideoFlags::MODIFIER);
            let modifier = video_info.modifier();
            // A 0/1 framerate means the producer sends as it likes, up to max_framerate.
            let rate = video_info.framerate();
            let max_rate = video_info.max_framerate();
            info!(
                "Stream {} negotiated: {}x{} {:?} framerate={}/{} max={}/{} modifier={}",
                stream_id_for_callbacks,
                size.width,
                size.height,
                format,
                rate.num,
                rate.denom,
                max_rate.num,
                max_rate.denom,
                if has_modifier {
                    format!("{modifier:#x}")
                } else {
                    "none (SHM pod selected)".to_string()
                }
            );

            // Update shared atomics so the process callback validates against
            // the actual compositor resolution, not the requested resolution
            param_neg_width.store(size.width, Ordering::Release);
            param_neg_height.store(size.height, Ordering::Release);
            param_neg_format.store(format.as_raw(), Ordering::Release);
            // Stored so the DmaBuf process path can refuse to CPU-read a
            // buffer whose layout it cannot interpret (anything non-linear)
            param_neg_modifier.store(modifier, Ordering::Release);

            // Request buffer metadata types from PipeWire.
            // Without this, compositors won't attach metadata to buffers.
            let explicit_sync = sync_for_params.wanted(passthrough_for_params.load(Ordering::Acquire))
                && sync_for_params.drm().is_some();
            if let Err(e) = request_buffer_metadata(stream, stream_id_for_callbacks, explicit_sync) {
                warn!("Stream {} failed to request buffer metadata: {}", stream_id_for_callbacks, e);
            }
        })
        .remove_buffer(move |_stream, _user_data, pw_buffer| {
            // PipeWire is destroying this buffer and will close its DMA-BUF fds.
            //
            // This is the only notification of that, and it is load-bearing here
            // because the mmap cache is keyed by raw fd. An mmap keeps its mapping
            // alive after the fd is closed, so an entry left behind is worse than
            // stale: the kernel reuses low fd numbers, so the next buffer
            // generation hits this entry and is served the previous generation's
            // pixels, at the previous generation's size, with nothing failing.
            // Format renegotiation (a resolution change) makes PipeWire call
            // clear_buffers(), which is exactly when this fires for every buffer.
            //
            // The raw pointer is deliberately not wrapped in pipewire-rs's safe
            // `Buffer`: that type re-queues the buffer when it drops, which is
            // wrong for one being destroyed.
            if pw_buffer.is_null() {
                return;
            }

            // A frame may still hold this buffer for its consumer. It must not be requeued after
            // this: the buffer is about to be freed.
            holds_for_remove.forget(pw_buffer as usize);

            // SAFETY: PipeWire guarantees the pw_buffer and its spa_buffer are
            // live for the duration of this callback. Only the data descriptors
            // are read, and only to collect their fds.
            let fds: Vec<RawFd> = unsafe {
                let spa_buffer = (*pw_buffer).buffer;
                if spa_buffer.is_null() {
                    Vec::new()
                } else {
                    let n_datas = (*spa_buffer).n_datas as usize;
                    let datas = (*spa_buffer).datas;
                    (0..n_datas).map(|i| (*datas.add(i)).fd as RawFd).collect()
                }
            };

            if fds.is_empty() {
                return;
            }

            // try_lock for the same reason the stream-destroy path uses it:
            // PipeWire dispatch can be reentrant with the process callback.
            let Some(mut cache) = dmabuf_cache_for_remove.try_lock() else {
                warn!(
                    "Stream {}: DMA-BUF cache busy while removing a buffer, mapping left cached",
                    stream_id_for_callbacks
                );
                return;
            };

            for fd in fds {
                if let Some((ptr, size)) = cache.remove(&fd) {
                    // SAFETY: ptr and size were recorded when the mmap succeeded,
                    // and remove() hands us the entry exactly once.
                    unsafe {
                        use nix::sys::mman::munmap;
                        if let Err(e) = munmap(ptr.0, size) {
                            warn!("Failed to munmap DMA-BUF FD={} on buffer removal: {}", fd, e);
                        }
                    }
                    debug!(
                        "Stream {}: dropped DMA-BUF cache entry for FD={} on buffer removal",
                        stream_id_for_callbacks, fd
                    );
                }
            }
        })
        .process(move |stream, _user_data| {
            // This callback is called when a new frame buffer is available
            trace!("process() callback fired for stream {}", stream_id_for_callbacks);

            // Capture stream timing before touching buffers
            let stream_time = crate::stream::get_stream_time(stream);

            // Buffers whose frames were dropped since the last pass go back to the compositor first,
            // so a stream whose frames are all kept doesn't wait for the main loop's next tick.
            holds_for_process.give_back(|address| {
                // SAFETY: `give_back` only hands out buffers this stream kept, on this thread.
                unsafe { crate::hold::requeue(stream, address) }
            });

            // The buffer requeues itself on drop unless a frame keeps it. `None` means the
            // stream's buffer queue is currently empty.
            let mut buffer = match crate::hold::RawBuffer::dequeue(stream) {
                Some(buffer) => buffer,
                None => {
                    debug!(
                        "No buffer available (dequeue returned None) for stream {}",
                        stream_id_for_callbacks
                    );
                    return;
                }
            };

            // Extract SPA metadata via the safe libspa wrappers. This borrows the
            // buffer immutably and copies into owned fields, so the borrow is
            // released before the data blocks are taken mutably below.
            let mut buffer_meta = crate::meta::extract_buffer_meta(&buffer);
            let buffer_address = buffer.address();
            let buffer_kept = buffer.kept_flag();

            // A buffer with explicit sync is read only once the compositor has finished drawing it, and its
            // release point is signaled when the frame has been used, or at once if no frame is sent.
            let mut frame_sync = None;
            let sync_device = sync_for_process.enabled().then(|| sync_for_process.drm()).flatten();
            if let Some(drm) = sync_device {
                match buffer.frame_sync(drm) {
                    Ok(Some(sync)) => {
                        let wait_began = std::time::Instant::now();
                        match sync.acquire.wait(sync.acquire_point, crate::explicit_sync::acquire_timeout()) {
                            Ok(crate::syncobj::Waited::Signaled) => sync_for_process.record_success(wait_began.elapsed()),
                            Ok(crate::syncobj::Waited::TimedOut) => {
                                sync_for_process.record_failure("the acquire point wasn't signaled in time");
                                return;
                            }
                            Err(e) => {
                                sync_for_process.record_failure(&format!("waiting for the acquire point failed: {e}"));
                                return;
                            }
                        }
                        frame_sync = Some(sync);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        sync_for_process.record_failure(&format!("the buffer's sync points are unusable: {e}"));
                        return;
                    }
                }
            }

            // The consumer has asked for fewer frames than the compositor
            // sends: decline this one before its pixels are mapped and copied.
            // The buffer requeues itself as it drops.
            let cursor = buffer_meta.cursor.as_ref().map(|c| (c.id, c.position.0, c.position.1));
            if gate_sampler.as_ref().is_some_and(|sampler| !sampler.admit(cursor)) {
                return;
            }

            // Access the data blocks as a safe `&mut [Data]` (no raw pointer rebuild).
            let datas_slice = buffer.datas_mut();
            if !datas_slice.is_empty() {
                trace!(
                    "Got buffer from stream {}: {} data blocks",
                    stream_id_for_callbacks,
                    datas_slice.len()
                );
                for (i, d) in datas_slice.iter_mut().enumerate() {
                    let has_data = d.data().is_some();
                    let data_len = d.data().map_or(0, |s| s.len());
                    trace!(
                        "  data[{}]: type={}, fd={}, has_data={}, data_len={}, chunk_size={}",
                        i,
                        d.type_().as_raw(),
                        d.fd(),
                        has_data,
                        data_len,
                        d.chunk().size()
                    );
                }

                // Extract frame data from buffer
                if let Some(data) = datas_slice.first_mut() {
                    // Get buffer chunk info
                    let chunk = data.chunk();
                    let size = chunk.size() as usize;
                    let offset = chunk.offset() as usize;
                    let chunk_stride = chunk.stride();
                    let data_type = data.type_();
                    let chunk_corrupted = chunk.flags().contains(libspa::buffer::ChunkFlags::CORRUPTED);
                    // libspa 0.10's ChunkFlags/DataFlags omit these two, so read the
                    // raw bits. See crate::ffi::spa_flags for why each one matters.
                    let chunk_empty = chunk.flags().bits() & crate::ffi::spa_flags::SPA_CHUNK_FLAG_EMPTY != 0;
                    let mappable = data.flags().bits() & crate::ffi::spa_flags::SPA_DATA_FLAG_MAPPABLE != 0;

                    // Record chunk-level signals in metadata for downstream consumers.
                    // Negative stride signals bottom-up buffer (GL coordinate convention).
                    // Buffer type affects which compositor code path produced the data.
                    buffer_meta.chunk_stride = chunk_stride;
                    buffer_meta.buffer_type = data_type.as_raw();
                    buffer_meta.mappable = mappable;
                    buffer_meta.chunk_empty = chunk_empty;

                    // A corrupted-flagged buffer that carries a cursor is how
                    // compositors send a cursor-only update. Mutter zeroes the chunk
                    // size; KWin keeps it at the full buffer size and flags the
                    // chunk corrupted meaning "do not read the pixels"
                    // (kwin screencaststream.cpp). Either way the pixels are not
                    // content and the cursor metadata is. That includes id 0, SPA's
                    // "no new cursor data", which Mutter sends this way when the
                    // pointer leaves the stream's monitor while the screen is still.
                    buffer_meta.cursor_only_update = chunk_corrupted && buffer_meta.cursor.is_some();

                    if buffer_meta.cursor_only_update {
                        // Kept out of corrupted_buffer_count() so the storm and
                        // scanout-freeze detectors downstream count only buffers
                        // that look like real recording failures.
                        let seen = proc_cursor_only_buffers.fetch_add(1, Ordering::Relaxed) + 1;
                        if seen == 1 || seen.is_multiple_of(100) {
                            debug!(
                                "Stream {}: corrupted-flagged buffer carries only a cursor update ({} so far)",
                                stream_id_for_callbacks, seen
                            );
                        }
                        // Mutter's has no pixels at all, and every path below skips a
                        // zero-size buffer, so its cursor change would be lost: A new
                        // shape, a hidden pointer or a move over a still screen never
                        // reaching the consumer. Send it on as a frame with no pixels,
                        // which consumers tell apart by cursor_only_update. KWin's keeps
                        // its full size and goes the usual way.
                        if size == 0 {
                            let mut flags = FrameFlags::new();
                            flags.set_corrupted();
                            let frame = VideoFrame {
                                frame_id: stream_id_for_callbacks as u64,
                                pts: stream_time.as_ref().map_or(0, |t| t.now_nsec as u64),
                                dts: 0,
                                duration: 16_666_667,
                                width: proc_neg_width.load(Ordering::Acquire),
                                height: proc_neg_height.load(Ordering::Acquire),
                                stride: 0,
                                format: frame_pixel_format(&proc_neg_format, config.preferred_format),
                                monitor_index: stream_id_for_callbacks,
                                buffer: crate::frame::FrameBuffer::Memory(StdArc::new(Vec::new())),
                                capture_time: SystemTime::now(),
                                damage_regions: Vec::new(),
                                meta: buffer_meta.clone(),
                                flags,
                            };
                            if let Err(e) = frame_tx_for_process.try_send(frame) {
                                warn!("Failed to send cursor-only frame: {} (channel full, backpressure)", e);
                            }
                            return;
                        }
                    } else if chunk_corrupted {
                        // Producer marked this chunk corrupted (SPA_CHUNK_FLAG_CORRUPTED).
                        // Any other metadata on it, notably SPA_META_VideoDamage, may be
                        // stale data left in a recycled buffer slot rather than a fresh
                        // claim, so it must not be trusted. Still forwarded downstream
                        // (flagged, not dropped here) so callers decide via is_valid().
                        //
                        // Rate-limited: a compositor stuck in direct scanout emits these
                        // for the whole buffer pool at frame rate (roughly 1000 in a
                        // minute, GNOME/mutter#3903), which drowns the log. Consumers
                        // that need the exact rate read corrupted_buffer_count().
                        let total = proc_corrupted_buffers.fetch_add(1, Ordering::Relaxed) + 1;
                        let seen = proc_stream_corrupted_buffers.fetch_add(1, Ordering::Relaxed) + 1;
                        // An empty one carries no pixels and is skipped below, so only a
                        // flagged buffer with a payload is worth a warning. Both still
                        // count: the empty kind is what a scanout freeze produces.
                        if size == 0 {
                            if seen == 1 || seen.is_multiple_of(100) {
                                debug!(
                                    "Stream {}: empty buffer marked SPA_CHUNK_FLAG_CORRUPTED, skipped \
                                     ({} on this stream, {} across streams)",
                                    stream_id_for_callbacks, seen, total
                                );
                            }
                        } else if seen == 1 || seen.is_multiple_of(100) {
                            warn!(
                                "Stream {}: buffer marked SPA_CHUNK_FLAG_CORRUPTED, forwarding flagged \
                                 ({} on this stream, {} across streams)",
                                stream_id_for_callbacks, seen, total
                            );
                        }
                    }

                    if chunk_empty {
                        // Deliberately not a skip. SPA defines EMPTY as valid
                        // media-neutral content (black for video), offered as an
                        // optimization hint, not as an absence: a screen that has
                        // genuinely gone black still has to reach the client. It is
                        // forwarded in BufferMeta so an encoder can choose to reuse
                        // its previous output instead of re-encoding a black frame.
                        trace!(
                            "Stream {}: chunk marked SPA_CHUNK_FLAG_EMPTY (neutral content)",
                            stream_id_for_callbacks
                        );
                    }

                    // Extract pixel data based on buffer type
                    let fd = data.fd();

                    debug!(
                        "Buffer: type={}, size={}, offset={}, fd={}, chunk_stride={}",
                        data_type.as_raw(),
                        size,
                        offset,
                        fd,
                        chunk_stride
                    );

                    // The copy writes the rows in the order the consumer asked for, read once
                    // per frame so that one frame is never part one way and part the other.
                    let copy_height = proc_neg_height.load(Ordering::Acquire);
                    let copy_order = copy_orientation.row_order();
                    let rows_written = std::cell::Cell::new(RowOrder::AsStored);

                    // Each copy goes into a buffer from the stream's pool (see frame_pool).
                    let pixel_data: Option<StdArc<Vec<u8>>> = match data_type {
                        // MemPtr: Direct memory access via data.data()
                        libspa::buffer::DataType::MemPtr => {
                            if let Some(mapped_data) = data.data() {
                                if offset + size <= mapped_data.len() {
                                    trace!("MemPtr buffer: copying {} bytes (offset={})", size, offset);
                                    frame_pool.borrow_mut().filled(|out| {
                                        rows_written.set(append_rows(
                                            &mapped_data[offset..offset + size],
                                            copy_height,
                                            copy_order,
                                            out,
                                        ));
                                        true
                                    })
                                } else {
                                    warn!(
                                        "MemPtr buffer bounds invalid: offset={}, size={}, len={}",
                                        offset,
                                        size,
                                        mapped_data.len()
                                    );
                                    None
                                }
                            } else {
                                warn!("MemPtr buffer but data.data() returned None");
                                None
                            }
                        }

                        // MemFd: File descriptor with memory mapping
                        // Always use manual mmap — PipeWire's MAP_BUFFERS auto-mapping
                        // can produce stale pointers for MemFd buffers received via
                        // portal FD connections (observed with XDPH on PipeWire 1.6.1).
                        libspa::buffer::DataType::MemFd => {
                            if fd >= 0 {
                                if size == 0 {
                                    trace!("MemFd buffer: size=0 (empty/skip frame), ignoring");
                                    None
                                } else {
                                    // Producers that set the flag at all set it on MemFd,
                                    // so its absence here means either a producer old
                                    // enough to predate the flag or one signalling that
                                    // this block is not CPU-readable. Both are worth
                                    // knowing about before the pixels come back wrong.
                                    if !mappable {
                                        static UNMAPPABLE_MEMFD: AtomicU64 = AtomicU64::new(0);
                                        let seen = UNMAPPABLE_MEMFD.fetch_add(1, Ordering::Relaxed);
                                        if seen.is_multiple_of(300) {
                                            warn!(
                                                "Stream {}: MemFd block lacks SPA_DATA_FLAG_MAPPABLE, \
                                                 mapping it anyway ({} such frames so far)",
                                                stream_id_for_callbacks,
                                                seen + 1
                                            );
                                        }
                                    }
                                    trace!("MemFd buffer: manual mmap (FD={}, size={}, offset={})", fd, size, offset);
                                    frame_pool.borrow_mut().filled(|out| {
                                        match mmap_fd_buffer(fd, size, offset, copy_height, copy_order, out) {
                                            Ok(written) => {
                                                rows_written.set(written);
                                                true
                                            }
                                            Err(e) => {
                                                warn!("Failed to mmap MemFd buffer: {}", e);
                                                false
                                            }
                                        }
                                    })
                                }
                            } else {
                                debug!("MemFd buffer but no valid FD (fd={})", fd);
                                None
                            }
                        }

                        // DmaBuf: GPU memory buffer
                        // Two paths: passthrough (zero-copy FD forwarding) or mmap+copy
                        libspa::buffer::DataType::DmaBuf => {
                            let negotiated_mod = proc_neg_modifier.load(Ordering::Acquire);
                            // The CPU mmap path can only interpret row-major linear
                            // buffers. Negotiation pins MOD_LINEAR, but if a producer
                            // fixates anything else, a linear copy would deliver
                            // garbage (tiled) or zeros (host-resident) — skip instead.
                            let mmap_linear_dmabuf = || -> Option<StdArc<Vec<u8>>> {
                                if negotiated_mod != crate::ffi::drm_fourcc::DRM_FORMAT_MOD_LINEAR {
                                    static NONLINEAR_SKIPS: AtomicU64 = AtomicU64::new(0);
                                    let skips = NONLINEAR_SKIPS.fetch_add(1, Ordering::Relaxed);
                                    if skips.is_multiple_of(300) {
                                        error!(
                                            "Stream {}: DMA-BUF modifier {:#x} is not LINEAR — \
                                             CPU mmap cannot read it, skipping frame ({} skipped so far)",
                                            stream_id_for_callbacks,
                                            negotiated_mod,
                                            skips + 1
                                        );
                                    }
                                    return None;
                                }
                                // A block the producer did not mark mappable is out of
                                // contract to read with mmap, and the read does not fail:
                                // where the buffer is host-resident GPU memory it maps
                                // cleanly and returns zeros. Warning here is what makes an
                                // all-black capture traceable to its cause instead of
                                // looking like an encoder fault downstream.
                                if !mappable {
                                    static UNMAPPABLE_READS: AtomicU64 = AtomicU64::new(0);
                                    let seen = UNMAPPABLE_READS.fetch_add(1, Ordering::Relaxed);
                                    if seen.is_multiple_of(300) {
                                        warn!(
                                            "Stream {}: DMA-BUF block lacks SPA_DATA_FLAG_MAPPABLE, \
                                             so this CPU copy is out of contract and may read zeros \
                                             ({} such frames so far)",
                                            stream_id_for_callbacks,
                                            seen + 1
                                        );
                                    }
                                }
                                frame_pool.borrow_mut().filled(|out| {
                                    mmap_dmabuf_into(
                                        fd,
                                        size,
                                        offset,
                                        &dmabuf_cache_for_process,
                                        copy_height,
                                        copy_order,
                                        out,
                                    )
                                    .map(|written| rows_written.set(written))
                                    .is_some()
                                })
                            };
                            if fd >= 0 {
                                if size == 0 {
                                    trace!("DMA-BUF buffer: size=0 (empty/skip frame), ignoring");
                                    None
                                } else if passthrough_for_process.load(Ordering::Acquire) {
                                    // Zero-copy path: dup the FD and send descriptor
                                    // The encoder imports this FD directly via Vulkan/VA-API
                                    use std::os::fd::OwnedFd;

                                    // A consumer that reads the buffer in place needs the compositor
                                    // to leave it alone until the frame is dropped. With every
                                    // keepable buffer in use the frame is skipped, which is the
                                    // backpressure: the buffer goes back and the compositor draws on.
                                    let hold = if config.hold_buffers {
                                        let Some(hold) = holds_for_process.keep(buffer_address, frame_sync.take().map(|sync| sync.release))
                                        else {
                                            trace!(
                                                "Stream {}: every keepable buffer is in use, frame skipped",
                                                stream_id_for_callbacks
                                            );
                                            return;
                                        };
                                        buffer_kept.set(true);
                                        Some(hold)
                                    } else {
                                        None
                                    };

                                    // SAFETY: fd is valid from PipeWire buffer during this callback
                                    // SAFETY: fd is valid from PipeWire buffer during callback.
                                    // F_DUPFD_CLOEXEC creates an independent FD copy that
                                    // survives pw_buffer release (OBS pattern).
                                    let dup_result = unsafe {
                                        let dup_fd = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0);
                                        if dup_fd >= 0 {
                                            Ok(OwnedFd::from_raw_fd(dup_fd))
                                        } else {
                                            Err(std::io::Error::last_os_error())
                                        }
                                    };

                                    match dup_result {
                                        Ok(owned_fd) => {
                                            use crate::frame::{DmaBufDescriptor, DmaBufPlane};

                                            let desc = DmaBufDescriptor {
                                                planes: vec![DmaBufPlane {
                                                    fd: owned_fd,
                                                    offset: offset as u32,
                                                    stride: chunk_stride as u32,
                                                }],
                                                // DRM format from negotiated pixel format
                                                drm_format: crate::ffi::spa_video_format_to_drm_fourcc(
                                                    frame_pixel_format(&proc_neg_format, config.preferred_format).to_spa(),
                                                ),
                                                modifier: negotiated_mod,
                                                width: proc_neg_width.load(Ordering::Acquire),
                                                height: proc_neg_height.load(Ordering::Acquire),
                                                device: None,
                                                hold: hold.map(|h| Box::new(h) as Box<dyn std::any::Any + Send + Sync>),
                                            };

                                            debug!(
                                                "DMA-BUF passthrough: FD dup'd, {}x{}, stride={}",
                                                desc.width, desc.height, chunk_stride
                                            );

                                            // Build frame with DmaBuf variant directly
                                            // (bypasses the pixel_data path below)
                                            let neg_w = desc.width;
                                            let neg_h = desc.height;
                                            let pts = stream_time.as_ref().map_or(0, |t| t.now_nsec as u64);
                                            let damage_regions: Vec<crate::ffi::DamageRegion> = buffer_meta
                                                .damage
                                                .iter()
                                                .map(|d| crate::ffi::DamageRegion::new(d.x, d.y, d.width, d.height))
                                                .collect();

                                            let mut flags = crate::frame::FrameFlags::new();
                                            flags.set_dmabuf();
                                            if chunk_corrupted {
                                                flags.set_corrupted();
                                            }

                                            let frame = VideoFrame {
                                                frame_id: stream_id_for_callbacks as u64,
                                                pts,
                                                dts: 0,
                                                duration: 16_666_667,
                                                width: neg_w,
                                                height: neg_h,
                                                stride: chunk_stride as u32,
                                                format: frame_pixel_format(&proc_neg_format, config.preferred_format),
                                                // PipeWire node id, same value already used for frame_id
                                                // above. Consumers that need to relate a frame to a
                                                // particular monitor's placement/offset should look up a
                                                // matching node_id (e.g. in a portal StreamInfo list)
                                                // rather than treating this as a 0-based array index.
                                                monitor_index: stream_id_for_callbacks,
                                                buffer: crate::frame::FrameBuffer::DmaBuf(desc),
                                                capture_time: SystemTime::now(),
                                                damage_regions,
                                                meta: buffer_meta.clone(),
                                                flags,
                                            };

                                            if let Err(e) = frame_tx_for_process.try_send(frame) {
                                                warn!("Failed to send DMA-BUF frame: {} (backpressure)", e);
                                            }
                                            // Return None to skip the normal pixel_data path
                                            // (frame already sent above)
                                            return;
                                        }
                                        Err(e) => {
                                            warn!("DMA-BUF FD dup failed: {}, falling back to mmap", e);
                                            // Fall through to mmap path below
                                        }
                                    }

                                    // Fallback: mmap path (only reached if dup failed)
                                    mmap_linear_dmabuf()
                                } else {
                                    // Standard mmap+copy path (dmabuf_passthrough disabled)
                                    mmap_linear_dmabuf()
                                }
                            } else {
                                debug!("DMA-BUF buffer but no valid FD (fd={})", fd);
                                None
                            }
                        }

                        // Unknown/Invalid type — portal source streams with
                        // ALLOC_BUFFERS may not set the buffer type field.
                        // Try data.data() as a fallback since the pixels may
                        // still be mapped and valid.
                        _ => {
                            if let Some(mapped_data) = data.data() {
                                if offset + size <= mapped_data.len() {
                                    debug!(
                                        "Buffer type unknown (raw={}), but mapped data available: {} bytes",
                                        data_type.as_raw(),
                                        size
                                    );
                                    frame_pool.borrow_mut().filled(|out| {
                                        rows_written.set(append_rows(
                                            &mapped_data[offset..offset + size],
                                            copy_height,
                                            copy_order,
                                            out,
                                        ));
                                        true
                                    })
                                } else {
                                    warn!(
                                        "Buffer type unknown (raw={}), mapped data bounds invalid: offset={}, size={}, len={}",
                                        data_type.as_raw(),
                                        offset,
                                        size,
                                        mapped_data.len()
                                    );
                                    None
                                }
                            } else {
                                warn!(
                                    "Unknown buffer type: {} (raw={}), no mapped data",
                                    if data_type == libspa::buffer::DataType::Invalid {
                                        "Invalid"
                                    } else {
                                        "Unknown"
                                    },
                                    data_type.as_raw()
                                );
                                None
                            }
                        }
                    };

                    if let Some(pixel_data) = pixel_data {
                        // === BUFFER VALIDATION ===
                        // PipeWire sometimes provides zero-size or undersized buffers.
                        // These MUST be rejected early to prevent visual corruption.
                        // Historical analysis: zero-size buffers correlate with
                        // PipeWire negotiation races and produce a "black screen"
                        // failure mode on the client.

                        let bytes_per_pixel = 4; // BGRA/BGRx = 4 bytes
                        // Use the actual negotiated resolution from param_changed,
                        // not the requested config — compositor controls output size
                        let neg_w = proc_neg_width.load(Ordering::Acquire);
                        let neg_h = proc_neg_height.load(Ordering::Acquire);
                        let min_expected_size = (neg_w * neg_h * bytes_per_pixel) as usize;

                        if pixel_data.is_empty() {
                            // Empty buffers are normal - GNOME portal sends them as "no change" signals
                            debug!("Skipping empty buffer (size=0) - compositor indicates no change");
                            return;
                        }

                        if pixel_data.len() < min_expected_size {
                            warn!(
                                "Rejecting undersized buffer: {} bytes < {} expected for {}×{}",
                                pixel_data.len(),
                                min_expected_size,
                                neg_w,
                                neg_h
                            );
                            return;
                        }

                        // Calculate proper stride with alignment
                        // Proper stride = width * bytes_per_pixel, aligned to 16 bytes
                        let calculated_stride = ((neg_w * bytes_per_pixel + 15) / 16) * 16;

                        // Verify our calculated stride matches buffer
                        let expected_size = calculated_stride * neg_h;
                        let actual_stride = if expected_size as usize == size {
                            calculated_stride
                        } else {
                            // Buffer size doesn't match our calculation - compute actual stride
                            // This handles cases where compositor uses different alignment
                            (size / neg_h as usize) as u32
                        };

                        // Reject frames with zero stride (indicates corrupt buffer metadata)
                        if actual_stride == 0 {
                            warn!("Rejecting buffer with zero stride - corrupt metadata");
                            return;
                        }

                        // Log stride calculation details for first few frames
                        static LOGGED_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                        let frame_count = LOGGED_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

                        if frame_count < 5 {
                            info!("Buffer analysis frame {}:", frame_count);
                            info!(
                                "  Size: {} bytes, Width: {}, Height: {} (negotiated)",
                                size, neg_w, neg_h
                            );
                            info!("  Calculated stride: {} bytes/row (16-byte aligned)", calculated_stride);
                            info!(" Actual stride: {} bytes/row", actual_stride);
                            info!(" Expected buffer size: {} bytes", expected_size);
                            info!(" Buffer type: {} (1=MemPtr, 2=MemFd, 3=DmaBuf)", data_type.as_raw());
                            info!(
                                "  Pixel format: {:?}",
                                frame_pixel_format(&proc_neg_format, config.preferred_format)
                            );

                            // Log first 32 bytes as hex to verify byte order
                            if pixel_data.len() >= 32 {
                                let hex_preview: Vec<String> =
                                    pixel_data[0..32].iter().map(|b| format!("{:02x}", b)).collect();
                                info!(" First 32 bytes (hex): {}", hex_preview.join(" "));
                            }

                            // Log stream timing from pw_stream_get_time_n
                            if let Some(ref t) = stream_time {
                                info!(
                                    "  PW timing: ticks={}, delay={}ns, queued={}/{} buffers, pressure={:.0}%",
                                    t.ticks,
                                    t.delay_nsec(),
                                    t.queued_buffers,
                                    t.queued_buffers + t.avail_buffers,
                                    t.buffer_pressure() * 100.0
                                );
                            }

                            // Log SPA metadata
                            info!(
                                "  SPA Meta: transform={:?}, header={}, crop={}, damage={} regions, cursor={}",
                                buffer_meta.transform,
                                if buffer_meta.header.is_some() { "present" } else { "absent" },
                                if buffer_meta.crop.is_some() { "present" } else { "absent" },
                                buffer_meta.damage.len(),
                                if buffer_meta.cursor.is_some() { "present" } else { "absent" },
                            );
                            if let Some(ref hdr) = buffer_meta.header {
                                info!(
                                    "  SPA Header: pts={}, seq={}, flags={:#x}",
                                    hdr.pts, hdr.seq, hdr.flags
                                );
                            }
                        }

                        if actual_stride != calculated_stride {
                            warn!("Stride mismatch detected:");
                            warn!(" Calculated: {} bytes/row", calculated_stride);
                            warn!(" Actual: {} bytes/row (from buffer size)", actual_stride);
                            warn!(" This may cause horizontal line artifacts!");
                        }

                        // Create VideoFrame from extracted pixel data
                        let pts = stream_time.as_ref().map_or(0, |t| t.now_nsec as u64);

                        // Convert SPA damage rects to the crate's DamageRegion type
                        let damage_regions: Vec<crate::ffi::DamageRegion> = buffer_meta
                            .damage
                            .iter()
                            .map(|d| crate::ffi::DamageRegion::new(
                                d.x, d.y, d.width, d.height,
                            ))
                            .collect();

                        let mut flags = FrameFlags::new();
                        if chunk_corrupted {
                            flags.set_corrupted();
                        }
                        if rows_written.get() == RowOrder::Reversed {
                            flags.set_rows_reversed();
                        }

                        let frame = VideoFrame {
                            frame_id: stream_id_for_callbacks as u64,
                            pts,
                            dts: 0,
                            duration: 16_666_667, // ~60fps default
                            width: neg_w,
                            height: neg_h,
                            stride: actual_stride,
                            format: frame_pixel_format(&proc_neg_format, config.preferred_format),
                            // PipeWire node id, same value already used for frame_id above.
                            // See the DMA-BUF branch's identical field for why this isn't a
                            // 0-based array index.
                            monitor_index: stream_id_for_callbacks,
                            buffer: crate::frame::FrameBuffer::Memory(pixel_data),
                            capture_time: SystemTime::now(),
                            damage_regions,
                            meta: buffer_meta.clone(),
                            flags,
                        };

                        // Send frame to async runtime
                        if let Err(e) = frame_tx_for_process.try_send(frame) {
                            warn!("Failed to send frame: {} (channel full, backpressure)", e);
                        } else {
                            debug!("Frame sent to async runtime");
                        }
                    } else {
                        trace!("No frame produced from buffer (empty/skip or unreadable)");
                    }
                } else {
                    warn!("No data in buffer for stream {}", stream_id_for_callbacks);
                }
            } else {
                // Reached for both a genuinely empty datas array and the rare anomaly
                // of a pw_buffer with a null inner spa_buffer (which datas_mut() reports
                // as empty). Either way the frame is skipped and the buffer requeued.
                warn!("No data blocks in buffer (empty or malformed) for stream {}", stream_id_for_callbacks);
            }
        })
        .register()
        .map_err(|e| PipeWireError::StreamCreationFailed(format!("Listener registration failed: {}", e)))?;

    info!("Stream {} callbacks registered successfully", stream_id);

    // Format negotiation parameters were built up front, before listener
    // registration, so state_changed could capture the offered-format summary.
    let pods: Vec<&Pod> = param_pod_bytes
        .iter()
        .filter_map(|bytes| Pod::from_bytes(bytes))
        .collect();

    info!(
        "Stream {} connecting with {} format param(s), dmabuf={}",
        stream_id,
        pods.len(),
        config.use_dmabuf
    );

    let mut params: Vec<&Pod> = pods;

    info!(
        stream_id,
        node_id, "Connecting stream with flags: AUTOCONNECT | MAP_BUFFERS"
    );

    // Not DRIVER: a DRIVER stream only starts graph cycles when something calls
    // pw_stream_trigger_process(), and nothing here does. Producers that drive
    // the graph themselves (Mutter, KWin, portal-wlr) win the driver election,
    // so the flag was inert there. xdg-desktop-portal-cosmic's stream is a passive
    // producer (ALLOC_BUFFERS only): with this consumer elected as driver the
    // graph never cycled and no frame was ever delivered.
    //
    // Not RT_PROCESS: that flag has PipeWire call process() on its real-time
    // data thread, where only real-time-safe calls are allowed. process() maps
    // DMA-BUFs, copies whole frames, allocates and logs. Where rtkit grants
    // the thread real-time scheduling (a systemd user service does get it),
    // RLIMIT_RTTIME applies, PipeWire sets it to 200 ms, and the kernel kills
    // the process when one stretch on that thread runs longer. The first copy
    // out of a newly mapped buffer did, on KWin with an Intel GPU. Without the
    // flag PipeWire calls process() from the main loop, once for each buffer.
    stream
        .connect(
            Direction::Input,
            None, // PW_ID_ANY - let PipeWire use node.target property
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|e| PipeWireError::ConnectionFailed(format!("Stream connect failed: {}", e)))?;

    info!(
        " Stream {} .connect() succeeded - connected to node {}",
        stream_id, node_id
    );

    // NOTE: PipeWire tutorial does NOT call set_active() for portal streams
    // AUTOCONNECT flag should handle activation automatically
    // Calling set_active(true) here might interfere with auto-connection
    info!("⏳ NOT calling set_active() - AUTOCONNECT flag should activate stream automatically");
    info!("Waiting for PipeWire to transition stream to Streaming state via main loop events");
    info!(
        " If you don't see 'Stream {} is now streaming' within 2 seconds, AUTOCONNECT failed",
        stream_id
    );

    Ok(ManagedStream {
        id: stream_id,
        stream,
        _listener,
        config,
        state: StreamState::Connecting, // Initial state
        frame_count: 0,
        frame_tx,
        holds,
        sync_policy,
        passthrough,
    })
}

/// The stream offers its formats again, which makes the producer renegotiate: a layout it hadn't offered, or
/// whether to ask for explicit sync, takes effect with the next negotiation.
fn offer_formats_again(managed: &ManagedStream) {
    let stream_id = managed.id;
    let renegotiated = build_stream_parameters(&managed.config).and_then(|(bytes, summary)| {
        let mut pods: Vec<&Pod> = bytes.iter().filter_map(|b| Pod::from_bytes(b)).collect();
        managed
            .stream
            .update_params(&mut pods)
            .map_err(|e| PipeWireError::InvalidParameter(format!("update_params for layouts failed: {e}")))
            .map(|()| summary)
    });
    match renegotiated {
        Ok(summary) => info!("Stream {stream_id}: offering layouts again ({summary})"),
        Err(e) => warn!("Stream {stream_id}: couldn't offer layouts again: {e}"),
    }
}

/// Request buffer metadata types from PipeWire via stream.update_params().
///
/// Called from param_changed after format negotiation succeeds. Without this,
/// PipeWire won't allocate space for metadata in buffer headers, and compositors
/// won't attach metadata even if they support it.
///
/// This follows the same pattern as OBS and xdg-desktop-portal-wlr.
fn request_buffer_metadata(stream: &pipewire::stream::Stream, stream_id: u32, explicit_sync: bool) -> Result<()> {
    use std::io::Cursor;

    use pipewire::spa;
    use pipewire::spa::pod::Value;
    use pipewire::spa::pod::serialize::PodSerializer;

    // Each metadata type we want must be requested as a separate SPA_PARAM_Meta object.
    // The object specifies the meta type ID and the minimum allocation size.
    // Cursor metadata carries the cursor image after the fixed struct, so its
    // size depends on the bitmap. Producers declare one fixed size (Mutter:
    // room for a 384x384 cursor) and a single fixed request of just the struct
    // never intersects with it: the meta is dropped and no cursor position or
    // shape ever arrives. Offer a range instead, as OBS and the portals do.
    const fn cursor_meta_size(width: usize, height: usize) -> i32 {
        (std::mem::size_of::<libspa_sys::spa_meta_cursor>()
            + std::mem::size_of::<libspa_sys::spa_meta_bitmap>()
            + width * height * 4) as i32
    }
    let cursor_size = Value::Choice(spa::pod::ChoiceValue::Int(spa::utils::Choice(
        spa::utils::ChoiceFlags::empty(),
        spa::utils::ChoiceEnum::Range {
            default: cursor_meta_size(64, 64),
            min: cursor_meta_size(1, 1),
            max: cursor_meta_size(1024, 1024),
        },
    )));

    // Damage is an array of spa_meta_region whose length each producer fixes
    // (Mutter 32, KWin 16). A fixed request only intersects with an identical
    // offer, so request a range and let each producer's limit win.
    let region_size = std::mem::size_of::<libspa_sys::spa_meta_region>() as i32;
    let damage_size = Value::Choice(spa::pod::ChoiceValue::Int(spa::utils::Choice(
        spa::utils::ChoiceFlags::empty(),
        spa::utils::ChoiceEnum::Range {
            default: region_size * crate::meta::MAX_DAMAGE_REGIONS as i32,
            min: region_size,
            max: region_size * crate::meta::MAX_DAMAGE_REGIONS as i32,
        },
    )));

    let meta_requests: &[(u32, usize, &str)] = &[
        (
            libspa_sys::SPA_META_Header,
            std::mem::size_of::<libspa_sys::spa_meta_header>(),
            "Header",
        ),
        (
            libspa_sys::SPA_META_VideoTransform,
            std::mem::size_of::<libspa_sys::spa_meta_videotransform>(),
            "VideoTransform",
        ),
        (
            libspa_sys::SPA_META_VideoCrop,
            std::mem::size_of::<libspa_sys::spa_meta_region>(),
            "VideoCrop",
        ),
        (
            libspa_sys::SPA_META_VideoDamage,
            std::mem::size_of::<libspa_sys::spa_meta_region>() * crate::meta::MAX_DAMAGE_REGIONS,
            "VideoDamage",
        ),
        (
            libspa_sys::SPA_META_Cursor,
            std::mem::size_of::<libspa_sys::spa_meta_cursor>(),
            "Cursor",
        ),
    ];

    let mut param_bytes_list: Vec<Vec<u8>> = Vec::new();

    for &(meta_type, meta_size, name) in meta_requests {
        // Build the Object struct directly since the property!() macro expects
        // enum types with .as_raw(), but SPA_PARAM_META_* are raw u32 constants.
        let meta_obj = spa::pod::Object {
            type_: spa::utils::SpaTypes::ObjectParamMeta.as_raw(),
            id: spa::param::ParamType::Meta.as_raw(),
            properties: vec![
                spa::pod::Property::new(libspa_sys::SPA_PARAM_META_type, Value::Id(spa::utils::Id(meta_type))),
                spa::pod::Property::new(
                    libspa_sys::SPA_PARAM_META_size,
                    if meta_type == libspa_sys::SPA_META_Cursor {
                        cursor_size.clone()
                    } else if meta_type == libspa_sys::SPA_META_VideoDamage {
                        damage_size.clone()
                    } else {
                        Value::Int(meta_size as i32)
                    },
                ),
            ],
        };

        match PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(meta_obj)) {
            Ok(serialized) => {
                param_bytes_list.push(serialized.0.into_inner());
                if meta_type == libspa_sys::SPA_META_Cursor {
                    debug!(
                        "Stream {}: requested SPA_META_Cursor ({}..{} bytes, bitmaps up to 1024x1024)",
                        stream_id,
                        cursor_meta_size(1, 1),
                        cursor_meta_size(1024, 1024)
                    );
                } else {
                    debug!(
                        "Stream {}: requested SPA_META_{} ({} bytes)",
                        stream_id, name, meta_size
                    );
                }
            }
            Err(e) => {
                warn!(
                    "Stream {}: failed to serialize SPA_META_{} request: {:?}",
                    stream_id, name, e
                );
            }
        }
    }

    if explicit_sync {
        // Explicit sync (PipeWire 1.2): the buffers carry a sync timeline and two extra sync object blocks.
        // The Buffers param that insists on it goes first and a plain one after it, so a producer without
        // explicit sync still negotiates, as the consumers that ask for it (OBS, for one) do.
        let timeline_meta = spa::pod::Object {
            type_: spa::utils::SpaTypes::ObjectParamMeta.as_raw(),
            id: spa::param::ParamType::Meta.as_raw(),
            properties: vec![
                spa::pod::Property::new(
                    libspa_sys::SPA_PARAM_META_type,
                    Value::Id(spa::utils::Id(crate::explicit_sync::SPA_META_SYNC_TIMELINE)),
                ),
                spa::pod::Property::new(libspa_sys::SPA_PARAM_META_size, Value::Int(24)),
            ],
        };
        let buffers = |data_types: i32, mandatory_meta: Option<u32>| {
            let mut properties = vec![spa::pod::Property::new(
                libspa_sys::SPA_PARAM_BUFFERS_dataType,
                Value::Int(data_types),
            )];
            if let Some(meta) = mandatory_meta {
                properties.push(spa::pod::Property {
                    key: crate::explicit_sync::SPA_PARAM_BUFFERS_META_TYPE,
                    flags: spa::pod::PropertyFlags::MANDATORY,
                    value: Value::Int(1 << meta),
                });
            }
            spa::pod::Object {
                type_: spa::utils::SpaTypes::ObjectParamBuffers.as_raw(),
                id: spa::param::ParamType::Buffers.as_raw(),
                properties,
            }
        };
        let (memory, dma_buf) = ((1 << 1) | (1 << 2), 1 << 3);
        for object in [
            buffers(dma_buf, Some(crate::explicit_sync::SPA_META_SYNC_TIMELINE)),
            buffers(memory | dma_buf, None),
            timeline_meta,
        ] {
            match PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object)) {
                Ok(serialized) => param_bytes_list.push(serialized.0.into_inner()),
                Err(e) => warn!(
                    "Stream {}: failed to serialize an explicit sync param: {:?}",
                    stream_id, e
                ),
            }
        }
        debug!("Stream {}: asked for explicit sync", stream_id);
    }

    if param_bytes_list.is_empty() {
        warn!("Stream {}: no metadata params serialized", stream_id);
        return Ok(());
    }

    // Convert bytes to Pod references
    let pods: Vec<&Pod> = param_bytes_list
        .iter()
        .filter_map(|bytes| Pod::from_bytes(bytes))
        .collect();

    if pods.is_empty() {
        warn!("Stream {}: no valid Pod objects from metadata params", stream_id);
        return Ok(());
    }

    let mut pod_refs: Vec<&Pod> = pods;

    stream.update_params(&mut pod_refs).map_err(|e| {
        PipeWireError::StreamCreationFailed(format!(
            "Stream {} failed to update params with metadata requests: {}",
            stream_id, e
        ))
    })?;

    info!(
        "Stream {}: requested {} metadata types from PipeWire",
        stream_id,
        pod_refs.len()
    );

    Ok(())
}

/// Build stream parameters for format negotiation.
///
/// When `config.use_dmabuf` is true, produces two EnumFormat pods following the
/// PipeWire 1.x MANDATORY flag pattern:
///   1. DmaBuf format with `SPA_FORMAT_VIDEO_modifier` carrying MANDATORY|DONT_FIXATE
///   2. SHM fallback without modifier property
///
/// PipeWire tries params in order and skips MANDATORY params it can't satisfy,
/// so DmaBuf is preferred but SHM works as automatic fallback.
///
/// When `config.use_dmabuf` is false, produces a single SHM-only param.
///
/// Returns the serialized pods alongside a short human-readable summary of
/// what was offered (formats, dmabuf modifier). Negotiation failures are
/// otherwise opaque — PipeWire's own error only names the failure mode
/// ("no more input formats"), not what either side actually offered — so
/// this summary is captured by the caller and logged if the stream enters
/// `StreamState::Error`, at least making our own half of the negotiation
/// unambiguous in the log.
fn build_stream_parameters(config: &StreamConfig) -> Result<(Vec<Vec<u8>>, String)> {
    use std::io::Cursor;

    use pipewire::spa;
    use pipewire::spa::pod::serialize::PodSerializer;
    use pipewire::spa::pod::{Property, PropertyFlags, Value};

    info!(
        "Building format parameters: {}x{} @ {}fps, dmabuf={}",
        config.width, config.height, config.framerate, config.use_dmabuf
    );

    let mut param_pods = Vec::new();

    // --- DmaBuf param (first = highest priority) ---
    if config.use_dmabuf {
        let mut dmabuf_obj = spa::pod::object!(
            spa::utils::SpaTypes::ObjectParamFormat,
            spa::param::ParamType::EnumFormat,
            spa::pod::property!(
                spa::param::format::FormatProperties::MediaType,
                Id,
                spa::param::format::MediaType::Video
            ),
            spa::pod::property!(
                spa::param::format::FormatProperties::MediaSubtype,
                Id,
                spa::param::format::MediaSubtype::Raw
            ),
            spa::pod::property!(
                spa::param::format::FormatProperties::VideoFormat,
                Choice,
                Enum,
                Id,
                spa::param::video::VideoFormat::BGRx,
                spa::param::video::VideoFormat::BGRx,
                spa::param::video::VideoFormat::BGRA,
                spa::param::video::VideoFormat::RGBx,
                spa::param::video::VideoFormat::RGBA
            ),
            spa::pod::property!(
                spa::param::format::FormatProperties::VideoSize,
                Choice,
                Range,
                Rectangle,
                spa::utils::Rectangle {
                    width: config.width,
                    height: config.height
                },
                spa::utils::Rectangle { width: 1, height: 1 },
                spa::utils::Rectangle {
                    width: 8192,
                    height: 8192
                }
            ),
            spa::pod::property!(
                spa::param::format::FormatProperties::VideoFramerate,
                Choice,
                Range,
                Fraction,
                spa::utils::Fraction {
                    num: config.framerate,
                    denom: 1
                },
                spa::utils::Fraction { num: 0, denom: 1 },
                spa::utils::Fraction { num: 1000, denom: 1 }
            ),
            // The ceiling a variable-rate producer may run at. Without it a compositor
            // that delivers every refresh (COSMIC, wlroots) hands over frames the
            // pipeline then drops, each one still mapped and copied.
            spa::pod::property!(
                spa::param::format::FormatProperties::VideoMaxFramerate,
                Choice,
                Range,
                Fraction,
                spa::utils::Fraction {
                    num: config.framerate.max(1),
                    denom: 1
                },
                spa::utils::Fraction { num: 1, denom: 1 },
                spa::utils::Fraction {
                    num: config.framerate.max(1),
                    denom: 1
                }
            ),
        );

        // Only MOD_LINEAR is advertised: this consumer reads buffers with a
        // plain CPU mmap, which can only interpret row-major linear layouts.
        // MOD_INVALID ("any modifier") invites tiled or host-resident
        // allocations that read back as garbage on real GPUs and all-zeros
        // on virtio-gpu. Producers that cannot supply linear skip this
        // MANDATORY param and fall through to the SHM pod below.
        // SPA Long is i64, DRM modifiers are u64 — reinterpret bits
        // A consumer that imports the buffer offers the layouts its importer takes instead
        // (`StreamConfig::dmabuf_modifiers`); a compositor on NVIDIA offers no linear one.
        let layouts: Vec<i64> = config.dmabuf_modifiers.iter().map(|&m| m as i64).collect();
        let default_layout = layouts
            .first()
            .copied()
            .unwrap_or(crate::ffi::drm_fourcc::DRM_FORMAT_MOD_LINEAR as i64);
        dmabuf_obj.properties.push(Property {
            key: spa::param::format::FormatProperties::VideoModifier.as_raw(),
            flags: PropertyFlags::MANDATORY | PropertyFlags::DONT_FIXATE,
            value: Value::Choice(spa::pod::ChoiceValue::Long(spa::utils::Choice(
                spa::utils::ChoiceFlags::empty(),
                spa::utils::ChoiceEnum::Enum {
                    default: default_layout,
                    alternatives: layouts,
                },
            ))),
        });

        let serialized =
            PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(dmabuf_obj)).map_err(|e| {
                PipeWireError::FormatNegotiationFailed(format!("DmaBuf format serialization failed: {e:?}"))
            })?;
        let bytes = serialized.0.into_inner();
        info!(
            "DmaBuf format param: {} bytes ({} layout(s), MANDATORY|DONT_FIXATE)",
            bytes.len(),
            config.dmabuf_modifiers.len()
        );
        param_pods.push(bytes);
    }

    // --- SHM fallback param (no modifier property) ---
    let shm_obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaType,
            Id,
            spa::param::format::MediaType::Video
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaSubtype,
            Id,
            spa::param::format::MediaSubtype::Raw
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            spa::param::video::VideoFormat::BGRx,
            spa::param::video::VideoFormat::BGRx,
            spa::param::video::VideoFormat::BGRA,
            spa::param::video::VideoFormat::RGBx,
            spa::param::video::VideoFormat::RGBA
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle {
                width: config.width,
                height: config.height
            },
            spa::utils::Rectangle { width: 1, height: 1 },
            spa::utils::Rectangle {
                width: 8192,
                height: 8192
            }
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction {
                num: config.framerate,
                denom: 1
            },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction { num: 1000, denom: 1 }
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoMaxFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction {
                num: config.framerate.max(1),
                denom: 1
            },
            spa::utils::Fraction { num: 1, denom: 1 },
            spa::utils::Fraction {
                num: config.framerate.max(1),
                denom: 1
            }
        ),
    );

    let serialized = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(shm_obj))
        .map_err(|e| PipeWireError::FormatNegotiationFailed(format!("SHM format serialization failed: {e:?}")))?;
    let bytes = serialized.0.into_inner();
    info!("SHM fallback format param: {} bytes", bytes.len());
    param_pods.push(bytes);

    info!(
        "Format negotiation: {} param(s) built (dmabuf={})",
        param_pods.len(),
        config.use_dmabuf
    );

    let summary = if config.use_dmabuf {
        "offered: [1] DmaBuf formats=[BGRx,BGRA,RGBx,RGBA] modifier=MOD_LINEAR(MANDATORY); \
         [2] SHM formats=[BGRx,BGRA,RGBx,RGBA] (no modifier)"
            .to_string()
    } else {
        "offered: [1] SHM formats=[BGRx,BGRA,RGBx,RGBA] (no modifier)".to_string()
    };

    Ok((param_pods, summary))
}

/// The time on `CLOCK_MONOTONIC`.
fn monotonic_now() -> Option<Duration> {
    nix::time::clock_gettime(nix::time::ClockId::CLOCK_MONOTONIC)
        .ok()
        .map(Duration::from)
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[tokio::test]
    async fn frame_sender_leaves_a_wakeup_for_a_consumer_that_waits_late() {
        let (tx, rx) = std_mpsc::sync_channel(1);
        let (sender, ready) = FrameSender::new(tx);
        let frame = || VideoFrame::new(1, 2, 2, 8, PixelFormat::BGRx, 0);

        sender.try_send(frame()).unwrap();
        tokio::time::timeout(Duration::from_millis(100), ready.notified())
            .await
            .expect("the send must leave a permit for a consumer that was not yet waiting");
        assert!(rx.try_recv().is_ok());

        sender.try_send(frame()).unwrap();
        assert!(matches!(
            sender.try_send(frame()),
            Err(std_mpsc::TrySendError::Full(()))
        ));
    }

    #[test]
    fn test_thread_manager_creation() {
        // Cannot test without valid FD from portal
        // Full tests require integration testing with actual portal
    }

    /// A file of `height` rows, each filled with its row number, to map the way a MemFd buffer is.
    fn file_of_rows(height: u8, stride: usize) -> std::fs::File {
        use std::io::Write;

        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "lamco-pipewire-rows-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("a file in the temporary directory");
        std::fs::remove_file(&path).expect("the file was just made");
        for row in 0..height {
            file.write_all(&vec![row; stride]).expect("a row written");
        }
        file
    }

    #[test]
    fn a_memfd_copy_as_stored_is_the_buffer_unchanged() {
        use std::os::fd::AsRawFd;

        let file = file_of_rows(6, 64);
        let mut out = Vec::new();
        let written =
            mmap_fd_buffer(file.as_raw_fd(), 6 * 64, 0, 6, RowOrder::AsStored, &mut out).expect("the file maps");
        assert_eq!(written, RowOrder::AsStored);
        let expected: Vec<u8> = (0..6u8).flat_map(|row| std::iter::repeat_n(row, 64)).collect();
        assert_eq!(out, expected);
    }

    #[test]
    fn a_reversed_memfd_copy_is_the_buffer_flipped_top_to_bottom() {
        use std::os::fd::AsRawFd;

        let file = file_of_rows(6, 64);
        let mut out = Vec::new();
        let written =
            mmap_fd_buffer(file.as_raw_fd(), 6 * 64, 0, 6, RowOrder::Reversed, &mut out).expect("the file maps");
        assert_eq!(written, RowOrder::Reversed);
        let expected: Vec<u8> = (0..6u8).rev().flat_map(|row| std::iter::repeat_n(row, 64)).collect();
        assert_eq!(out, expected);
    }

    #[test]
    fn a_reversed_dmabuf_copy_is_the_buffer_flipped_top_to_bottom() {
        use std::os::fd::AsRawFd;

        // The sync ioctl fails on a plain file and is ignored, as it is on any
        // buffer that isn't a DMA-BUF; the copy is what this checks.
        let file = file_of_rows(6, 64);
        let cache: DmaBufCache = StdArc::new(parking_lot::Mutex::new(HashMap::new()));
        let mut stored = Vec::new();
        let mut reversed = Vec::new();
        assert_eq!(
            mmap_dmabuf_into(file.as_raw_fd(), 6 * 64, 0, &cache, 6, RowOrder::AsStored, &mut stored),
            Some(RowOrder::AsStored)
        );
        assert_eq!(
            mmap_dmabuf_into(
                file.as_raw_fd(),
                6 * 64,
                0,
                &cache,
                6,
                RowOrder::Reversed,
                &mut reversed
            ),
            Some(RowOrder::Reversed)
        );
        let flipped: Vec<u8> = stored.as_chunks::<64>().0.iter().rev().flatten().copied().collect();
        assert_eq!(reversed, flipped);
        for (_, (mapping, size)) in cache.lock().drain() {
            // SAFETY: the mapping and its size were recorded when the mmap above succeeded,
            // and nothing reads it after this.
            unsafe {
                let _ = nix::sys::mman::munmap(mapping.0, size);
            }
        }
    }

    #[test]
    fn a_direct_cursor_update_arrives_as_a_cursor_only_buffer_does() {
        use crate::frame::RawFrameData;
        use crate::meta::CursorMeta;

        let (raw_tx, raw_rx) = std_mpsc::channel();
        let mut manager = PipeWireThreadManager::new_direct(raw_rx, 64, 32);

        let pointer = CursorMeta {
            id: 1,
            position: (10, 20),
            hotspot: (3, 1),
            bitmap_offset: 0,
            bitmap: None,
        };
        let mut update = RawFrameData::new(Vec::new());
        update.cursor = Some(pointer.clone());
        update.cursor_only = true;
        raw_tx.send(update).expect("the adapter is listening");
        let frame = manager
            .recv_frame_timeout(Duration::from_secs(5))
            .expect("the adapter passes the frame on");
        assert!(frame.meta.cursor_only_update && frame.flags.is_corrupted());
        assert_eq!(frame.meta.cursor.map(|c| (c.id, c.position)), Some((1, (10, 20))));

        let mut content = RawFrameData::new(vec![0; 64 * 32 * 4]);
        content.cursor = Some(pointer);
        raw_tx.send(content).expect("the adapter is listening");
        let frame = manager
            .recv_frame_timeout(Duration::from_secs(5))
            .expect("the adapter passes the frame on");
        assert!(!frame.meta.cursor_only_update && !frame.flags.is_corrupted());
        assert!(frame.meta.cursor.is_some());

        manager.shutdown().expect("the adapter stops");
    }

    #[test]
    fn a_direct_frame_is_stamped_with_its_presentation_time_or_its_arrival() {
        use crate::frame::RawFrameData;

        let (raw_tx, raw_rx) = std_mpsc::channel();
        let mut manager = PipeWireThreadManager::new_direct(raw_rx, 64, 32);
        let receive = |raw| {
            raw_tx.send(raw).expect("the adapter is listening");
            manager
                .recv_frame_timeout(Duration::from_secs(5))
                .expect("the adapter passes the frame on")
        };

        let mut presented = RawFrameData::new(vec![0; 64 * 32 * 4]);
        presented.presentation_time = Some(Duration::new(1234, 5678));
        let frame = receive(presented);
        assert_eq!((frame.pts, frame.dts), (1_234_000_005_678, 1_234_000_005_678));

        let nanos = || u64::try_from(monotonic_now().expect("clock").as_nanos()).expect("nanoseconds");
        let before = nanos();
        let unknown = receive(RawFrameData::new(vec![0; 64 * 32 * 4]));
        assert!(
            unknown.pts >= before && unknown.pts <= nanos(),
            "arrival time: {}",
            unknown.pts
        );

        manager.shutdown().expect("the adapter stops");
    }

    #[test]
    fn a_direct_frame_carries_its_damage_and_none_means_the_whole_frame() {
        use crate::frame::RawFrameData;
        use crate::meta::DamageRect;

        let (raw_tx, raw_rx) = std_mpsc::channel();
        let mut manager = PipeWireThreadManager::new_direct(raw_rx, 64, 32);

        let mut damaged = RawFrameData::new(vec![0; 64 * 32 * 4]);
        damaged.damage = vec![DamageRect {
            x: 8,
            y: 4,
            width: 16,
            height: 2,
        }];
        raw_tx.send(damaged).expect("the adapter is listening");
        let frame = manager
            .recv_frame_timeout(Duration::from_secs(5))
            .expect("the adapter passes the frame on");
        let regions: Vec<_> = frame
            .damage_regions
            .iter()
            .map(|r| (r.x, r.y, r.width, r.height))
            .collect();
        assert_eq!(regions, [(8, 4, 16, 2)]);
        let meta_damage: Vec<_> = frame
            .meta
            .damage
            .iter()
            .map(|r| (r.x, r.y, r.width, r.height))
            .collect();
        assert_eq!(meta_damage, [(8, 4, 16, 2)]);

        raw_tx
            .send(RawFrameData::new(vec![0; 64 * 32 * 4]))
            .expect("the adapter is listening");
        let whole = manager
            .recv_frame_timeout(Duration::from_secs(5))
            .expect("the adapter passes the frame on");
        assert!(whole.damage_regions.is_empty() && whole.meta.damage.is_empty());
        assert!(whole.has_significant_damage(1.0), "no damage reads as the whole frame");

        manager.shutdown().expect("the adapter stops");
    }
}
