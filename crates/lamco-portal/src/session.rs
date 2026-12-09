//! Portal session management
//!
//! Manages the lifecycle of portal sessions and associated resources.

use std::os::fd::RawFd;

use tracing::info;

/// Information about a PipeWire stream from the portal
#[derive(Debug, Clone)]
pub struct StreamInfo {
    /// PipeWire node ID
    pub node_id: u32,

    /// Stream position (for multi-monitor)
    pub position: (i32, i32),

    /// Stream size
    pub size: (u32, u32),

    /// What the stream captures, as the portal reported it
    pub source_type: SourceType,

    /// Correlates this stream to the EIS absolute-pointer/touch device for
    /// the same monitor, when the portal backend supports it (ScreenCast
    /// portal interface >= 5). Needed to target input at the correct
    /// monitor in a multi-monitor RemoteDesktop session; `None` on backends
    /// that don't provide it.
    pub mapping_id: Option<String>,

    /// The PipeWire serial, which unlike the node id is never reused (ScreenCast
    /// portal interface >= 6). `None` from backends that don't provide it.
    pub pipewire_serial: Option<u64>,
}

/// Source type for streams
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceType {
    /// An existing monitor
    Monitor,
    /// An application window
    Window,
    /// A virtual monitor
    Virtual,
    /// The portal reported no type (the `source_type` stream property came with
    /// ScreenCast interface version 3), or one this crate doesn't know
    Unknown,
}

impl SourceType {
    /// Reads the type a portal reported for a stream, for code that starts its
    /// own `ashpd` session and takes the streams from it
    ///
    /// Pass what `ashpd::desktop::screencast::Stream::source_type` returns.
    #[must_use]
    pub fn from_portal(reported: Option<ashpd::desktop::screencast::SourceType>) -> Self {
        use ashpd::desktop::screencast::SourceType as Reported;

        match reported {
            Some(Reported::MONITOR) => Self::Monitor,
            Some(Reported::WINDOW) => Self::Window,
            Some(Reported::VIRTUAL) => Self::Virtual,
            _ => Self::Unknown,
        }
    }
}

/// Handle to an active portal session
///
/// This represents a running Portal session with screen capture and input
/// injection capabilities. It provides access to:
/// - PipeWire file descriptor for video stream capture
/// - Stream information (one per monitor/window)
/// - The underlying ashpd session for input injection
///
/// # Lifecycle
///
/// Created by [`crate::PortalManager::create_session`]. The session remains active
/// until this handle is dropped. Dropping the handle will automatically close
/// the Portal session and stop all streams.
///
/// # Examples
///
/// ```no_run
/// # use lamco_portal::PortalManager;
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let manager = PortalManager::with_default().await?;
/// let (session, _token) = manager.create_session("my-session".to_string(), None).await?;
///
/// // Access PipeWire FD for video capture
/// let fd = session.pipewire_fd();
/// println!("PipeWire FD: {}", fd);
///
/// // Get stream information
/// for stream in session.streams() {
///     println!("Stream {}: {}x{} at ({}, {})",
///         stream.node_id,
///         stream.size.0, stream.size.1,
///         stream.position.0, stream.position.1
///     );
/// }
///
/// // Use for input injection
/// manager.remote_desktop()
///     .notify_pointer_button(session.ashpd_session(), 1, true)
///     .await?;
/// # Ok(())
/// # }
/// ```
pub struct PortalSessionHandle {
    /// Session identifier from portal
    pub session_id: String,

    /// PipeWire file descriptor (raw - ownership transferred to PipeWire thread)
    pipewire_fd: RawFd,

    /// Available streams (one per monitor typically)
    pub streams: Vec<StreamInfo>,

    /// RemoteDesktop session for input injection
    pub remote_desktop_session: Option<String>,

    /// Active ashpd session (needed for input injection)
    pub session: ashpd::desktop::Session<ashpd::desktop::remote_desktop::RemoteDesktop>,

    /// Whether the portal granted clipboard access for this session.
    clipboard_enabled: bool,

    /// The input devices the portal granted, when the Start response was seen.
    granted_devices: Option<ashpd::desktop::remote_desktop::DeviceType>,
}

impl PortalSessionHandle {
    /// Create new session handle
    pub fn new(
        session_id: String,
        pipewire_fd: RawFd,
        streams: Vec<StreamInfo>,
        remote_desktop_session: Option<String>,
        session: ashpd::desktop::Session<ashpd::desktop::remote_desktop::RemoteDesktop>,
    ) -> Self {
        info!(
            "Created portal session handle: {}, {} streams, fd: {:?}",
            session_id,
            streams.len(),
            pipewire_fd
        );

        Self {
            session_id,
            pipewire_fd,
            streams,
            remote_desktop_session,
            session,
            clipboard_enabled: false,
            granted_devices: None,
        }
    }

    /// Record the input devices the portal granted (the Start response's `devices`).
    /// [`PortalManager::create_session`](crate::PortalManager::create_session) sets it.
    #[must_use]
    pub fn with_granted_devices(mut self, devices: ashpd::desktop::remote_desktop::DeviceType) -> Self {
        self.granted_devices = Some(devices);
        self
    }

