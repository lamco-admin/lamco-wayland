# Changelog

All notable changes to lamco-pipewire will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.11.2] - 2026-12-16

### Fixed
- **Documentation matches the crate.** The Quick Start and error handling examples are compiled
  doctests now, and the Quick Start wraps the portal's raw file descriptor in an `OwnedFd` as
  `connect` needs. The requirements say Rust 1.95, not 1.77. The performance figures are described as
  design targets, since the crate has no benchmarks, and the claim of SIMD implementations in
  `format` is gone because the conversions are scalar.
- **`supported_formats()` lists what a stream offers.** It listed nine formats, and the stream's
  format list has only `BGRx`, `BGRA`, `RGBx` and `RGBA`, so a caller was told about formats no
  capture delivers. It returns those four now, in the stream's order of preference. `PixelFormat`
  and `convert_format` are unchanged, and no format is added to the negotiation.
- **`convert_format` honors strides for NV12 and I420.** It read the planes as packed and wrote the
  BGRA rows at `width * 4`, so the rows came out in the wrong place whenever the source rows were
  padded or the destination stride (`lamco-video` aligns it to 64 bytes) was not `width * 4`. The
  source stride is now the luma plane's, with the chroma planes derived from it, and the destination
  stride is where each row goes. A source stride under the width still reads packed planes. A
  buffer too short for the picture is an error. YUY2 already did this.
- **`convert_format` returns an error for a buffer that is too short.** A same-format conversion into a
  destination shorter than the picture panicked on a slice index. It now returns
  `FormatConversionFailed`, and checks the source the same way.

## [0.11.1] - 2026-12-15

### Added
- `nix` is built with its `time` feature, for the arrival time of a direct frame. A packager that
  builds against a system `nix` needs that feature enabled.
- **A frame from a direct channel can carry its presentation time.**
  `RawFrameData::presentation_time` is the time the source's compositor gave, on
  `CLOCK_MONOTONIC`.
- **A direct channel carries the pointer.** `RawFrameData::cursor` is a `CursorMeta`, and
  `RawFrameData::cursor_only` sends a pointer change on as a cursor-only buffer arrives from
  PipeWire. A frame with a new pointer image is never dropped by the frame gate.

### Fixed
- **A direct frame's `pts` is a real time.** The adapter made it up as the frame count times
  33.3 ms. It's now the source's presentation time, or the frame's arrival on `CLOCK_MONOTONIC`
  when the source gives none.

## [0.11.0] - 2026-12-06

### Added
- **A frame says what its producer claims about the layout of its rows.** `BufferMeta::claim()` and
  `VideoFrame::claim()` give an `OrientationClaim` from the new `lamco-frame-orientation` crate:
  The transform metadata when the producer sent it, followed by a flip top to bottom when the chunk
  stride is negative (a negative stride with no transform metadata is that flip alone), and
  `Unknown` when the producer said nothing. Nothing said isn't a claim of upright: KWin 6.0 to 6.7
  delivers bottom-up memory buffers with no transform and a positive stride when it composites with
  OpenGL ES.
- **The copy can write a frame's rows in reverse order.** A consumer that has found its frames
  arrive bottom-up sets the handle from `PipeWireThreadManager::copy_orientation()` to
  `FrameTransform::VerticalFlip`, and the copy out of PipeWire's buffer, which already touches
  every byte, writes the rows the other way round. `VideoFrame::applied()` and
  `FrameFlags::ROWS_REVERSED` say whether a frame's rows were reversed. The handle starts as
  `Upright`, so nothing changes until it's set.
- **A frame from a direct channel carries its damage.** `RawFrameData::damage` holds the regions
  the source knows changed, as `DamageRect`s; empty means the source doesn't know, which is the
  whole frame. The direct-channel adapter passes it on in `VideoFrame::damage_regions` and
  `VideoFrame::meta.damage`, as the PipeWire path does, where before it always left both empty.

### Changed
- `BufferMeta::damage`, `VideoFrame::damage_regions`, `RawFrameData::damage` and
  `CursorMeta::position` say which coordinates they're in: Those of the picture as its producer
  declares it. A declared transform moves them along with the pixels; a correction found by
  checking the pixels, or set by hand, doesn't.
- Breaking: `RawFrameData` is `#[non_exhaustive]`, so a struct literal no longer compiles outside
  this crate. Build one with `RawFrameData::new(data)`, which leaves every other field unknown
  (`None`, and empty damage), and set the fields the source knows on it. A field added later won't
  break that code.

## [0.10.3] - 2026-11-26

