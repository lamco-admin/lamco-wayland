#![cfg_attr(docsrs, feature(doc_cfg))]

//! # lamco-pipewire
//!
//! High-performance PipeWire integration for Wayland screen capture with
//! DMA-BUF support, adaptive bitrate control, and comprehensive error handling.
//!
//! This crate is part of the [lamco-wayland](https://github.com/lamco-admin/lamco-wayland)
//! workspace and is designed to work with [`lamco-portal`](https://crates.io/crates/lamco-portal)
//! for XDG Desktop Portal integration.
//!
//! # Features
//!
//! - **Zero-Copy DMA-BUF**: Hardware-accelerated frame transfer when available
//! - **Multi-Monitor**: Concurrent handling of multiple monitor streams
//! - **Format Negotiation**: Automatic format selection with fallbacks
//! - **YUV Conversion**: Built-in NV12, I420, YUY2 to BGRA conversion
//! - **Cursor Extraction**: Separate cursor tracking for remote desktop
//! - **Damage Tracking**: Region-based change detection for efficient encoding
//! - **Adaptive Bitrate**: Network-aware bitrate control for streaming
//! - **Error Recovery**: Automatic reconnection and stream recovery
//!
//! # Requirements
//!
//! This crate requires:
//! - **Linux** with a Wayland compositor
//! - **PipeWire** installed and running (typically via your compositor)
//! - **PipeWire development libraries**: `libpipewire-0.3-dev` (Debian/Ubuntu) or `pipewire-devel` (Fedora)
//! - **Rust 1.95+** (edition 2024)
//!
//! # Quick Start
//!
//! ```rust,no_run
//! use std::os::fd::{FromRawFd, OwnedFd, RawFd};
//!
//! use lamco_pipewire::{PipeWireManager, SourceType, StreamInfo};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! // Create manager with default configuration
//! let mut manager = PipeWireManager::with_default()?;
//!
//! // The portal hands out a raw file descriptor (`PortalSessionHandle::pipewire_fd()` in
//! // lamco-portal) and gives up ownership of it, so the caller wraps it in an `OwnedFd`
//! # let raw_fd: RawFd = todo!("the descriptor from the portal session");
//! let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
//! manager.connect(fd).await?;
//!
//! // Create stream for a monitor
//! let stream_info = StreamInfo {
//!     node_id: 42,
//!     position: (0, 0),
//!     size: (1920, 1080),
//!     source_type: SourceType::Monitor,
//!     pipewire_serial: None,
//! };
//!
//! let handle = manager.create_stream(&stream_info).await?;
//!
//! // Receive frames
//! if let Some(mut rx) = manager.frame_receiver(handle.id).await {
//!     while let Some(frame) = rx.recv().await {
//!         println!("Frame: {}x{}", frame.width, frame.height);
//!     }
//! }
//!
//! manager.shutdown().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Configuration
//!
//! Customize capture behavior using [`PipeWireConfig`]:
//!
//! ```rust
//! use lamco_pipewire::{PipeWireConfig, PixelFormat};
//!
//! let config = PipeWireConfig::builder()
//!     .buffer_count(4)                          // More buffers for high refresh
//!     .preferred_format(PixelFormat::BGRA)      // Preferred pixel format
//!     .use_dmabuf(true)                         // Enable zero-copy
//!     .max_streams(4)                           // Limit concurrent streams
//!     .enable_cursor(true)                      // Extract cursor separately
//!     .enable_damage_tracking(true)             // Track changed regions
//!     .build();
//! ```
//!
//! # Error Handling
//!
//! The crate uses typed errors via [`PipeWireError`]:
//!
//! ```rust,no_run
//! use std::os::fd::OwnedFd;
//!
//! use lamco_pipewire::{ErrorType, PipeWireError, PipeWireManager, classify_error};
//!
//! # async fn example(fd: OwnedFd) -> Result<(), Box<dyn std::error::Error>> {
//! let mut manager = PipeWireManager::with_default()?;
//!
//! match manager.connect(fd).await {
//!     Ok(()) => println!("Connected!"),
//!     Err(PipeWireError::ConnectionFailed(msg)) => {
//!         eprintln!("Connection failed: {}", msg);
//!     }
//!     Err(PipeWireError::Timeout) => {
//!         eprintln!("Connection timed out - is PipeWire running?");
//!     }
//!     Err(e) => {
//!         // Use error classification for recovery decisions
//!         match classify_error(&e) {
//!             ErrorType::Connection => eprintln!("Retry connection"),
//!             ErrorType::Permission => eprintln!("Check portal permissions"),
//!             _ => eprintln!("Error: {}", e),
//!         }
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Architecture
//!
//! PipeWire's Rust bindings use `Rc<>` and `NonNull<>` internally, making them
//! **not Send**. This crate solves this with a dedicated thread architecture:
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────┐
//! │              Tokio Async Runtime                        │
//! │                                                         │
//! │  Your Application → PipeWireManager                     │
//! │                    (Send + Sync wrapper)                │
//! │                           │                             │
//! │                           │ Commands via mpsc           │
//! │                           ▼                             │
//! └───────────────────────────┼─────────────────────────────┘
//!                             │
//! ┌───────────────────────────▼─────────────────────────────┐
//! │         Dedicated PipeWire Thread                       │
//! │         (std::thread - owns all non-Send types)         │
//! │                                                         │
//! │  MainLoop (Rc) ─> Context (Rc) ─> Core (Rc)            │
//! │                                      │                  │
//! │                                      ▼                  │
//! │                              Streams (NonNull)          │
//! │                                      │                  │
//! │                                      ▼                  │
//! │                              Frame Callbacks            │
//! │                                      │                  │
//! │                                      │ Frames via mpsc  │
//! └──────────────────────────────────────┼──────────────────┘
//!                                        │
//!                                        ▼
//!                              Your application receives frames
//! ```
//!
//! # Platform Notes
//!
//! - **GNOME**: Works out of the box with `xdg-desktop-portal-gnome`
//! - **KDE Plasma**: Use `xdg-desktop-portal-kde`
//! - **wlroots** (Sway, Hyprland): Use `xdg-desktop-portal-wlr`
//! - **X11**: Not supported - Wayland only (use X11 screen capture APIs directly)
//!
//! # Security
//!
//! This crate handles sensitive resources:
//!
//! - **File Descriptors**: The portal FD provides access to screen content.
//!   Never expose it to untrusted code.
//! - **DMA-BUF**: Hardware buffers may contain screen content from other
//!   applications. Handle with appropriate security context.
//! - **Memory Mapping**: Buffer contents should be treated as sensitive data.
//!
//! All screen capture requires user consent via the XDG Desktop Portal
//! permission dialog.
//!
//! # Cargo Features
//!
//! ```toml
//! [dependencies]
//! lamco-pipewire = { version = "0.1", features = ["full"] }
//! ```
//!
//! | Feature | Default | Description |
//! |---------|---------|-------------|
//! | `dmabuf` | Yes | DMA-BUF zero-copy support |
//! | `yuv` | No | YUV format conversion utilities |
//! | `cursor` | No | Hardware cursor extraction |
//! | `damage` | No | Region damage tracking |
//! | `adaptive` | No | Adaptive bitrate control |
//! | `full` | No | All features enabled |
//!
//! # Performance
//!
//! These are design targets, not measurements: the crate ships no benchmarks and its tests don't
//! run against a compositor. Measure on your own hardware before relying on them.
//!
//! - **Frame latency**: under 2ms from PipeWire's buffer to your channel (with DMA-BUF)
//! - **Memory usage**: under 100MB per stream
//! - **CPU usage**: under 5% per stream (1080p at 60Hz)
//! - **Refresh rates**: The frame gate and buffer counts are sized for up to 144Hz

