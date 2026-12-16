//! # lamco-wayland
//!
//! Wayland screen capture, XDG Portal integration, and video processing for Rust.
//!
//! This crate provides a unified interface to the lamco Wayland libraries:
//!
//! - **[`portal`]** - XDG Desktop Portal integration (screencast, remote desktop, clipboard)
//! - **[`pipewire`]** - PipeWire screen capture with DMA-BUF support
//! - **[`video`]** - Video frame processing and RDP bitmap conversion
//! - **[`frame_orientation`]** - Which way up a captured frame is: The eight `wl_output`
//!   transforms and what a capture source claims about its rows
//!
//! # Features
//!
//! All features are enabled by default. You can selectively enable only what you need:
//!
//! ```toml
//! # Use everything (default)
//! lamco-wayland = "0.14"
//!
//! # Portal only
//! lamco-wayland = { version = "0.14", default-features = false, features = ["portal"] }
//!
//! # Portal + PipeWire
//! lamco-wayland = { version = "0.14", default-features = false, features = ["portal", "pipewire"] }
//!
//! # All features including sub-crate features
//! lamco-wayland = { version = "0.14", features = ["full"] }
//! ```
//!
//! | Feature | Default | Description |
//! |---------|---------|-------------|
//! | `portal` | Yes | XDG Desktop Portal integration |
//! | `pipewire` | Yes | PipeWire screen capture |
//! | `video` | Yes | Video frame processing |
//! | `frame-orientation` | Yes | Frame orientation types and transform arithmetic |
//! | `full` | No | All features from all sub-crates |
//!
//! # Quick Start
//!
//! ## Screen Capture with Portal
//!
//! ```no_run
//! # #[cfg(feature = "portal")]
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use lamco_wayland::portal::PortalManager;
//!
//! // Create portal manager and start a session (this shows the permission dialog)
//! let manager = PortalManager::with_default().await?;
//! let (session, _restore_token) = manager.create_session("my-app".to_string(), None).await?;
//!
//! // Get PipeWire connection info
//! let fd = session.pipewire_fd();
//! let streams = session.streams();
//!
//! println!("Capturing {} streams on PipeWire FD {}", streams.len(), fd);
//!
//! // Done: close the session on the portal. Dropping the handle doesn't.
//! session.close_session().await?;
//! # Ok(())
//! # }
//! ```
//!
//! ## Full Pipeline: Portal → PipeWire → Video
//!
//! The portal and PipeWire crates each have a `StreamInfo` type, so the stream the portal reports
//! is copied field by field. The portal's file descriptor is handed over to the caller, so it is
//! wrapped in an `OwnedFd` for PipeWire.
//!
//! ```no_run
//! # #[cfg(all(feature = "portal", feature = "pipewire", feature = "video"))]
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use std::os::fd::{FromRawFd, OwnedFd};
//! use std::sync::Arc;
//!
//! use lamco_wayland::pipewire::{PipeWireConfig, PipeWireManager, SourceType, StreamInfo};
//! use lamco_wayland::portal::PortalManager;
//! use lamco_wayland::video::{FrameProcessor, ProcessorConfig};
//! use tokio::sync::mpsc;
//!
//! // 1. Request screen capture via the portal
//! let portal = PortalManager::with_default().await?;
//! let (session, _restore_token) = portal.create_session("capture".to_string(), None).await?;
//! let stream = session.streams().first().ok_or("the portal gave no stream")?;
//!
//! // 2. Connect to PipeWire with the portal's file descriptor
//! let fd = unsafe { OwnedFd::from_raw_fd(session.pipewire_fd()) };
//! let mut pipewire = PipeWireManager::new(PipeWireConfig::builder().build())?;
//! pipewire.connect(fd).await?;
//!
//! let handle = pipewire
//!     .create_stream(&StreamInfo {
//!         node_id: stream.node_id,
//!         position: stream.position,
//!         size: stream.size,
//!         source_type: SourceType::Monitor,
//!         pipewire_serial: stream.pipewire_serial,
//!     })
//!     .await?;
//! let frames = pipewire.frame_receiver(handle.id).await.ok_or("the stream has no receiver")?;
//!
//! // 3. Convert frames to RDP bitmaps
//! let (width, height) = (stream.size.0 as u16, stream.size.1 as u16);
//! let processor = Arc::new(FrameProcessor::new(ProcessorConfig::default(), width, height));
//! let (bitmaps, mut updates) = mpsc::channel(8);
//! tokio::spawn(processor.start(frames, bitmaps));
//!
//! while let Some(update) = updates.recv().await {
//!     println!("{} changed regions", update.rectangles.len());
//! }
//!
//! pipewire.shutdown().await?;
//! session.close_session().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────────┐
//! │                        lamco-wayland                            │
//! ├─────────────────┬─────────────────────┬─────────────────────────┤
//! │   lamco-portal  │   lamco-pipewire    │      lamco-video        │
//! │                 │                     │                         │
//! │  PortalManager  │  PipeWireManager    │  BitmapConverter        │
//! │  SessionHandle  │  VideoFrame         │  FrameProcessor         │
//! │  PortalConfig   │  PipeWireConfig     │  FrameDispatcher        │
//! └────────┬────────┴──────────┬──────────┴────────────┬────────────┘
//!          │                   │                       │
//!          ▼                   ▼                       ▼
//!    XDG Desktop Portal   PipeWire API            RDP Bitmap Format
//! ```
//!
//! # Platform Support
//!
//! - **Linux only** - Requires Wayland compositor
//! - **PipeWire** - Required for lamco-pipewire
//! - **XDG Desktop Portal** - Required for lamco-portal
//!
//! Aimed at GNOME, KDE Plasma, and Sway. No test in this repository runs against a compositor:
//! the tests that need a desktop are marked `#[ignore]`.
//!
//! # Related Crates
//!
//! You can also use the individual crates directly:
//!
//! - [`lamco-portal`](https://crates.io/crates/lamco-portal) - Portal only
//! - [`lamco-pipewire`](https://crates.io/crates/lamco-pipewire) - PipeWire only
//! - [`lamco-video`](https://crates.io/crates/lamco-video) - Video processing only
//! - [`lamco-frame-orientation`](https://crates.io/crates/lamco-frame-orientation) - Frame orientation only

