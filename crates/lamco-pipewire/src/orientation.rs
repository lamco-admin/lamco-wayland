//! Frame Orientation at the Copy
//!
//! The copy that moves a frame out of PipeWire's buffer already touches every
//! byte, so it can write the rows in the opposite order at no extra cost. A
//! consumer that has found its frames arrive bottom-up asks for that through
//! [`CopyOrientation`], and each frame says whether its rows were reversed
//! ([`VideoFrame::applied`](crate::frame::VideoFrame::applied)), so the
//! consumer never has to guess which frames the request reached.
//!
//! Only a row reversal is folded. A mirror or a rotation needs a pass of its
//! own, which is the consumer's.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use lamco_frame_orientation::FrameTransform;

/// The orientation a stream's copies are asked to produce. Cheap to clone;
/// every clone sets and reads the same value.
///
/// It starts as [`FrameTransform::Upright`], which leaves the copy as it has
/// always been. Set to [`FrameTransform::VerticalFlip`], memory frames are
/// written with their rows in reverse order. Any other transform is ignored
/// by the copy.
#[derive(Debug, Clone, Default)]
pub struct CopyOrientation(Arc<AtomicU8>);

impl CopyOrientation {
    /// Takes effect at the next frame of every stream that holds this handle.
    pub fn set(&self, transform: FrameTransform) {
        self.0.store(transform as u8, Ordering::Release);
    }

    pub fn get(&self) -> FrameTransform {
        FrameTransform::from_wl_code(u32::from(self.0.load(Ordering::Acquire))).unwrap_or_default()
    }

    pub(crate) fn row_order(&self) -> RowOrder {
        if self.get() == FrameTransform::VerticalFlip {
            RowOrder::Reversed
        } else {
            RowOrder::AsStored
        }
    }
}

/// The order a copy writes a frame's rows in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowOrder {
    AsStored,
    Reversed,
}

/// Appends `src` to `out` and returns the order its rows were written in.
///
/// `Reversed` is honoured only when `src` divides into `height` equal rows,
/// which is also how the frame's stride is worked out afterwards. A buffer
/// that doesn't is copied as stored, and the frame says so.
pub(crate) fn append_rows(src: &[u8], height: u32, order: RowOrder, out: &mut Vec<u8>) -> RowOrder {
    let rows = height as usize;
    if order == RowOrder::AsStored || rows == 0 || src.is_empty() || !src.len().is_multiple_of(rows) {
        out.extend_from_slice(src);
        return RowOrder::AsStored;
    }
    for row in src.chunks_exact(src.len() / rows).rev() {
        out.extend_from_slice(row);
    }
    RowOrder::Reversed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(count: u8, stride: usize) -> Vec<u8> {
        (0..count).flat_map(|row| std::iter::repeat_n(row, stride)).collect()
    }

    #[test]
    fn the_handle_starts_upright_and_leaves_the_copy_alone() {
        let handle = CopyOrientation::default();
        assert_eq!(handle.get(), FrameTransform::Upright);
        assert_eq!(handle.row_order(), RowOrder::AsStored);
    }

    #[test]
    fn every_clone_of_the_handle_sees_a_change() {
        let handle = CopyOrientation::default();
        let on_the_capture_thread = handle.clone();
        handle.set(FrameTransform::VerticalFlip);
        assert_eq!(on_the_capture_thread.get(), FrameTransform::VerticalFlip);
        assert_eq!(on_the_capture_thread.row_order(), RowOrder::Reversed);
        handle.set(FrameTransform::Upright);
        assert_eq!(on_the_capture_thread.row_order(), RowOrder::AsStored);
    }

    #[test]
    fn only_a_row_reversal_is_folded() {
        let handle = CopyOrientation::default();
        for transform in FrameTransform::ALL {
            handle.set(transform);
            let expected = if transform == FrameTransform::VerticalFlip {
                RowOrder::Reversed
            } else {
                RowOrder::AsStored
            };
            assert_eq!(handle.row_order(), expected, "{transform:?}");
        }
    }

    #[test]
    fn a_copy_as_stored_is_the_bytes_as_they_were() {
        let src = rows(5, 12);
        let mut out = vec![0xAA];
        assert_eq!(append_rows(&src, 5, RowOrder::AsStored, &mut out), RowOrder::AsStored);
        assert_eq!(out[0], 0xAA);
        assert_eq!(out[1..], src);
    }

    #[test]
    fn a_reversed_copy_writes_the_last_row_first() {
        for height in [1u8, 2, 5, 8] {
            let src = rows(height, 12);
            let mut out = Vec::new();
            assert_eq!(
                append_rows(&src, u32::from(height), RowOrder::Reversed, &mut out),
                RowOrder::Reversed
            );
            assert_eq!(out.len(), src.len());
            for (row, bytes) in out.as_chunks::<12>().0.iter().enumerate() {
                assert!(
                    bytes.iter().all(|&b| b == height - 1 - row as u8),
                    "height {height} row {row}"
                );
            }
        }
    }

    #[test]
    fn a_buffer_that_is_not_whole_rows_is_copied_as_stored() {
        let mut src = rows(5, 12);
        src.push(0xEE);
        let mut out = Vec::new();
        assert_eq!(append_rows(&src, 5, RowOrder::Reversed, &mut out), RowOrder::AsStored);
        assert_eq!(out, src);

        let mut out = Vec::new();
        assert_eq!(append_rows(&src, 0, RowOrder::Reversed, &mut out), RowOrder::AsStored);
        assert_eq!(out, src);
    }
}