// =============================================================================
// CORE MODULES
// =============================================================================

pub mod buffer;
pub mod config;
pub mod connection;
pub mod coordinator;
pub mod error;
mod explicit_sync;
pub mod ffi;
pub mod format;
pub mod frame;
mod frame_pool;
pub mod gate;
mod hold;
pub mod manager;
pub mod meta;
pub mod orientation;
mod pw_lifecycle;
pub mod pw_thread;
pub mod stream;
mod syncobj;
pub mod tags;
pub mod thread_comm;

// =============================================================================
// FEATURE MODULES
// =============================================================================

/// YUV format conversion utilities
///
/// Requires the `yuv` feature.
#[cfg(feature = "yuv")]
pub mod yuv;

/// Hardware cursor extraction
///
/// Requires the `cursor` feature.
#[cfg(feature = "cursor")]
pub mod cursor;

/// Region damage tracking
///
/// Requires the `damage` feature.
#[cfg(feature = "damage")]
pub mod damage;

/// Audio capture via PipeWire
///
/// Requires the `audio` feature.
#[cfg(feature = "audio")]
#[cfg_attr(docsrs, doc(cfg(feature = "audio")))]
pub mod audio;

/// Adaptive bitrate control
///
/// Requires the `adaptive` feature.
#[cfg(feature = "adaptive")]
pub mod bitrate;

// =============================================================================
// RE-EXPORTS - PRIMARY API
// =============================================================================

