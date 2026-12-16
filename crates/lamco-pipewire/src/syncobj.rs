//! DRM sync objects, for PipeWire's explicit sync.
//!
//! With explicit sync a producer hands over two extra file descriptors in each buffer, the acquire and the
//! release timeline, and a `spa_meta_sync_timeline` with a point on each. The consumer waits for the acquire
//! point before it reads the buffer and signals the release point when it is done, so the compositor never
//! has to guess from implicit fences on the DMA-BUF. This module is the kernel half of that: import a sync
//! object from its file descriptor, wait for a point on it, signal a point on it.
//!
//! The ioctls are DRM core, not a driver's, so any render node of the machine serves. A sync object is a
//! kernel object that several devices can share, which is why a render node other than the compositor's
//! GPU works too.

use std::fs::OpenOptions;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::Duration;

/// `_IOWR('d', nr, size)` for the DRM ioctls below.
const fn drm_iowr(nr: u64, size: usize) -> libc::c_ulong {
    ((3u64 << 30) | ((size as u64) << 16) | ((b'd' as u64) << 8) | nr) as libc::c_ulong
}

#[repr(C)]
struct GetCap {
    capability: u64,
    value: u64,
}

#[repr(C)]
struct SyncobjHandle {
    handle: u32,
    flags: u32,
    fd: i32,
    pad: u32,
    point: u64,
}

#[repr(C)]
struct SyncobjDestroy {
    handle: u32,
    pad: u32,
}

#[cfg(test)]
#[repr(C)]
struct SyncobjCreate {
    handle: u32,
    flags: u32,
}

#[repr(C)]
struct SyncobjTimelineWait {
    handles: u64,
    points: u64,
    timeout_nsec: i64,
    count_handles: u32,
    flags: u32,
    first_signaled: u32,
    pad: u32,
    deadline_nsec: u64,
}

#[repr(C)]
struct SyncobjTimelineArray {
    handles: u64,
    points: u64,
    count_handles: u32,
    flags: u32,
}

const DRM_IOCTL_GET_CAP: libc::c_ulong = drm_iowr(0x0c, std::mem::size_of::<GetCap>());
#[cfg(test)]
const DRM_IOCTL_SYNCOBJ_CREATE: libc::c_ulong = drm_iowr(0xbf, std::mem::size_of::<SyncobjCreate>());
const DRM_IOCTL_SYNCOBJ_DESTROY: libc::c_ulong = drm_iowr(0xc0, std::mem::size_of::<SyncobjDestroy>());
#[cfg(test)]
const DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD: libc::c_ulong = drm_iowr(0xc1, std::mem::size_of::<SyncobjHandle>());
const DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE: libc::c_ulong = drm_iowr(0xc2, std::mem::size_of::<SyncobjHandle>());
const DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT: libc::c_ulong = drm_iowr(0xca, std::mem::size_of::<SyncobjTimelineWait>());
const DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL: libc::c_ulong = drm_iowr(0xcd, std::mem::size_of::<SyncobjTimelineArray>());

const DRM_CAP_SYNCOBJ_TIMELINE: u64 = 0x14;
/// Wait for a point nobody has submitted work for yet, instead of failing.
const DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT: u32 = 1 << 1;

