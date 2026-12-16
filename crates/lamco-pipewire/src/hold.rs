//! PipeWire buffers the capture keeps until the consumer is done with them.
//!
//! The usual path copies a frame out of the compositor's buffer and gives the buffer back at once.
//! A consumer that reads the buffer in place (a hardware encoder importing the DMA-BUF) needs the
//! compositor to leave it alone until the encoder has finished, so the capture keeps the buffer
//! instead of requeueing it and gives it back when the frame is dropped.
//!
//! Giving a buffer back has to happen on the PipeWire thread, and the frame is dropped wherever the
//! encoder runs. A dropped frame therefore only records its buffer as released; the PipeWire thread
//! requeues released buffers the next time it runs ([`Holds::give_back`]).

use std::cell::Cell;
use std::collections::HashSet;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use parking_lot::Mutex;
use pipewire::spa::buffer::Data;
use pipewire::spa::buffer::meta::Metadata;
use pipewire::stream::Stream;

use crate::explicit_sync::{SPA_DATA_SYNC_OBJ, SPA_META_SYNC_TIMELINE, SYNC_TIMELINE_UNSCHEDULED_RELEASE};
use crate::meta::MetaSource;
use crate::syncobj::{DrmFile, ReleaseSignal, Syncobj};

#[derive(Default)]
struct HoldState {
    /// `pw_buffer` addresses kept and not yet given back, whether or not the consumer has let go.
    held: HashSet<usize>,
    /// Addresses of held buffers whose frames were dropped, waiting for the PipeWire thread.
    released: Vec<usize>,
}

/// One stream's record of the buffers it keeps, shared between the PipeWire thread and the frames.
#[derive(Clone)]
pub(crate) struct Holds {
    state: Arc<Mutex<HoldState>>,
    limit: usize,
}

impl Holds {
    /// A record that keeps at most `limit` buffers. The stream has a handful, and the compositor
    /// must always have one left to draw into, so the limit is a few fewer than the stream's count.
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(HoldState::default())),
            limit,
        }
    }

    /// Keeps `buffer`, or returns `None` when the limit is reached and the buffer must be requeued.
    ///
    /// `release` is the buffer's explicit sync release point, signaled when the hold is dropped; when the
    /// buffer isn't kept it is signaled at once, since the compositor may have the buffer back.
    pub(crate) fn keep(&self, buffer: usize, release: Option<ReleaseSignal>) -> Option<BufferHold> {
        let mut state = self.state.lock();
        if state.held.len() >= self.limit {
            return None;
        }
        state.held.insert(buffer);
        Some(BufferHold {
            buffer,
            state: Arc::clone(&self.state),
            release,
        })
    }

    /// Hands every released buffer that is still held to `requeue`, on the PipeWire thread.
    pub(crate) fn give_back(&self, mut requeue: impl FnMut(usize)) {
        let mut state = self.state.lock();
        if state.released.is_empty() {
            return;
        }
        for buffer in std::mem::take(&mut state.released) {
            if state.held.remove(&buffer) {
                requeue(buffer);
            }
        }
    }

    /// PipeWire is destroying `buffer`. It must not be requeued afterwards, whoever still holds it.
    pub(crate) fn forget(&self, buffer: usize) {
        let mut state = self.state.lock();
        state.held.remove(&buffer);
        state.released.retain(|&b| b != buffer);
    }

    #[cfg(test)]
    fn held(&self) -> usize {
        self.state.lock().held.len()
    }
}

/// Keeps a PipeWire buffer out of the compositor's hands until it is dropped.
///
/// A frame carries one for as long as a consumer may read the frame's DMA-BUF in place.
pub(crate) struct BufferHold {
    buffer: usize,
    state: Arc<Mutex<HoldState>>,
    release: Option<ReleaseSignal>,
}

impl Drop for BufferHold {
    fn drop(&mut self) {
        // The consumer is done reading, so the compositor may write again once the buffer is requeued.
        if let Some(release) = self.release.as_mut() {
            release.signal();
        }
        self.state.lock().released.push(self.buffer);
    }
}

/// `struct spa_meta_sync_timeline`.
#[repr(C)]
struct SyncTimelineMeta {
    flags: u32,
    padding: u32,
    acquire_point: u64,
    release_point: u64,
}