// Manager (primary entry point)
#[cfg(feature = "audio")]
pub use audio::{
    AudioCapture, AudioCaptureHandle, AudioFormat, AudioHost, AudioHostConfig, AudioSamples, CaptureConfig,
    DEFAULT_SOURCE_PRIORITY, PlaybackConfig, VirtualMicrophone, VirtualMicrophoneHandle, spawn_audio_capture,
    spawn_audio_host, spawn_ranked_virtual_microphone, spawn_virtual_microphone,
};
#[cfg(feature = "adaptive")]
pub use bitrate::{BitrateController, BitrateStats};
// Buffer management
pub use buffer::{BufferManager, BufferType, ManagedBuffer, SharedBufferManager};
// Configuration
pub use config::{
    AdaptiveBitrateConfig, AdaptiveBitrateConfigBuilder, PipeWireConfig, PipeWireConfigBuilder, QualityPreset,
};
// =============================================================================
// RE-EXPORTS - ADVANCED API
// =============================================================================

// Low-level connection (for advanced use cases)
pub use connection::{ConnectionState, PipeWireConnection, PipeWireEvent};
// Coordinator
pub use coordinator::{CoordinatorStats, DispatcherConfig, FrameDispatcher, MultiStreamCoordinator};
// Stream types
pub use coordinator::{MonitorEvent, MonitorInfo, MultiStreamConfig, SourceType, StreamInfo};
#[cfg(feature = "cursor")]
pub use cursor::{CursorExtractor, CursorInfo, CursorStats};
#[cfg(feature = "damage")]
pub use damage::{
    DamageConfig, DamageDetector, DamageDetectorStats, DamageRegion, DamageStats, DamageTracker, DetectedRegion,
};
// Errors
pub use error::{ErrorContext, ErrorType, PipeWireError, RecoveryAction, Result, RetryConfig, classify_error};
// FFI utilities
pub use ffi::{
    DamageRegion as FfiDamageRegion, DataType, calculate_buffer_size, calculate_stride, drm_fourcc,
    get_bytes_per_pixel, spa_video_format_to_drm_fourcc,
};
// Frame types
pub use format::{PixelFormat, convert_format};
pub use frame::{DmaBufDescriptor, DmaBufPlane, FrameBuffer, FrameCallback, FrameFlags, FrameStats, VideoFrame};
pub use gate::{FrameGate, GateSampler};
// Orientation, in the types the other capture sources and their consumers share
pub use lamco_frame_orientation::{Basis, FrameTransform, OrientationClaim};
// =============================================================================
// CRATE-LEVEL ITEMS
// =============================================================================
use libspa::param::video::VideoFormat;
pub use manager::{ManagerState, ManagerStats, PipeWireManager, StreamHandle};
// Buffer metadata
pub use meta::{BufferMeta, CropRegion, CursorMeta, DamageRect, HeaderMeta};
pub use orientation::CopyOrientation;
// Thread management
pub use pw_thread::{DmabufSwitch, PipeWireThreadCommand, PipeWireThreadManager};
pub use stream::{NegotiatedFormat, PwStreamState, StreamConfig, StreamMetrics, StreamStateEvent, StreamTime};
// =============================================================================
// FEATURE RE-EXPORTS
// =============================================================================
#[cfg(feature = "yuv")]
pub use yuv::{YuvConverter, i420_to_bgra, nv12_to_bgra, yuy2_to_bgra};

/// Crate version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Initialize PipeWire library
///
/// This should be called once at application startup.
/// It's safe to call multiple times, including concurrently with the
/// crate's own internal PipeWire users (video capture, audio capture,
/// [`connection::PipeWireConnection`]) — every call site shares one
/// process-wide reference count, so `deinit()` only tears PipeWire down once
/// every caller, internal or external, has released it.
///
/// # Examples
///
/// ```rust,ignore
/// fn main() {
///     lamco_pipewire::init();
///     // ... use PipeWire ...
///     lamco_pipewire::deinit();
/// }
/// ```
pub fn init() {
    pw_lifecycle::acquire();
}

/// Deinitialize PipeWire library
///
/// This should be called at application shutdown after all PipeWire
/// resources *this caller* created have been dropped. This is bookkeeping
/// only — it does not call the real `pipewire::deinit()`, which reliably
/// segfaults a PipeWire-internal worker thread even with a single
/// registered caller across the process's entire lifetime.
pub fn deinit() {
    pw_lifecycle::release();
}

/// The pixel formats a stream offers to the compositor, in order of preference
///
/// These are the formats `PipeWireThreadManager` puts in the format list of its stream, so one of them
/// is what a frame arrives in:
/// 1. `BGRx`: the preferred one, with no alpha channel to carry
/// 2. `BGRA`
/// 3. `RGBx`
/// 4. `RGBA`
///
/// [`PixelFormat`] names more formats (`RGB`, `BGR`, `GRAY8`, `NV12`, `YUY2`, `I420`) and
/// [`convert_format`] converts some of them, for a producer that hands such frames to a direct channel.
/// A stream doesn't offer them, so no capture delivers one.
#[must_use]
pub fn supported_formats() -> Vec<VideoFormat> {
    vec![
        VideoFormat::BGRx, // Preferred: no alpha channel overhead
        VideoFormat::BGRA, // Common format with alpha
        VideoFormat::RGBx, // Alternative without alpha
        VideoFormat::RGBA, // Alternative with alpha
    ]
}