### Fixed
- **The kernel no longer kills a process that captures the screen from a systemd user service.**
  The capture stream was connected with `RT_PROCESS`, so PipeWire called the frame callback on its
  real-time data thread. That callback maps DMA-BUFs, copies whole frames, allocates and logs, none
  of which PipeWire allows there. Where rtkit grants the thread real-time scheduling, which a user
  service gets and an ssh session doesn't, `RLIMIT_RTTIME` applies. PipeWire sets it to 200 ms, and
  the kernel sends SIGKILL when one stretch on that thread runs longer. The first copy out of a
  newly mapped buffer did. It was seen on KWin 6.8 with an Intel GPU, where two of three starts died
  within a second. The stream is now connected without the flag, so PipeWire calls the callback
  from the main loop, still once for each buffer. Audio streams keep `RT_PROCESS`. Their callbacks
  do a small, bounded amount of work for each period.

## [0.10.2] - 2026-11-25

### Changed
- `parking_lot` 0.13, whose locks wake their waiters after the lock is released and are faster
  under contention. It no longer makes an unlock fair on its own from time to time; nothing here
  relied on that.
- The minimum Rust version is 1.95, which `parking_lot` 0.13 requires. 0.10.1 is the last release
  that builds on Rust 1.89.

## [0.10.1] - 2026-11-25

### Changed
- `nix` 0.32 is accepted as well as 0.30 and 0.31 (`>=0.30, <0.33`), so a build that already
  carries it doesn't get a second copy. The memory-mapping calls this crate uses are the same in
  all three.

## [0.10.0] - 2026-11-19

### Added
- A stream can target its node by PipeWire serial. `StreamConfig::target_serial` (builder
  `with_target_serial`), and `StreamInfo::pipewire_serial` and `MonitorInfo::pipewire_serial` for
  the streams the manager and the coordinator make, carry the serial the ScreenCast portal gives
  from interface version 6 (`pipewire-serial`). The stream then sets `target.object` to it instead
  of `node.target` to the node id: a node id can be handed to a new node once the old one is gone,
  a serial never is. Without a serial nothing changes.

### Changed
- Breaking: `StreamConfig`, `StreamInfo` and `MonitorInfo` have a new public field, so code that
  builds them as struct literals adds `target_serial` or `pipewire_serial` (`None` keeps the old
  behaviour).

## [0.9.0] - 2026-11-16

### Added
- `PipeWireThreadManager::set_frame_buffer_reuse` lets the streams a manager creates reuse their
  captured frames' pixel buffers instead of allocating one for every frame. It's off by default,
  so nothing changes for a consumer that doesn't call it. A stream with reuse on keeps the last
  four buffers it handed out and copies the next frame into one no frame still holds, so in
  steady state capture allocates nothing per frame, and a frame that is copied and then dropped
  (empty, undersized, or with the channel full) costs no allocation either. Each copy is a
  frame-sized `Vec` (4 MB at 1280x800, 8.3 MB at 1920x1080) allocated on PipeWire's thread and
  usually freed on another, which glibc keeps in that thread's arena, so without reuse a long
  session's resident memory keeps the freed frames. With reuse on, a frame's
  `FrameBuffer::Memory` `Arc` is shared with its stream: `Arc::try_unwrap` and `Arc::get_mut` on
  it fail, `Arc::make_mut` copies it, and each stream holds up to four frame-sized buffers.

## [0.8.7] - 2026-11-15

### Added
- `convert_format` takes `BGRx` as a target wherever it took `BGRA`. The two share a byte
  layout and differ only in what the fourth byte means, so every conversion that writes
  one now writes the other. `BGRA` and `BGRx` convert to each other, `RGBx` is accepted as
  a source, and a source without alpha gets an opaque fourth byte. Before this a consumer
  that asked for `BGRx` was refused every source except `BGRx` itself, so lamco-video's
  bitmap converter couldn't take a `BGRA` frame, which is what Hyprland's capture
  delivers.

### Fixed
- A `BGRA` or `BGRx` buffer converts to the same format when only the stride differs. It
  was refused as an unsupported conversion.

## [0.8.6] - 2026-11-01

### Fixed
- A cursor-only buffer with no pixels, which is how Mutter sends a change of the pointer
  alone, reaches the consumer as a frame with an empty buffer and `cursor_only_update`
  set, instead of being dropped with its cursor metadata. On GNOME a new pointer shape,
  a hidden pointer or a move over a still screen used to be lost until the screen
  changed. The frame is flagged corrupted, so `is_valid()` is false for it; a consumer
  that applies only its cursor, as for KWin's full-size cursor-only buffers, needs no
  change.
- Cursor metadata with SPA's invalid id 0, "no new cursor data", comes through as a
  `CursorMeta` with `id` 0 and every other field zero, instead of as no cursor at all, and
  a corrupted buffer that carries it is a cursor-only update. Mutter, KWin and the COSMIC
  portal write id 0 when the pointer isn't on the stream, so a consumer that knows its
  producer can now tell. The crate doesn't read anything more into it: a consumer that
  uses a `CursorMeta`'s position should skip id 0.