fn drm_ioctl<T>(fd: i32, request: libc::c_ulong, argument: &mut T) -> io::Result<()> {
    loop {
        // SAFETY: `argument` is a live repr(C) struct of the size the request number encodes, and the kernel
        // reads and writes only that many bytes of it.
        let status = unsafe { libc::ioctl(fd, request, std::ptr::from_mut(argument)) };
        if status == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// An open render node, for the sync object ioctls.
pub(crate) struct DrmFile(OwnedFd);

impl DrmFile {
    /// The first render node of the machine that supports timeline sync objects.
    pub(crate) fn open_render_node() -> io::Result<Arc<Self>> {
        let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri")?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
            .map(|entry| entry.path())
            .collect();
        nodes.sort();
        for node in nodes {
            let Ok(file) = OpenOptions::new().read(true).write(true).open(&node) else {
                continue;
            };
            let drm = Self(OwnedFd::from(file));
            if drm.supports_timelines() {
                return Ok(Arc::new(drm));
            }
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "no render node supports timeline sync objects",
        ))
    }

    fn supports_timelines(&self) -> bool {
        let mut cap = GetCap {
            capability: DRM_CAP_SYNCOBJ_TIMELINE,
            value: 0,
        };
        drm_ioctl(self.0.as_raw_fd(), DRM_IOCTL_GET_CAP, &mut cap).is_ok() && cap.value != 0
    }
}

/// A sync object the process holds a handle on, destroyed when dropped. The kernel object lives on while
/// anyone else, the compositor for one, still holds it.
pub(crate) struct Syncobj {
    drm: Arc<DrmFile>,
    handle: u32,
}

/// What waiting for a point came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Waited {
    Signaled,
    TimedOut,
}

#[allow(
    clippy::useless_conversion,
    reason = "tv_sec and tv_nsec are narrower than i64 on 32-bit targets"
)]
fn monotonic_nanoseconds() -> i64 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid pointer to a timespec, and CLOCK_MONOTONIC always exists.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut now) };
    i64::from(now.tv_sec) * 1_000_000_000 + i64::from(now.tv_nsec)
}

impl Syncobj {
    /// A handle for the sync object behind `fd`. The descriptor can be closed afterwards.
    pub(crate) fn import(drm: &Arc<DrmFile>, fd: BorrowedFd<'_>) -> io::Result<Self> {
        let mut request = SyncobjHandle {
            handle: 0,
            flags: 0,
            fd: fd.as_raw_fd(),
            pad: 0,
            point: 0,
        };
        drm_ioctl(drm.0.as_raw_fd(), DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE, &mut request)?;
        Ok(Self {
            drm: Arc::clone(drm),
            handle: request.handle,
        })
    }

    /// Waits for `point` to signal, for at most `timeout`.
    pub(crate) fn wait(&self, point: u64, timeout: Duration) -> io::Result<Waited> {
        let handle = u64::from(self.handle);
        let mut request = SyncobjTimelineWait {
            handles: std::ptr::from_ref(&handle) as u64,
            points: std::ptr::from_ref(&point) as u64,
            // The kernel takes an absolute CLOCK_MONOTONIC time.
            timeout_nsec: monotonic_nanoseconds().saturating_add(i64::try_from(timeout.as_nanos()).unwrap_or(i64::MAX)),
            count_handles: 1,
            flags: DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
            first_signaled: 0,
            pad: 0,
            deadline_nsec: 0,
        };
        match drm_ioctl(self.drm.0.as_raw_fd(), DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT, &mut request) {
            Ok(()) => Ok(Waited::Signaled),
            Err(error) if error.raw_os_error() == Some(libc::ETIME) => Ok(Waited::TimedOut),
            Err(error) => Err(error),
        }
    }

    /// Signals `point` from the CPU.
    pub(crate) fn signal(&self, point: u64) -> io::Result<()> {
        let handle = u64::from(self.handle);
        let mut request = SyncobjTimelineArray {
            handles: std::ptr::from_ref(&handle) as u64,
            points: std::ptr::from_ref(&point) as u64,
            count_handles: 1,
            flags: 0,
        };
        drm_ioctl(self.drm.0.as_raw_fd(), DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL, &mut request)
    }
}

impl Drop for Syncobj {
    fn drop(&mut self) {
        let mut request = SyncobjDestroy {
            handle: self.handle,
            pad: 0,
        };
        // The handle is gone either way; there is nothing to do about a failure here.
        let _ = drm_ioctl(self.drm.0.as_raw_fd(), DRM_IOCTL_SYNCOBJ_DESTROY, &mut request);
    }
}