/// Check if DMA-BUF is likely supported
///
/// This is a heuristic check based on DRM device availability.
/// The actual DMA-BUF support is determined during format negotiation.
///
/// # Returns
///
/// `true` if DRM devices are found, suggesting DMA-BUF may be available.
#[must_use]
pub fn is_dmabuf_supported() -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::path::Path;

        let drm_paths = ["/dev/dri/card0", "/dev/dri/card1", "/dev/dri/renderD128"];
        drm_paths.iter().any(|path| Path::new(path).exists())
    }

    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Get recommended buffer count for a given refresh rate
///
/// Higher refresh rates benefit from more buffers to prevent frame drops.
///
/// # Arguments
///
/// * `refresh_rate` - Monitor refresh rate in Hz
///
/// # Returns
///
/// Recommended number of buffers (2-5)
#[must_use]
pub fn recommended_buffer_count(refresh_rate: u32) -> u32 {
    match refresh_rate {
        0..=30 => 2,   // Low refresh: 2 buffers sufficient
        31..=60 => 3,  // Standard: 3 buffers
        61..=120 => 4, // High refresh: 4 buffers
        _ => 5,        // Very high refresh: 5 buffers
    }
}

/// Calculate optimal frame buffer size for a channel
///
/// Returns the recommended channel buffer size to hold approximately
/// 1 second of frames, capped at 144 frames.
///
/// # Arguments
///
/// * `refresh_rate` - Monitor refresh rate in Hz
///
/// # Returns
///
/// Recommended channel buffer size (30-144)
#[must_use]
pub fn recommended_frame_buffer_size(refresh_rate: u32) -> usize {
    (refresh_rate as usize).clamp(30, 144)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_supported_formats() {
        let formats = supported_formats();
        assert_eq!(formats[0], VideoFormat::BGRx);
    }

    /// The list says what the stream offers and nothing else: Every format in it is one the stream's
    /// format pods carry, and every format those pods carry is in it.
    #[test]
    fn test_supported_formats_are_the_ones_the_stream_offers() {
        // The VideoFormat property of a pod runs from its name to the next property.
        let pods: Vec<std::collections::BTreeSet<String>> = include_str!("pw_thread.rs")
            .split("FormatProperties::VideoFormat,")
            .skip(1)
            .map(|rest| {
                rest.split("property!(")
                    .next()
                    .unwrap_or_default()
                    .split("VideoFormat::")
                    .skip(1)
                    .map(|name| name.chars().take_while(|c| c.is_alphanumeric()).collect())
                    .collect()
            })
            .collect();
        assert_eq!(pods.len(), 2, "expected the two format pods in pw_thread.rs");

        let listed: std::collections::BTreeSet<String> = supported_formats()
            .iter()
            .map(|f| format!("{f:?}").trim_start_matches("VideoFormat::").to_string())
            .collect();
        for pod in pods {
            assert_eq!(pod, listed, "a stream's format pod and supported_formats() differ");
        }
    }

    /// Every format listed converts to a BGRx picture, so a caller can use any of them.
    #[test]
    fn test_supported_formats_convert_to_bgrx() {
        for format in supported_formats() {
            let pixel_format = PixelFormat::from_spa(format).expect("a listed format has a PixelFormat");
            let src = vec![0u8; 4 * 2 * 2];
            let mut dst = vec![0u8; 4 * 2 * 2];
            let converted = convert_format(&src, &mut dst, pixel_format, PixelFormat::BGRx, 2, 2, 8, 8);
            assert!(converted.is_ok(), "{format:?} doesn't convert: {converted:?}");
        }
    }

    #[test]
    fn test_recommended_buffer_count() {
        assert_eq!(recommended_buffer_count(30), 2);
        assert_eq!(recommended_buffer_count(60), 3);
        assert_eq!(recommended_buffer_count(144), 5);
    }

    #[test]
    fn test_recommended_frame_buffer_size() {
        assert_eq!(recommended_frame_buffer_size(30), 30);
        assert_eq!(recommended_frame_buffer_size(60), 60);
        assert_eq!(recommended_frame_buffer_size(144), 144);
        assert_eq!(recommended_frame_buffer_size(200), 144); // Capped at 144
        assert_eq!(recommended_frame_buffer_size(10), 30); // Minimum 30
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn test_dmabuf_check() {
        // Just verify it doesn't crash
        let _ = is_dmabuf_supported();
    }

    #[test]
    fn test_version() {
        assert!(!VERSION.is_empty());
    }
}