/// A buffer's explicit sync points: wait for `acquire_point` on `acquire` before reading the buffer, and
/// the release point is signaled when `release` is.
pub(crate) struct FrameSync {
    pub(crate) acquire: Syncobj,
    pub(crate) acquire_point: u64,
    pub(crate) release: ReleaseSignal,
}

/// Why a buffer's sync points couldn't be used.
pub(crate) enum SyncProblem {
    /// The buffer has the timeline metadata without the two sync object blocks that go with it.
    MissingBlocks,
    Import(std::io::Error),
}

impl std::fmt::Display for SyncProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingBlocks => f.write_str("the timeline metadata has no sync object blocks with it"),
            Self::Import(error) => write!(f, "a sync object couldn't be imported: {error}"),
        }
    }
}

/// A buffer taken from a stream's queue, requeued when dropped unless the capture keeps it.
///
/// pipewire-rs's own buffer type requeues on drop and offers no way to keep one, and a kept buffer
/// has to be named by its address so it can be requeued later from the PipeWire thread.
pub(crate) struct RawBuffer<'s> {
    buffer: NonNull<pipewire::sys::pw_buffer>,
    stream: &'s Stream,
    kept: Rc<Cell<bool>>,
}

impl<'s> RawBuffer<'s> {
    /// The next buffer the stream has queued for the consumer, if any.
    pub(crate) fn dequeue(stream: &'s Stream) -> Option<Self> {
        // SAFETY: the pointer comes straight from the stream and is requeued to it exactly once, by
        // `Drop` or, when kept, by `Holds::give_back` on this thread.
        let raw = unsafe { stream.dequeue_raw_buffer() };
        NonNull::new(raw).map(|buffer| Self {
            buffer,
            stream,
            kept: Rc::new(Cell::new(false)),
        })
    }

    /// The buffer's address, which names it to [`Holds`].
    pub(crate) fn address(&self) -> usize {
        self.buffer.as_ptr() as usize
    }

    /// Setting the flag hands requeueing this buffer to [`Holds`]. It is a handle of its own so it
    /// can be set while the buffer's data blocks are borrowed.
    pub(crate) fn kept_flag(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.kept)
    }

    pub(crate) fn datas_mut(&mut self) -> &mut [Data] {
        // SAFETY: the pw_buffer and its spa_buffer live until the buffer is requeued, which can't
        // happen while `self` exists; `Data` is a transparent wrapper over `spa_data`.
        unsafe {
            let spa_buffer = self.buffer.as_ref().buffer;
            if spa_buffer.is_null() || (*spa_buffer).n_datas == 0 || (*spa_buffer).datas.is_null() {
                return &mut [];
            }
            std::slice::from_raw_parts_mut((*spa_buffer).datas.cast::<Data>(), (*spa_buffer).n_datas as usize)
        }
    }
}

impl RawBuffer<'_> {
    /// The buffer's explicit sync points, when the producer sent them: the timeline metadata and, as the
    /// last two data blocks, the acquire and release sync objects.
    pub(crate) fn frame_sync(&self, drm: &Arc<DrmFile>) -> Result<Option<FrameSync>, SyncProblem> {
        // SAFETY: as in `datas_mut`; the metadata and the data blocks are read here and the descriptors are
        // imported into handles of this process before anything can requeue the buffer.
        unsafe {
            let spa_buffer = self.buffer.as_ref().buffer;
            if spa_buffer.is_null() || (*spa_buffer).n_metas == 0 {
                return Ok(None);
            }
            let timeline = pipewire::spa::sys::spa_buffer_find_meta_data(
                spa_buffer,
                SPA_META_SYNC_TIMELINE,
                std::mem::size_of::<SyncTimelineMeta>(),
            )
            .cast::<SyncTimelineMeta>();
            let Some(timeline) = timeline.as_mut() else {
                return Ok(None);
            };
            let blocks = (*spa_buffer).n_datas as usize;
            if blocks < 3 || (*spa_buffer).datas.is_null() {
                return Err(SyncProblem::MissingBlocks);
            }
            let datas = std::slice::from_raw_parts((*spa_buffer).datas, blocks);
            let (acquire, release) = (&datas[blocks - 2], &datas[blocks - 1]);
            if acquire.type_ != SPA_DATA_SYNC_OBJ || release.type_ != SPA_DATA_SYNC_OBJ {
                return Err(SyncProblem::MissingBlocks);
            }
            let import = |fd: i64| {
                let fd = i32::try_from(fd).map_err(|_| SyncProblem::MissingBlocks)?;
                Syncobj::import(drm, std::os::fd::BorrowedFd::borrow_raw(fd)).map_err(SyncProblem::Import)
            };
            let acquire_object = import(acquire.fd)?;
            let release_object = import(release.fd)?;
            // This consumer signals the release point.
            timeline.flags &= !SYNC_TIMELINE_UNSCHEDULED_RELEASE;
            Ok(Some(FrameSync {
                acquire: acquire_object,
                acquire_point: timeline.acquire_point,
                release: ReleaseSignal::new(release_object, timeline.release_point),
            }))
        }
    }
}

