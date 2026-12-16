//! PipeWire explicit sync for one stream: whether to ask for it, and the runtime check that turns it off.
//!
//! A buffer that carries explicit sync has a `spa_meta_sync_timeline` and two extra data blocks, the acquire
//! and release sync objects ([`crate::syncobj`]). The stream asks for them only while DMA-BUFs are handed
//! to the consumer in place, since a consumer that copies the pixels out has no use for the fences, and only
//! while the checks below haven't failed.
//!
//! The check is what makes it safe to offer on every GPU: a compositor can advertise explicit sync and not
//! make it work (NVIDIA's support has varied by driver and compositor). When waiting for the acquire point
//! fails [`FAILURE_LIMIT`] times in a row, the stream stops asking for explicit sync and renegotiates
//! without it, which leaves the implicit fences on the DMA-BUF as before.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tracing::{info, warn};

use crate::syncobj::DrmFile;

/// `SPA_META_SyncTimeline`, the ninth entry of `enum spa_meta_type` (Header is 1, VideoTransform 8). Written
/// out so the crate builds against PipeWire headers older than 1.2. It was once written as 10, which no
/// producer knew, and Mutter's request for 1 << 9 never met ours for 1 << 10: the buffers came without sync.
pub(crate) const SPA_META_SYNC_TIMELINE: u32 = 9;
/// `SPA_DATA_SyncObj`.
pub(crate) const SPA_DATA_SYNC_OBJ: u32 = 5;
/// `SPA_PARAM_BUFFERS_metaType`: a mask of the metadata types every buffer must carry.
pub(crate) const SPA_PARAM_BUFFERS_META_TYPE: u32 = 7;
/// `SPA_META_SYNC_TIMELINE_UNSCHEDULED_RELEASE`: set by the producer, cleared by a consumer that promises
/// to signal the release point.
pub(crate) const SYNC_TIMELINE_UNSCHEDULED_RELEASE: u32 = 1;

/// How long to wait for the compositor to finish drawing a buffer before the frame is skipped. A compositor
/// on a busy GPU takes well over a frame to finish one (KWin on an Intel GPU shared with a heavy client missed
/// 50 ms about once in five seconds), and a skipped frame is lost for good when the screen then goes still, so
/// the wait is long. Only a compositor that never signals reaches it, and then three of these turn the
/// feature off for the stream.
const ACQUIRE_TIMEOUT: Duration = Duration::from_millis(250);

/// The acquire wait: [`ACQUIRE_TIMEOUT`], or `LAMCO_PIPEWIRE_ACQUIRE_TIMEOUT_MS` milliseconds when that is set,
/// which is how the three-failures fallback is tried on a compositor that does signal in time.
pub(crate) fn acquire_timeout() -> Duration {
    static TIMEOUT: OnceLock<Duration> = OnceLock::new();
    *TIMEOUT.get_or_init(|| {
        std::env::var("LAMCO_PIPEWIRE_ACQUIRE_TIMEOUT_MS")
            .ok()
            .and_then(|millis| millis.parse().ok())
            .map_or(ACQUIRE_TIMEOUT, Duration::from_millis)
    })
}

/// Frames between two reports of how long the acquire waits took.
const WAIT_REPORT_FRAMES: u64 = 300;

/// Consecutive failures that turn explicit sync off for the stream.
pub(crate) const FAILURE_LIMIT: u32 = 3;

/// One stream's explicit sync state, shared between its callbacks and the PipeWire thread's loop.
pub(crate) struct SyncPolicy {
    enabled: bool,
    failed: AtomicBool,
    failures: AtomicU32,
    frames: AtomicU64,
    waited_nanos: AtomicU64,
    longest_wait_nanos: AtomicU64,
    renegotiate: AtomicBool,
    drm: OnceLock<Option<Arc<DrmFile>>>,
}