- A cursor bitmap with data offset 0, SPA's "no image data (invisible)", comes through as
  a bitmap with zero size and no pixels, instead of as no bitmap, which reads as "shape
  unchanged". One with SPA's invalid format 0 still doesn't come through.

## [0.8.5] - 2026-10-30

### Changed
- An audio capture that finds no sink to link to now logs "Audio capture ended: PipeWire
  has no sink on this host to capture" at INFO, instead of a WARN saying clients get no
  sound. What follows is the caller's to decide, and lamco-rdp-server makes its own sink
  then, so the WARN contradicted the next line of its log.

## [0.8.4] - 2026-10-25

### Added
- `spawn_ranked_virtual_microphone`, `VirtualMicrophone::with_session_priority` and
  `DEFAULT_SOURCE_PRIORITY`: A virtual microphone with a `priority.session`, so the
  session manager can make it the default source. `DEFAULT_SOURCE_PRIORITY` (3000) ranks
  it above every device WirePlumber 0.5 ranks (ALSA capture up to 2500, Bluetooth
  sources 2010) for as long as it exists, after which the previous default returns; a
  default the user chose explicitly still wins. It's meant for a remote desktop's
  microphone, which applications recording the default source otherwise never hear.
  `spawn_virtual_microphone` is unchanged and sets no priority.

## [0.8.3] - 2026-10-25

### Fixed
- A microphone started on an `AudioHost` is ranked one above the host's sink
  (`priority.session`). WirePlumber 0.5 offers sinks' monitors as default-source
  candidates and ranks every candidate by that priority, so the sink, which has a
  high one to become the default sink, beat the microphone, which had none, and
  applications recording the default source recorded what they played.
  `spawn_virtual_microphone` is unchanged and still sets no priority.

## [0.8.2] - 2026-10-24

### Added
- `AudioHost`, `AudioHostConfig` and `spawn_audio_host`: One thread owning a PipeWire
  connection handed in as a connected socket, with a sink created on it for
  applications to play into, and captures of that sink and virtual microphones
  started and stopped on the same connection. For a process that can't reach the
  user's PipeWire socket itself, such as a VDI session running as another user.
  The sink takes the user's default by priority and goes with the connection.
- The `audio_host` example runs one on a connection to this user's PipeWire.

### Changed
- The capture and virtual microphone streams are built by functions that take the
  connection, so both the spawn functions and the audio host use them. No change
  to what `spawn_audio_capture` or `spawn_virtual_microphone` do.
- The license files name Lamco Development LLC and 2026. They said
  "Copyright 2025 Lamco".

## [0.8.1] - 2026-10-19

### Fixed
- The stream is no longer connected with `StreamFlags::DRIVER`. Nothing in this
  crate triggers a graph cycle, so a producer that is not itself a driver (COSMIC's
  screencast node) never ran and delivered no frames.
- `VideoFrame::format` is the format the stream negotiated, not the one that was
  requested. A producer that only offers RGBA (COSMIC) had its frames labelled BGRx,
  which swapped red and blue.
- Both format offers carry `SPA_FORMAT_VIDEO_maxFramerate` as a range topped by the
  configured frame rate, so a variable-rate producer can limit itself to what the
  consumer will use. Without it COSMIC streamed every refresh (47 fps) to a consumer
  that dropped 96% of the frames after mapping and copying them.

### Added
- `FrameGate` and `GateSampler` (`gate` module). A consumer that has seen a run of
  unchanged frames from a source that keeps sending to a still desktop asks for one
  frame per interval; the capture then declines the others before mapping and copying
  their pixels. A frame whose cursor changed is always taken, and `FrameGate::open`
  returns to every frame at once.
- `PipeWireThreadManager::set_frame_gate` attaches a gate to the streams created
  after the call, and `PipeWireThreadManager::new_direct_gated` takes one for the
  direct-channel source. Nothing changes for a consumer that doesn't call them.

## [0.8.0] - 2026-09-30

### Breaking
- `RawFrameData` has a new public field, `monitor_index: Option<u32>`, and
  `BufferMeta` has a new public field, `cursor_only_update: bool`. Neither struct
  is `#[non_exhaustive]`, so code that builds either with a struct literal, or
  destructures it exhaustively, must add the field. Code that only reads fields
  is unaffected.
- `MAX_DAMAGE_REGIONS` is now 32 (was 16); see the damage-metadata fix below.

### Added
- `RawFrameData::monitor_index`: the real per-output identifier a frame was
  captured from. `PipeWireThreadManager::new_direct` hardcoded
  `VideoFrame::monitor_index` to 0 for every frame, which is right for one
  stream and wrong once a caller multiplexes several monitors through one
  channel. The adapter uses the field when the caller sets it and falls back
  to 0 when it does not.
