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

use crate::meta::MetaSource;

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
    pub(crate) fn keep(&self, buffer: usize) -> Option<BufferHold> {
        let mut state = self.state.lock();
        if state.held.len() >= self.limit {
            return None;
        }
        state.held.insert(buffer);
        Some(BufferHold {
            buffer,
            state: Arc::clone(&self.state),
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
}

impl Drop for BufferHold {
    fn drop(&mut self) {
        self.state.lock().released.push(self.buffer);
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
        let hold = holds.keep(0x10).expect("room for one");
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
        let first = holds.keep(1).expect("first");
        let _second = holds.keep(2).expect("second");
        assert!(holds.keep(3).is_none(), "a third would starve the compositor");
        drop(first);
        assert!(holds.keep(3).is_none(), "a released buffer counts until it is requeued");
        assert_eq!(given_back(&holds), vec![1]);
        assert!(holds.keep(3).is_some());
    }

    #[test]
    fn a_buffer_pipewire_destroyed_is_never_requeued() {
        let holds = Holds::new(2);
        let hold = holds.keep(0x20).expect("room");
        holds.forget(0x20);
        drop(hold);
        assert!(given_back(&holds).is_empty());
        let other = holds.keep(0x30).expect("room");
        drop(other);
        holds.forget(0x30);
        assert!(given_back(&holds).is_empty(), "forgotten after it was released too");
    }

    #[test]
    fn a_frame_dropped_after_the_stream_is_gone_does_nothing() {
        let holds = Holds::new(1);
        let hold = holds.keep(0x40).expect("room");
        drop(holds);
        drop(hold);
    }

    #[test]
    fn a_hold_can_move_to_another_thread() {
        let holds = Holds::new(1);
        let hold = holds.keep(0x50).expect("room");
        std::thread::spawn(move || drop(hold)).join().expect("thread");
        assert_eq!(given_back(&holds), vec![0x50]);
    }
}