impl SyncPolicy {
    /// `enabled` is [`crate::stream::StreamConfig::explicit_sync`].
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            failed: AtomicBool::new(false),
            failures: AtomicU32::new(0),
            frames: AtomicU64::new(0),
            waited_nanos: AtomicU64::new(0),
            longest_wait_nanos: AtomicU64::new(0),
            renegotiate: AtomicBool::new(false),
            drm: OnceLock::new(),
        }
    }

    /// Whether the stream was configured to use explicit sync at all.
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether the stream asks the producer for explicit sync now.
    pub(crate) fn wanted(&self, passthrough: bool) -> bool {
        self.enabled && passthrough && !self.failed.load(Ordering::Acquire)
    }

    /// The render node the sync object ioctls go through, opened on first use. `None` where the machine has
    /// none that supports timeline sync objects, which also keeps explicit sync from being asked for.
    pub(crate) fn drm(&self) -> Option<&Arc<DrmFile>> {
        self.drm
            .get_or_init(|| match DrmFile::open_render_node() {
                Ok(drm) => Some(drm),
                Err(error) => {
                    warn!("Explicit sync is off: {error}");
                    self.failed.store(true, Ordering::Release);
                    None
                }
            })
            .as_ref()
    }

    /// A frame's acquire point signaled in time, `waited` after the wait began. How long the compositor takes
    /// to finish a frame is the number that says whether a producer's explicit sync is worth anything, so it is
    /// logged every [`WAIT_REPORT_FRAMES`] frames.
    pub(crate) fn record_success(&self, waited: Duration) {
        self.failures.store(0, Ordering::Release);
        let nanos = u64::try_from(waited.as_nanos()).unwrap_or(u64::MAX);
        self.waited_nanos.fetch_add(nanos, Ordering::Relaxed);
        self.longest_wait_nanos.fetch_max(nanos, Ordering::Relaxed);
        let frames = self.frames.fetch_add(1, Ordering::Relaxed) + 1;
        if frames == 1 {
            info!("Explicit sync is in use: the compositor's acquire points are being waited for");
        }
        if frames.is_multiple_of(WAIT_REPORT_FRAMES) {
            let total = self.waited_nanos.swap(0, Ordering::Relaxed);
            let longest = self.longest_wait_nanos.swap(0, Ordering::Relaxed);
            info!(
                "Explicit sync: the last {WAIT_REPORT_FRAMES} acquire waits took {:.2} ms on average and {:.1} ms at most",
                total as f64 / WAIT_REPORT_FRAMES as f64 / 1e6,
                longest as f64 / 1e6
            );
        }
    }

    /// A frame's sync points couldn't be used. After [`FAILURE_LIMIT`] in a row the stream gives up on
    /// explicit sync and renegotiates without it.
    pub(crate) fn record_failure(&self, reason: &str) {
        let failures = self.failures.fetch_add(1, Ordering::AcqRel) + 1;
        warn!("Explicit sync failed ({failures} in a row): {reason}");
        if failures >= FAILURE_LIMIT && !self.failed.swap(true, Ordering::AcqRel) {
            warn!("Explicit sync is turned off for this stream; the DMA-BUFs' implicit fences are used instead");
            self.renegotiate.store(true, Ordering::Release);
        }
    }

    /// Whether the stream is to renegotiate because explicit sync was just turned off. Read once.
    pub(crate) fn take_renegotiation(&self) -> bool {
        self.renegotiate.swap(false, Ordering::AcqRel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_sync_is_asked_for_only_with_passthrough_and_only_when_enabled() {
        let policy = SyncPolicy::new(true);
        assert!(policy.wanted(true));
        assert!(!policy.wanted(false));
        assert!(!SyncPolicy::new(false).wanted(true));
    }

    #[test]
    fn three_failures_in_a_row_turn_it_off_and_ask_for_a_renegotiation_once() {
        let policy = SyncPolicy::new(true);
        policy.record_failure("a");
        policy.record_failure("b");
        assert!(policy.wanted(true), "two failures aren't enough");
        assert!(!policy.take_renegotiation());
        policy.record_failure("c");
        assert!(!policy.wanted(true));
        assert!(policy.take_renegotiation());
        assert!(!policy.take_renegotiation(), "asked for once");
        policy.record_failure("d");
        assert!(!policy.take_renegotiation(), "and not again");
    }

    #[test]
    fn a_success_clears_the_count() {
        let policy = SyncPolicy::new(true);
        policy.record_failure("a");
        policy.record_failure("b");
        policy.record_success(Duration::ZERO);
        policy.record_failure("c");
        policy.record_failure("d");
        assert!(policy.wanted(true), "the run was broken by a success");
    }
}