impl MetaSource for RawBuffer<'_> {
    fn find_meta<T: Metadata>(&self) -> Option<&T> {
        // SAFETY: as in `datas_mut`; the metadata is only read, and the reference can't outlive `self`.
        unsafe {
            let spa_buffer = self.buffer.as_ref().buffer;
            if spa_buffer.is_null() || (*spa_buffer).n_metas == 0 {
                return None;
            }
            let found = if T::META_TYPE == pipewire::spa::sys::SPA_META_VideoDamage {
                pipewire::spa::sys::spa_buffer_find_meta(spa_buffer, T::META_TYPE).cast::<T>()
            } else {
                pipewire::spa::sys::spa_buffer_find_meta_data(spa_buffer, T::META_TYPE, std::mem::size_of::<T>())
                    .cast::<T>()
            };
            found.as_ref()
        }
    }
}

impl Drop for RawBuffer<'_> {
    fn drop(&mut self) {
        if self.kept.get() {
            return;
        }
        // SAFETY: taken from this stream by `dequeue` and not requeued since.
        unsafe { self.stream.queue_raw_buffer(self.buffer.as_ptr()) };
    }
}

/// Requeues the buffer at `address` to `stream`.
///
/// # Safety
///
/// `address` must be a buffer [`Holds::give_back`] returned for this stream, called on the PipeWire
/// thread, which is what `give_back` guarantees for the buffers it hands out.
pub(crate) unsafe fn requeue(stream: &Stream, address: usize) {
    // SAFETY: by this function's contract.
    unsafe { stream.queue_raw_buffer(address as *mut pipewire::sys::pw_buffer) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given_back(holds: &Holds) -> Vec<usize> {
        let mut out = Vec::new();
        holds.give_back(|b| out.push(b));
        out.sort_unstable();
        out
    }

    #[test]
    fn a_dropped_hold_is_given_back_on_the_next_pass_and_only_once() {
        let holds = Holds::new(2);
        let hold = holds.keep(0x10, None).expect("room for one");
        assert_eq!(holds.held(), 1);
        assert!(given_back(&holds).is_empty(), "not while the frame is alive");
        drop(hold);
        assert_eq!(given_back(&holds), vec![0x10]);
        assert_eq!(holds.held(), 0);
        assert!(given_back(&holds).is_empty());
    }

    #[test]
    fn the_limit_leaves_buffers_for_the_compositor() {
        let holds = Holds::new(2);
        let first = holds.keep(1, None).expect("first");
        let _second = holds.keep(2, None).expect("second");
        assert!(holds.keep(3, None).is_none(), "a third would starve the compositor");
        drop(first);
        assert!(
            holds.keep(3, None).is_none(),
            "a released buffer counts until it is requeued"
        );
        assert_eq!(given_back(&holds), vec![1]);
        assert!(holds.keep(3, None).is_some());
    }

    #[test]
    fn a_buffer_pipewire_destroyed_is_never_requeued() {
        let holds = Holds::new(2);
        let hold = holds.keep(0x20, None).expect("room");
        holds.forget(0x20);
        drop(hold);
        assert!(given_back(&holds).is_empty());
        let other = holds.keep(0x30, None).expect("room");
        drop(other);
        holds.forget(0x30);
        assert!(given_back(&holds).is_empty(), "forgotten after it was released too");
    }

    #[test]
    fn a_frame_dropped_after_the_stream_is_gone_does_nothing() {
        let holds = Holds::new(1);
        let hold = holds.keep(0x40, None).expect("room");
        drop(holds);
        drop(hold);
    }

    #[test]
    fn a_hold_can_move_to_another_thread() {
        let holds = Holds::new(1);
        let hold = holds.keep(0x50, None).expect("room");
        std::thread::spawn(move || drop(hold)).join().expect("thread");
        assert_eq!(given_back(&holds), vec![0x50]);
    }
}