/// The release point of a buffer, signaled when whoever read the buffer is done with it, or when it is
/// dropped without having been signaled so the compositor is never left waiting.
pub(crate) struct ReleaseSignal {
    syncobj: Syncobj,
    point: u64,
    signaled: bool,
}

impl ReleaseSignal {
    pub(crate) fn new(syncobj: Syncobj, point: u64) -> Self {
        Self {
            syncobj,
            point,
            signaled: false,
        }
    }

    /// Signals the point, once.
    pub(crate) fn signal(&mut self) {
        if std::mem::replace(&mut self.signaled, true) {
            return;
        }
        if let Err(error) = self.syncobj.signal(self.point) {
            tracing::warn!("Couldn't signal the release point {}: {error}", self.point);
        }
    }
}

impl Drop for ReleaseSignal {
    fn drop(&mut self) {
        self.signal();
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::{AsFd, FromRawFd};

    use super::*;

    /// A render node that supports timeline sync objects, or `None` on a machine without one.
    fn drm() -> Option<Arc<DrmFile>> {
        DrmFile::open_render_node().ok()
    }

    /// A sync object and the descriptor another process would be handed for it.
    fn shared_syncobj(drm: &Arc<DrmFile>) -> (Syncobj, OwnedFd) {
        let mut create = SyncobjCreate { handle: 0, flags: 0 };
        drm_ioctl(drm.0.as_raw_fd(), DRM_IOCTL_SYNCOBJ_CREATE, &mut create).expect("create a sync object");
        let owner = Syncobj {
            drm: Arc::clone(drm),
            handle: create.handle,
        };
        let mut export = SyncobjHandle {
            handle: create.handle,
            flags: 0,
            fd: -1,
            pad: 0,
            point: 0,
        };
        drm_ioctl(drm.0.as_raw_fd(), DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD, &mut export).expect("export the sync object");
        // SAFETY: the kernel just returned this descriptor and nothing else owns it.
        (owner, unsafe { OwnedFd::from_raw_fd(export.fd) })
    }

    #[test]
    fn a_signaled_point_ends_the_wait_and_a_later_point_times_out() {
        let Some(drm) = drm() else { return };
        let (owner, fd) = shared_syncobj(&drm);
        let imported = Syncobj::import(&drm, fd.as_fd()).expect("import the descriptor");

        owner.signal(5).expect("signal point 5");
        assert_eq!(
            imported.wait(5, Duration::from_millis(50)).expect("wait"),
            Waited::Signaled
        );
        assert_eq!(
            imported.wait(3, Duration::from_millis(50)).expect("wait"),
            Waited::Signaled
        );
        assert_eq!(
            imported.wait(6, Duration::from_millis(20)).expect("wait"),
            Waited::TimedOut
        );
    }

    #[test]
    fn a_wait_for_a_point_signaled_later_returns_when_it_is() {
        let Some(drm) = drm() else { return };
        let (owner, fd) = shared_syncobj(&drm);
        let imported = Syncobj::import(&drm, fd.as_fd()).expect("import the descriptor");

        let signaler = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            owner.signal(1).expect("signal point 1");
            owner
        });
        assert_eq!(
            imported.wait(1, Duration::from_secs(2)).expect("wait"),
            Waited::Signaled
        );
        let _owner = signaler.join().expect("signaler thread");
    }

    #[test]
    fn a_release_signal_fires_when_dropped_unsignaled_and_only_once() {
        let Some(drm) = drm() else { return };
        let (owner, fd) = shared_syncobj(&drm);
        let release = ReleaseSignal::new(Syncobj::import(&drm, fd.as_fd()).expect("import"), 7);
        assert_eq!(
            owner.wait(7, Duration::from_millis(10)).expect("wait"),
            Waited::TimedOut
        );
        drop(release);
        assert_eq!(
            owner.wait(7, Duration::from_millis(50)).expect("wait"),
            Waited::Signaled
        );
    }
}