    /// The input devices the portal granted, or `None` for a handle that wasn't given them.
    /// An empty set means the session can be watched but not controlled: the portal refuses
    /// every Notify call on it.
    pub fn granted_devices(&self) -> Option<ashpd::desktop::remote_desktop::DeviceType> {
        self.granted_devices
    }

    /// Record whether the portal granted clipboard access (the Start response's
    /// `clipboard_enabled`). [`PortalManager::create_session`](crate::PortalManager::create_session)
    /// sets it.
    #[must_use]
    pub fn with_clipboard_enabled(mut self, enabled: bool) -> Self {
        self.clipboard_enabled = enabled;
        self
    }

    /// Whether the portal granted clipboard access. The Clipboard portal refuses every
    /// call on a session without it, so a caller should not use the clipboard then.
    pub fn clipboard_enabled(&self) -> bool {
        self.clipboard_enabled
    }

    /// Get PipeWire file descriptor as raw fd
    ///
    /// Returns the raw file descriptor for use with PipeWire.
    ///
    /// Note: Ownership was transferred when this handle was created (via std::mem::forget).
    /// The FD will NOT be closed when this handle drops - PipeWire thread owns it.
    pub fn pipewire_fd(&self) -> RawFd {
        self.pipewire_fd
    }

    /// Get stream information
    pub fn streams(&self) -> &[StreamInfo] {
        &self.streams
    }

    /// Get session ID
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Get remote desktop session (for input injection)
    pub fn remote_desktop_session(&self) -> Option<&str> {
        self.remote_desktop_session.as_deref()
    }

    /// Get reference to the underlying ashpd session
    ///
    /// Required for input injection operations via [`crate::remote_desktop::RemoteDesktopManager`].
    /// Most operations that need this will accept `session.ashpd_session()`.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use lamco_portal::PortalManager;
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// # let manager = PortalManager::with_default().await?;
    /// # let (session, _token) = manager.create_session("s1".to_string(), None).await?;
    /// // Inject input using the ashpd session
    /// manager.remote_desktop()
    ///     .notify_pointer_button(session.ashpd_session(), 1, true)
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn ashpd_session(&self) -> &ashpd::desktop::Session<ashpd::desktop::remote_desktop::RemoteDesktop> {
        &self.session
    }

    /// Explicitly close the portal session
    ///
    /// This consumes the handle and closes all resources.
    ///
    /// NOTE: OwnedFd auto-closes on drop, but ashpd's Session does NOT call
    /// Close() on the D-Bus interface when dropped. For error paths during
    /// session creation, we must call session.close() explicitly - see lib.rs.
    /// For normally-started sessions, dropping the handle is typically fine
    /// since the session will be closed by the compositor when we disconnect.
    pub fn close(self) {
        info!("Closing portal session: {}", self.session_id);
        drop(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stream_info_creation() {
        let stream = StreamInfo {
            node_id: 42,
            position: (0, 0),
            size: (1920, 1080),
            source_type: SourceType::Monitor,
            mapping_id: None,
            pipewire_serial: None,
        };

        assert_eq!(stream.node_id, 42);
        assert_eq!(stream.position, (0, 0));
        assert_eq!(stream.size, (1920, 1080));
        assert!(matches!(stream.source_type, SourceType::Monitor));
    }

    #[test]
    fn test_source_type_variants() {
        assert!(matches!(SourceType::Monitor, SourceType::Monitor));
        assert!(matches!(SourceType::Window, SourceType::Window));
        assert!(matches!(SourceType::Virtual, SourceType::Virtual));
    }

    #[test]
    fn source_type_is_what_the_portal_reports() {
        use std::collections::HashMap;

        use zbus::Variant;
        use zbus::wire::serialized::Context;
        use zbus::wire::{LE, to_bytes};

        // One entry of the Start response's `streams`, in its wire form `(ua{sv})`
        let decode = |reported: Option<u32>| {
            let mut properties = HashMap::<&str, Variant<'_>>::new();
            if let Some(value) = reported {
                properties.insert("source_type", Variant::from(value));
            }
            let bytes = to_bytes(Context::new(LE, 0), &(42_u32, properties)).unwrap();
            let (stream, _) = bytes.deserialize::<ashpd::desktop::screencast::Stream>().unwrap();
            SourceType::from_portal(stream.source_type())
        };

        assert_eq!(decode(Some(1)), SourceType::Monitor);
        assert_eq!(decode(Some(2)), SourceType::Window);
        assert_eq!(decode(Some(4)), SourceType::Virtual);
        assert_eq!(decode(None), SourceType::Unknown);
        assert_eq!(decode(Some(8)), SourceType::Unknown);
    }

    // Note: PortalSessionHandle::new() requires an actual ashpd::Session which
    // can only be created with a D-Bus connection. Integration tests for session
    // creation are marked with #[ignore] and require a running Wayland session.
}