#![cfg_attr(docsrs, feature(doc_cfg))]

/// Crate version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// =============================================================================
// RE-EXPORTS
// =============================================================================

/// Which way up a captured frame is.
///
/// This module provides the orientation vocabulary the capture crates share:
/// - The eight `wl_output` transforms and their arithmetic
/// - What a capture source claims about the layout of its rows, and what that rests on
/// - Damage rectangles and pointer positions mapped between orientations
///
/// See [`lamco_frame_orientation`] documentation for details.
#[cfg(feature = "frame-orientation")]
#[cfg_attr(docsrs, doc(cfg(feature = "frame-orientation")))]
pub use lamco_frame_orientation as frame_orientation;
/// High-performance PipeWire screen capture with DMA-BUF support.
///
/// This module provides access to PipeWire for video capture:
/// - Zero-copy DMA-BUF buffer sharing
/// - The four 32-bit formats a stream offers (BGRx, BGRA, RGBx, RGBA), and conversion of NV12, I420 and YUY2 frames to BGRA
/// - Damage region tracking
/// - Hardware cursor extraction
///
/// See [`lamco_pipewire`] documentation for details.
#[cfg(feature = "pipewire")]
#[cfg_attr(docsrs, doc(cfg(feature = "pipewire")))]
pub use lamco_pipewire as pipewire;
/// XDG Desktop Portal integration for Wayland screen capture and input control.
///
/// This module provides access to the XDG Desktop Portal APIs for:
/// - Screen casting (capturing screen content)
/// - Remote desktop (keyboard/mouse input)
/// - Clipboard access
///
/// See [`lamco_portal`] documentation for details.
#[cfg(feature = "portal")]
#[cfg_attr(docsrs, doc(cfg(feature = "portal")))]
pub use lamco_portal as portal;
/// Video frame processing and RDP bitmap conversion.
///
/// This module provides video processing utilities:
/// - Frame rate limiting and queueing
/// - Pixel format conversion
/// - RDP bitmap generation
/// - Damage region optimization
///
/// See [`lamco_video`] documentation for details.
#[cfg(feature = "video")]
#[cfg_attr(docsrs, doc(cfg(feature = "video")))]
pub use lamco_video as video;

// =============================================================================
// PRELUDE - Common types for convenience
// =============================================================================

/// Prelude module with commonly used types.
///
/// ```rust
/// use lamco_wayland::prelude::*;
/// ```
pub mod prelude {
    #[cfg(feature = "frame-orientation")]
    pub use lamco_frame_orientation::{FrameTransform, OrientationClaim};
    #[cfg(feature = "pipewire")]
    pub use lamco_pipewire::{PipeWireConfig, PipeWireError, PipeWireManager, VideoFrame};
    #[cfg(feature = "portal")]
    pub use lamco_portal::{PortalConfig, PortalError, PortalManager, PortalSessionHandle};
    #[cfg(feature = "video")]
    pub use lamco_video::{BitmapConverter, BitmapUpdate, FrameDispatcher, FrameProcessor, ProcessorConfig};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_version() {
        assert!(!VERSION.is_empty());
    }

    #[test]
    #[cfg(feature = "portal")]
    fn test_portal_reexport() {
        // Just verify the re-export works
        let _ = portal::PortalConfig::default();
    }

    #[test]
    #[cfg(feature = "video")]
    fn test_video_reexport() {
        // Just verify the re-export works
        let _ = video::ProcessorConfig::default();
    }

    #[test]
    #[cfg(feature = "frame-orientation")]
    fn test_frame_orientation_reexport() {
        assert_eq!(frame_orientation::FrameTransform::default().wl_code(), 0);
    }
}