- `BufferMeta::cursor_only_update`: a best guess that a
  `SPA_CHUNK_FLAG_CORRUPTED` chunk is a cursor-only update rather than a failed
  paint. Mutter marks a buffer that only moves the cursor as corrupted with size
  0, the same signature as a genuine recording failure. Such a buffer is now
  flagged, logged at debug and kept out of the corrupted count, so storm and
  scanout-freeze detection see only buffers that look like real failures. A
  recycled slot can carry stale cursor metadata, so this is a heuristic.
- `PipeWireThreadManager::frame_notify()`: a `tokio::sync::Notify` signalled
  after every queued frame, so a consumer can await the next frame once
  `try_recv_frame()` comes back empty instead of polling on a timer.

### Fixed
- The virtual microphone source never streamed. It negotiated cleanly and
  appeared to work, but delivered no audio: `ALLOC_BUFFERS` made `start_node()`
  fail with EINVAL once the adapter negotiated buffers, the missing
  `AUTOCONNECT` left the stream unlinked, and without `node.always-process` a
  follower node stays suspended and `process()` is never called.
- The virtual microphone filled the whole mapped buffer every cycle. PipeWire
  maps a buffer many quanta long but asks for one quantum per cycle, so the
  ring drained faster than real time and about 18% of the audio was lost as
  45 ms gaps every 256 ms. Each cycle now writes the requested number of frames.
- The rate-limited corrupted-buffer warning reported the manager-wide count for
  every stream, so a second stream's first warning carried the first stream's
  total. The line now reports the stream's own count. An empty corrupted buffer
  carries no pixels and is skipped before a frame is built, so it logs at debug
  instead of claiming to forward it; it still counts, since an empty buffer is
  what a scanout freeze produces.
- A buffer flagged `SPA_CHUNK_FLAG_CORRUPTED` that carries a cursor update is
  now classified as cursor-only whatever its chunk size. Mutter zeroes the
  size on those buffers, but KWin keeps the full size and relies on the flag
  alone, so KWin cursor-only buffers were treated as ordinary corrupted frames.
- Damage metadata is requested as a size range of 1 to 32 rectangles instead
  of a fixed 16. Mutter offers up to 32 and KWin 16; a fixed size only
  intersects an identical offer, so the range lets each compositor settle on
  its own maximum. `MAX_DAMAGE_REGIONS` is now 32.
- Cursor metadata is requested as a size range (bitmaps from 1x1 up to
  1024x1024) instead of a fixed `sizeof(spa_meta_cursor)`. Producers declare
  one fixed size that includes room for the cursor bitmap (Mutter: 384x384),
  so the old request never intersected with it: the meta was dropped and no
  cursor position or shape ever reached the consumer.
- Audio capture on a host with no PipeWire sink logged `ERROR Audio stream
  error: no target node available` at every session start. It is now a
  single warning saying there is no audio output to capture.

### Changed
- The PipeWire thread now waits in `loop.iterate()` (up to 20 ms) instead of
  a non-blocking iterate plus a fixed 5 ms sleep, which woke it 200 times a
  second on an idle desktop. PipeWire events are still handled the moment
  they arrive; commands and shutdown are picked up within 20 ms.

## [0.7.0] - 2026-09-10

