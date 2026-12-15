//! Portal session management
//!
//! Manages the lifecycle of portal sessions and associated resources.

use std::future::Future;
use std::os::fd::RawFd;
use std::sync::{Arc, Mutex, PoisonError};

use ashpd::desktop::Session;
use ashpd::desktop::remote_desktop::RemoteDesktop;
use tracing::{debug, info, warn};
use zbus::wire::serialized::Context;
use zbus::wire::{LE, OwnedObjectPath, to_bytes};

use crate::error::{PortalError, Result};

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
/// Created by [`crate::PortalManager::create_session`]. The session stays open on the
/// portal until it is closed. Dropping the handle does not close it: `ashpd` sends no
/// `Close` when its session is dropped, so the portal keeps the session (and its
/// streams) until the process disconnects from the bus. Close it with
/// [`close_session`](Self::close_session), or have the manager close every session it
/// created with [`PortalManager::cleanup`](crate::PortalManager::cleanup).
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
///
/// // Done: tell the portal to close the session
/// session.close_session().await?;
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

    /// The session's object path on the portal, when it could be read.
    path: Option<OwnedObjectPath>,

    /// The manager's list of open sessions, when a manager created this one.
    registry: Option<Arc<SessionRegistry>>,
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
            clipboard_enabled: false,
            granted_devices: None,
            path: session_path(&session),
            session,
            registry: None,
        }
    }

    /// Put this session on a manager's list of open sessions, so the manager's `cleanup` closes it
    /// if the handle is dropped without being closed.
    #[must_use]
    pub(crate) fn registered_with(mut self, registry: Arc<SessionRegistry>) -> Self {
        if let Some(path) = &self.path {
            registry.add(path.clone());
            self.registry = Some(registry);
        }
        self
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

    /// Close the portal session
    ///
    /// Sends `Close` to the portal, which ends the session, its streams and any dialog still open
    /// for it. A session the portal has already closed (the compositor can close it, or the user
    /// can revoke it) is not an error.
    ///
    /// Dropping a handle does not do this. The PipeWire file descriptor is not touched: it was
    /// handed to PipeWire when the session was created, and PipeWire owns it.
    ///
    /// # Errors
    ///
    /// Returns an error when the portal refuses the call or the bus connection is lost. The handle
    /// is gone either way.
    pub async fn close_session(self) -> Result<()> {
        info!("Closing portal session: {}", self.session_id);
        if let (Some(registry), Some(path)) = (&self.registry, &self.path) {
            registry.remove(path);
        }
        match self.session.close().await {
            Ok(()) => Ok(()),
            Err(ashpd::Error::Zbus(e)) if session_is_gone(&e) => {
                debug!("Portal session {} was already closed", self.session_id);
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Close the portal session without waiting for the answer
    ///
    /// This can't wait for the portal, so it sends `Close` from a task on the current Tokio runtime
    /// and returns at once. It gives no result, and the task may not finish if the runtime or the
    /// process ends first. Without a runtime to run the task on, it sends nothing and logs a
    /// warning, and the portal keeps the session until the process disconnects from the bus.
    /// Prefer [`close_session`](Self::close_session), which waits and reports a failure.
    pub fn close(self) {
        info!("Closing portal session: {}", self.session_id);
        let session_id = self.session_id.clone();
        let sent = spawn_on_runtime(async move {
            if let Err(e) = self.close_session().await {
                warn!("Closing portal session {session_id} failed: {e}");
            }
        });
        if !sent {
            warn!(
                "No Tokio runtime to close the portal session on, so it stays open until the process disconnects. Use close_session().await"
            );
        }
    }
}

/// Run `task` on the current Tokio runtime, or say there is none
fn spawn_on_runtime(task: impl Future<Output = ()> + Send + 'static) -> bool {
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => {
            runtime.spawn(task);
            true
        }
        Err(_) => false,
    }
}

/// The object path of a session on the portal. `ashpd` keeps it private, but a session
/// serializes as that path.
fn session_path(session: &Session<RemoteDesktop>) -> Option<OwnedObjectPath> {
    let bytes = to_bytes(Context::new(LE, 0), session).ok()?;
    let (path, _) = bytes.deserialize::<OwnedObjectPath>().ok()?;
    Some(path)
}

/// Whether a failed `Close` means the session no longer exists on the portal, which is what a
/// close wants anyway
fn session_is_gone(error: &zbus::Error) -> bool {
    const GONE: [&str; 4] = [
        "org.freedesktop.DBus.Error.UnknownObject",
        "org.freedesktop.DBus.Error.UnknownMethod",
        "org.freedesktop.DBus.Error.UnknownInterface",
        "org.freedesktop.portal.Error.NotFound",
    ];
    match error {
        zbus::Error::MethodError(name, ..) => GONE.contains(&name.as_str()),
        zbus::Error::FDO(error) => matches!(
            **error,
            zbus::fdo::Error::UnknownObject(_)
                | zbus::fdo::Error::UnknownMethod(_)
                | zbus::fdo::Error::UnknownInterface(_)
        ),
        _ => false,
    }
}

/// Send `org.freedesktop.portal.Session.Close` for the session at `path`
async fn close_session_at(connection: &zbus::Connection, path: &OwnedObjectPath) -> zbus::Result<()> {
    let proxy = zbus::Proxy::new(
        connection,
        "org.freedesktop.portal.Desktop",
        path.as_ref(),
        "org.freedesktop.portal.Session",
    )
    .await?;
    proxy.call::<_, _, ()>("Close", &()).await
}

/// The sessions a [`PortalManager`](crate::PortalManager) created that nobody has closed yet
#[derive(Debug, Default)]
pub(crate) struct SessionRegistry {
    open: Mutex<Vec<OwnedObjectPath>>,
}

impl SessionRegistry {
    pub(crate) fn add(&self, path: OwnedObjectPath) {
        self.open.lock().unwrap_or_else(PoisonError::into_inner).push(path);
    }

    pub(crate) fn remove(&self, path: &OwnedObjectPath) {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|open| open != path);
    }

    pub(crate) fn len(&self) -> usize {
        self.open.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// Close every listed session and empty the list
    ///
    /// Every session is tried, and a session the portal has already closed counts as closed.
    /// The error is the first real failure.
    pub(crate) async fn close_all(&self, connection: &zbus::Connection) -> Result<()> {
        let open = std::mem::take(&mut *self.open.lock().unwrap_or_else(PoisonError::into_inner));
        let mut first_error = None;
        for path in open {
            match close_session_at(connection, &path).await {
                Ok(()) => info!("Closed portal session {path}"),
                Err(e) if session_is_gone(&e) => debug!("Portal session {path} was already closed"),
                Err(e) => {
                    warn!("Closing portal session {path} failed: {e}");
                    first_error.get_or_insert(e);
                }
            }
        }
        match first_error {
            None => Ok(()),
            Some(e) => Err(PortalError::PortalRequest(e.into())),
        }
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

    use std::sync::atomic::{AtomicUsize, Ordering};

    fn path(name: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(format!("/org/freedesktop/portal/desktop/session/test/{name}")).unwrap()
    }

    /// A portal's `org.freedesktop.portal.Session`, counting the `Close` calls it gets
    struct FakeSession {
        closes: Arc<AtomicUsize>,
        refuse: bool,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Session")]
    impl FakeSession {
        async fn close(&self) -> zbus::fdo::Result<()> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            if self.refuse {
                return Err(zbus::fdo::Error::AccessDenied("not yours".to_string()));
            }
            Ok(())
        }
    }

    /// A client connection to an in-process peer that serves a `FakeSession` at each `(path, refuse)`.
    /// The peers talk over a socket pair, so no bus or desktop is needed.
    async fn client_with_sessions(
        sessions: &[(&OwnedObjectPath, bool)],
    ) -> (zbus::Connection, zbus::Connection, Arc<AtomicUsize>) {
        let closes = Arc::new(AtomicUsize::new(0));
        let (server_end, client_end) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut server = zbus::connection::Builder::unix_stream(server_end)
            .server(zbus::Guid::generate())
            .p2p();
        for (path, refuse) in sessions {
            server = server.serve_at(
                path.as_ref(),
                FakeSession {
                    closes: Arc::clone(&closes),
                    refuse: *refuse,
                },
            );
        }
        let client = zbus::connection::Builder::unix_stream(client_end).p2p();
        let (server, client) = tokio::try_join!(server.build(), client.build()).unwrap();
        (client, server, closes)
    }

    #[test]
    fn the_registry_lists_what_was_added_and_not_removed() {
        let registry = SessionRegistry::default();
        registry.add(path("a"));
        registry.add(path("b"));
        assert_eq!(registry.len(), 2);

        registry.remove(&path("a"));
        registry.remove(&path("not_there"));
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn only_a_vanished_session_counts_as_closed() {
        assert!(session_is_gone(&zbus::fdo::Error::UnknownObject("x".into()).into()));
        assert!(session_is_gone(&zbus::fdo::Error::UnknownMethod("x".into()).into()));
        assert!(!session_is_gone(&zbus::fdo::Error::AccessDenied("x".into()).into()));
        assert!(!session_is_gone(&zbus::fdo::Error::NoReply("x".into()).into()));
        assert!(!session_is_gone(&zbus::Error::Failure("x".into())));
    }

    #[test]
    fn a_close_with_no_runtime_says_so() {
        assert!(!spawn_on_runtime(async {}));
    }

    #[tokio::test]
    async fn a_close_inside_a_runtime_runs_the_task() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(spawn_on_runtime(async move {
            let _ = tx.send(());
        }));
        rx.await.expect("the spawned task ran");
    }

    #[tokio::test]
    async fn close_all_sends_close_for_every_open_session_and_empties_the_list() {
        let (a, b) = (path("a"), path("b"));
        let (client, _server, closes) = client_with_sessions(&[(&a, false), (&b, false)]).await;
        let registry = SessionRegistry::default();
        registry.add(a);
        registry.add(b);

        registry.close_all(&client).await.expect("both sessions close");

        assert_eq!(closes.load(Ordering::SeqCst), 2);
        assert_eq!(registry.len(), 0);

        // A second cleanup has nothing left to close.
        registry.close_all(&client).await.unwrap();
        assert_eq!(closes.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn close_all_treats_a_session_the_portal_dropped_as_closed() {
        let there = path("there");
        let (client, _server, closes) = client_with_sessions(&[(&there, false)]).await;
        let registry = SessionRegistry::default();
        registry.add(path("gone"));
        registry.add(there);

        registry
            .close_all(&client)
            .await
            .expect("an already closed session is not an error");
        assert_eq!(closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn close_all_tries_every_session_and_reports_a_refusal() {
        let (refused, fine) = (path("refused"), path("fine"));
        let (client, _server, closes) = client_with_sessions(&[(&refused, true), (&fine, false)]).await;
        let registry = SessionRegistry::default();
        registry.add(refused);
        registry.add(fine);

        let result = registry.close_all(&client).await;

        assert!(matches!(result, Err(PortalError::PortalRequest(_))), "{result:?}");
        assert_eq!(
            closes.load(Ordering::SeqCst),
            2,
            "the session after the refusal was not tried"
        );
        assert_eq!(registry.len(), 0);
    }

    // Note: PortalSessionHandle::new() requires an actual ashpd::Session which
    // can only be created with a D-Bus connection. Integration tests for session
    // creation are marked with #[ignore] and require a running Wayland session.
}