### Added
- **Virtual microphone source.** `spawn_virtual_microphone`/`VirtualMicrophone`/
  `VirtualMicrophoneHandle`/`PlaybackConfig`, the mirror image of the existing
  audio capture engine: instead of reading PCM from an existing sink/source,
  this creates a new `Audio/Source` node (selectable as an input device by
  other applications, e.g. in a mic picker) fed by PCM pushed in through a
  channel. Carries no protocol knowledge of any kind; a consumer decoding some
  wire format (MS-RDPEAI, say) pushes decoded PCM into the handle's `sender`.
  Uses the same `media.class`/`media.category` convention this workspace's own
  `xdg-desktop-portal-generic` already uses for its `Video/Source`
  screen-capture node: `media.category=Capture` describes what consumers do
  with the node, not the local `pw_stream` direction (`Output`, since this
  side produces the data). No `AUTOCONNECT` (the node is a device, not a
  client connecting to one) and no `DRIVER` flag (unlike the video precedent,
  PipeWire's audio graph already has a driver clock). Internally bounded by a
  200ms ring buffer that drops the oldest bytes on overflow and silence-pads
  on underrun, absorbing the mismatch between an external producer's arrival
  cadence and PipeWire's own driver-clock cadence.

### Changed
- **Bumped to 0.7.0 rather than another 0.6.x patch.** This crate has been on
  the 0.6.x line for a long time under a project convention that treated
  patch bumps as sufficient for both features and fixes; the virtual
  microphone addition is a good boundary to start using minor bumps for new
  public API going forward. The 0.5.x compatibility line is no longer
  maintained in parallel.

## [0.6.14] - 2026-09-05

### Changed
- Widened the `nix` dependency to `>=0.30, <0.32`. Only the long-stable
  `mman` feature (`mmap`/`munmap`) is used, so 0.30 works as well as 0.31;
  the pin to exactly 0.31 was unnecessarily tight.

## [0.6.13] - 2026-08-30

### Added
- **`SPA_PARAM_Tag` support: read the tags a producer publishes, and publish
  tags back.** Tags are how a producer annotates a stream with information that
  is neither format nor buffer layout, and how a consumer answers. They arrive
  on the existing `param_changed` callback, so reading them needed no new
  subscription. GNOME's Mutter uses this on a virtual-monitor stream: it
  publishes the logical monitor's scale as `org.gnome.scale`, and reads
  `org.gnome.preferred-scale` back to decide which scale to apply. Nothing in
  this crate is GNOME-specific; the mechanism is PipeWire's own.
  - `PipeWireThreadManager::stream_tags()` returns the tags last published, as a
    snapshot. The producer republishes the entire set when anything changes, so
    it is replaced wholesale rather than merged.
  - `PipeWireThreadManager::set_stream_tags()` publishes tags upstream via
    `pw_stream_update_params`, which has to run on the PipeWire thread, so it
    goes through the command channel and blocks until applied.
  - `tags::{StreamTags, TagDirection, parse_tag_pod, build_tag_pod}` are public
    for consumers that want to build or inspect a tag pod directly.

  **Nothing is persisted, deliberately.** A tag describes the stream as it is
  now and is meaningless once that stream is gone, so caching one past its
  stream is the same class of mistake as caching a buffer mapping past its
  buffer. libspa 0.10 does not wrap this: `ParamType` has no `Tag` constant and
  the `spa_tag_parse` helpers are static inline C its bindings do not expose, so
  the object is read and written through the pod (de)serializer using the raw
  constants, with no new unsafe code.

## [0.6.12] - 2026-08-30

### Fixed
- **The DMA-BUF mmap cache no longer serves a destroyed buffer's pixels.** The
  cache is keyed by raw file descriptor and had no per-buffer eviction, only a
  full clear at stream teardown. An `mmap` keeps its mapping alive after the
  descriptor is closed, and the kernel reuses low descriptor numbers, so once
  PipeWire destroyed a buffer generation (which `clear_buffers()` does on every
  format renegotiation, a resolution change being the ordinary cause) a
  descriptor number from the new generation could hit the old entry and be
  served the previous generation's pixels, at the previous generation's size,
  with nothing failing anywhere. The stream's `remove_buffer` callback is now
  wired and unmaps the entry for each of the buffer's descriptors, which is the
  only notification PipeWire gives that this is happening. As a second guard, a
  cache hit is now rejected when the cached mapping is smaller than the read
  being asked for, rather than the cached size being discarded.

### Added
- `BufferMeta::mappable` reports whether the producer set
  `SPA_DATA_FLAG_MAPPABLE` on the block. Reading a block without it is out of
  contract, and the read does not fail: mapping host-resident GPU memory
  succeeds and returns zeros, which is why the absence has to be read rather
  than inferred from a failed call. Mutter sets the flag on its MemFd path and
  deliberately withholds it on its DMA-BUF path. Taking a CPU copy without it
  now logs a rate-limited warning naming the reason, so an all-black capture is
  traceable to its cause instead of looking like an encoder fault.
- `BufferMeta::chunk_empty` reports `SPA_CHUNK_FLAG_EMPTY`. SPA defines this as
  valid media-neutral content (black for video) offered as an optimization
  hint, not as an absence, so it deliberately does not gate delivery: a screen
  that has genuinely gone black still has to reach the client. It is forwarded
  so an encoder can choose to reuse its previous output.
- `HeaderMeta::is_discont()`, `is_corrupted()` and `has_gap()` interpret the
  `SPA_META_Header` flags the crate was already storing as a raw integer but
  never reading. The header-level corrupted bit is independent of the
  chunk-level one, so both are now available.
- `ffi::spa_flags` carries the SPA constants that libspa 0.10's `DataFlags` and
  `ChunkFlags` do not define (`DataFlags` stops at `DYNAMIC`, `ChunkFlags`
  defines only `CORRUPTED`), so they are invisible through the safe API even
  though producers set them.

## [0.6.11] - 2026-08-29

### Added
- `PipeWireThreadManager::corrupted_buffer_count()` reports how many buffers the
  producer has marked `SPA_CHUNK_FLAG_CORRUPTED` since the manager started.
  Corrupted buffers usually carry `chunk->size == 0` and are dropped before a
  `VideoFrame` is built, so a consumer that only watches the frame channel
  cannot distinguish "compositor has nothing new to send" from "compositor is
  producing nothing but corrupted buffers" (the signature of the Mutter
  direct-scanout screencast freeze, GNOME/mutter#3903). Sampling this counter
  separates the two.

### Changed
- The `SPA_CHUNK_FLAG_CORRUPTED` warning is now rate limited: the first
  occurrence and then every hundredth, each carrying the running total. A
  compositor stuck in direct scanout flags its whole buffer pool at frame rate
  (978 in a 63 second session on GNOME 50.4), which previously drowned the log.

## [0.6.10] - 2026-08-26

### Changed
- **Stream timing now goes through pipewire-rs's own safe `Stream::time()`**
  (added in pipewire-rs 0.10.0 via upstream MR !268) instead of an in-crate
  unsafe wrapper around raw `pw_stream_get_time_n()`. No change to this
  crate's own public `StreamTime` / `get_stream_time` surface; downstream
  consumers are unaffected. Enables the `v0_3_57` feature on the `pipewire`
  dependency (cascades to `v0_3_50`, which `Stream::time()` needs internally
  to reach the `_n` variant and to expose `buffered`/`queued_buffers`/
  `avail_buffers`); does not raise this crate's documented libpipewire floor,
  since 0.3.62 already exceeds 0.3.57.

## [0.4.5] - 2026-06-14

### Fixed
- **Damage detection on aarch64 (NEON)**: the NEON pixel-comparison kernel summed
  the per-byte "exceeds threshold" mask with an 8-bit horizontal add
  (`vaddvq_u8`), which overflowed once more than one byte in a 16-byte chunk
  changed. A fully-changed tile reduced to zero, so changed regions reported no
  damage and incremental encoding silently broke on arm64. The kernel now reduces
  one count per BGRA pixel (alpha ignored) with a 32-bit horizontal add that
  cannot overflow, matching the scalar reference exactly.
- **AVX2 threshold comparison**: replaced the signed `_mm256_cmpgt_epi8` (wrong
  once a channel difference exceeds 127) with an unsigned saturating-subtract
  test, and switched to the same per-pixel reduction. Removes the previous
  byte-count/3 approximation; results now match the scalar path.

### Added
- Property test asserting the dispatched SIMD path (AVX2/NEON/scalar) equals the
  scalar reference across varied buffer lengths and thresholds.

## [0.4.4] - 2026-06-09

### Fixed
- **DMA-BUF modifier negotiation**: advertise `DRM_FORMAT_MOD_LINEAR` instead of
  `DRM_FORMAT_MOD_INVALID`. This consumer reads buffers with a plain CPU mmap,
  which can only interpret row-major linear layouts; "any modifier" invited
  tiled or host-resident allocations that read back as garbage on real GPUs and
  all-zeros on virtio-gpu. Producers that cannot supply linear skip the
  MANDATORY DmaBuf pod and fall through to the SHM/MemFd fallback.
- **Negotiated-modifier guard**: the process callback stores the modifier
  fixated in `param_changed` and refuses to CPU-read a DMA-BUF whose layout is
  not linear (throttled error, frame skipped). The passthrough descriptor now
  carries the negotiated modifier instead of a hardcoded 0.
- **Direct-frame-adapter shutdown gate**: the adapter thread blocked on
  `recv()` until the upstream sender dropped, which never happened on SIGINT —
  the process kept running for minutes after the visible shutdown sequence.
  The adapter now polls a shutdown flag on a 250ms `recv_timeout` loop and the
  manager notifies it on shutdown. Also adds rate-limited drop warnings and a
  10-second ingress heartbeat.
- **DestroyStream reentrancy**: DMA-BUF cache cleanup uses `try_borrow_mut`
  instead of `borrow_mut`, preventing a `BorrowMutError` panic when PipeWire
  dispatches reentrantly during stream destruction (observed on resize).

### Changed
- Per-frame capture logging demoted from `info` to `trace`/`debug`. The
  process/buffer path logged 7+ info lines per captured frame (200+ journal
  lines per second at 30fps). First-frames analysis and one-time negotiation
  logging keep their levels.

## [0.4.3] - 2026-06-03

### Fixed
- The YUV `convert_to_bgra` and damage `detect` entry points no longer panic or
  over-read on malformed frames (size mismatch, oversized dimensions, or odd
  dimensions for 4:2:0). Found by fuzzing; added fuzz targets and regression
  tests.

## [0.4.2] - 2026-03-28

### Fixed
- **DMA-BUF sync ioctl constant**: Corrected `DMA_BUF_IOCTL_SYNC` from `0x40086201`
  to `0x40086200`. The previous value was `DMA_BUF_SET_NAME`, not `SYNC`.

## [0.4.1] - 2026-03-28

### Fixed
- **DMA-BUF mmap returns all zeros**: Added `DMA_BUF_IOCTL_SYNC` before and after
  reading mmap'd GPU buffers. Without the sync ioctl, CPU cache coherency is not
  guaranteed and reads return uninitialized data on GPU-rendered frames.

## [0.4.0] - 2026-03-26

### Added
- **DMA-BUF zero-copy types**: `FrameBuffer` enum with `Memory` and `DmaBuf` variants
- `DmaBufDescriptor` and `DmaBufPlane` types with `OwnedFd` for GPU buffer passthrough
- `dmabuf_passthrough` config flag for opting into zero-copy frame delivery
- `VideoFrame::data()` accessor method for backward-compatible CPU pixel access
- `VideoFrame::is_dmabuf()` convenience check

### Changed
- **Breaking**: `VideoFrame.data: Arc<Vec<u8>>` replaced with `VideoFrame.buffer: FrameBuffer`
- Consumers accessing pixel data should use `frame.data()` (returns `Option<&Arc<Vec<u8>>>`)
  or match on `frame.buffer` directly for DMA-BUF handling

### Fixed
- Pre-existing clippy warnings: added safety comments to unsafe blocks in process callback
- Replaced deprecated `map_or` with `is_none_or` in damage detector

## [0.3.3] - 2026-03-15

### Changed
- Bump to Rust edition 2024, minimum supported Rust version 1.85

### Fixed
- **DmaBuf format negotiation restored**: The dual-pod MANDATORY|DONT_FIXATE
  pattern (introduced in 0.1.6) was lost during the 0.3.x rewrite when
  `build_stream_parameters()` was simplified from `Vec<Vec<u8>>` to `Vec<u8>`.
  Restored proper negotiation: first pod with VideoModifier and MANDATORY|DONT_FIXATE
  for DmaBuf, second pod as SHM fallback without modifier.
- Enabled `v0_3_33` feature on pipewire/libspa deps for `PropertyFlags::DONT_FIXATE`

## [0.3.2] - 2026-03-12

### Fixed

- **SIGSEGV on MemFd buffer copy**: PipeWire's MAP_BUFFERS auto-mapping can produce
  stale pointers for MemFd buffers received via portal FD connections (observed with
  XDPH on PipeWire 1.6.1). MemFd handler now always uses manual `mmap_fd_buffer()`
  instead of relying on `data.data()`. Affects any portal backend that provides MemFd
  buffers (not compositor-specific).
- Fixed clippy `similar_names` warning in process callback variable naming

## [0.3.1] - 2026-03-08

### Fixed
- Add DRIVER stream flag for proper PipeWire scheduling
- Parse negotiated format from `param_changed` callback for accurate buffer handling

## [0.3.0] - 2026-03-04

### Changed
- **BREAKING**: Upgrade to PipeWire 0.9 / libspa 0.9 bindings
- **BREAKING**: Upgrade to zbus 5 for D-Bus integration
- StreamTime FFI improvements
- Audio capture support (behind `audio` feature)
- Direct frame channel adapter for non-PipeWire capture paths

## [0.2.0] - 2026-02-26

### Changed

- **BREAKING**: Public API now takes `OwnedFd` instead of `RawFd`
  - `PipeWireThreadManager::new(fd: OwnedFd)` (was `RawFd`)
  - `PipeWireConnection::new(fd: OwnedFd)` (was `RawFd`)
  - `PipeWireManager::connect(&mut self, fd: OwnedFd)` (was `RawFd`)
  - `PipeWireConnection::fd()` now returns `Option<RawFd>` (None after connect consumes it)
- Removed all internal `unsafe { OwnedFd::from_raw_fd() }` — callers own the FD from the start
- Internal buffer FDs remain `RawFd` (borrowed from PipeWire, not owned by us)

### Migration

Callers that previously passed a raw integer now pass an `OwnedFd`:

```rust
// Before (0.1.x)
manager.connect(portal_fd).await?;

// After (0.2.0)
use std::os::fd::OwnedFd;
manager.connect(owned_fd).await?;
```

## [0.1.6] - 2026-02-26

### Changed

- **PipeWire 1.x MANDATORY flag for DmaBuf negotiation**
  - Format negotiation now produces two `EnumFormat` params when `use_dmabuf=true`:
    first with `MANDATORY | DONT_FIXATE` modifier property for DmaBuf, second without
    modifier for SHM fallback
  - PipeWire tries DmaBuf first and falls back to SHM if hardware can't satisfy it
  - Existing behavior preserved when `use_dmabuf=false` (SHM-only param)
- Enabled `pipewire/v0_3_33` and `libspa/v0_3_33` features for `PropertyFlags::DONT_FIXATE`

## [0.1.5] - 2026-02-26

### Changed

- Downgraded per-frame logging from `info!` to `trace!` in the process() callback
  - `mmap_fd_buffer()` entry/exit logging → `trace!`
  - `process() callback fired` → `trace!`
  - `Got buffer from stream` → `trace!`
  - Per-buffer type/size/offset/fd logging → `trace!`
  - MemPtr/MemFd copy logging → `trace!`
  - MemFd manual mmap logging → `trace!`
  - DMA-BUF first-time mmap and cache logging → `debug!`
  - Main loop heartbeat (every 1000 iterations) → `debug!`
  - One-time messages (stream created, format negotiated, state changes) remain at `info!`

### Added

- **Stream state push notifications** via `StreamStateEvent` channel
  - `PipeWireThreadManager::try_recv_state_event()` — non-blocking state poll
  - `PipeWireThreadManager::drain_state_events()` — drain all pending events
  - `StreamStateSnapshot` — Send-safe enum mirroring PipeWire stream states
  - Enables health monitoring without polling via `GetStreamState` commands
  - Events pushed from PipeWire thread's `state_changed` callback

## [0.1.4] - 2026-01-15

### Fixed

- Handle PipeWire size=0 "skip" frames gracefully
  - MemFd buffers with size=0 now logged and ignored instead of causing mmap failures
  - DmaBuf buffers with size=0 now logged and ignored instead of causing mmap failures
  - Eliminates "Invalid map size" errors during periods of no screen activity

### Changed

- Removed emojis from log messages for professional consistency

## [0.1.3] - 2025-12-23

### Changed
- Removed `stream.set_active()` call - let AUTOCONNECT flag handle activation
- Use `PW_ID_ANY` (None) instead of explicit node_id for portal streams

### Added
- Enhanced debug logging throughout stream lifecycle
- Periodic heartbeat logging (every 1000 iterations)
- Comprehensive stream state change logging

## [0.1.2] - 2025-12-17

### Fixed

- Added `#![cfg_attr(docsrs, feature(doc_cfg))]` for proper docs.rs conditional documentation
- Converted to workspace package inheritance (edition, rust-version, license, homepage, repository, authors)
- Fixed code formatting across the crate

### Added

- Added LICENSE-MIT and LICENSE-APACHE files to crate directory
- Added CHANGELOG.md

### Note

- docs.rs builds will fail for this crate because it requires `libpipewire-0.3` system library which is not available in the docs.rs build environment. This is expected and unavoidable.

## [0.1.1] - 2025-12-15

### Added

- Initial release on crates.io
- **`PipeWireManager`** - High-level Send + Sync wrapper for PipeWire
  - Stream creation and lifecycle management
  - Frame receiver channels for async frame access
  - Multi-stream support with coordinator
  - Automatic reconnection and error recovery
- **`PipeWireConfig`** - Configuration builder
  - Buffer count and format preferences
  - DMA-BUF enable/disable
  - Cursor and damage tracking options
  - Quality presets for different use cases
- **`VideoFrame`** - Captured frame with metadata
  - DMA-BUF and memory-mapped buffer support
  - Pixel format and stride information
  - Timestamp and damage regions
- **`MultiStreamCoordinator`** - Multi-monitor handling
  - Concurrent stream management
  - Frame synchronization
  - Monitor hotplug detection
- **`FrameDispatcher`** - Priority-based frame routing
  - Backpressure handling
  - Load balancing across streams
- **YUV conversion utilities** (with `yuv` feature)
  - NV12, I420, YUY2 to BGRA conversion
- **Hardware cursor extraction** (with `cursor` feature)
- **Damage region tracking** (with `damage` feature)
- **Adaptive bitrate control** (with `adaptive` feature)
- Typed error handling with `PipeWireError`
- Error classification for recovery decisions

### Architecture

- Dedicated PipeWire thread for non-Send types
- Command-based communication with async runtime
- Channel-based frame delivery

### Platform Support

- Linux only (Wayland required, PipeWire required)
- Tested on GNOME, KDE Plasma, Sway

[Unreleased]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-pipewire-v0.2.0...HEAD
[0.2.0]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-pipewire-v0.1.6...lamco-pipewire-v0.2.0
[0.1.6]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-pipewire-v0.1.5...lamco-pipewire-v0.1.6
[0.1.5]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-pipewire-v0.1.4...lamco-pipewire-v0.1.5
[0.1.4]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-pipewire-v0.1.3...lamco-pipewire-v0.1.4
[0.1.3]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-pipewire-v0.1.2...lamco-pipewire-v0.1.3
[0.1.2]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-pipewire-v0.1.1...lamco-pipewire-v0.1.2
[0.1.1]: https://github.com/lamco-admin/lamco-wayland/releases/tag/lamco-pipewire-v0.1.1
