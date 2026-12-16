//! Buffer Metadata Extraction
//!
//! Reads SPA metadata from PipeWire buffers. Compositors attach metadata
//! to signal buffer orientation (VideoTransform), timing (Header),
//! crop regions (VideoCrop), damage rectangles (VideoDamage), and
//! cursor state (Cursor).
//!
//! All metadata types are optional — compositors only provide what they
//! support, and consumers must handle absent metadata gracefully.
//!
//! Extraction goes through libspa 0.10's safe metadata wrappers
//! ([`Buffer::find_meta`]) rather than raw `libspa_sys` pointer access, so
//! this module contains no `unsafe` code.

use lamco_frame_orientation::{FrameTransform, OrientationClaim};
use libspa::buffer::meta::{MetaCursor, MetaHeader, MetaVideoCrop, MetaVideoDamage, MetaVideoTransform};
use pipewire::buffer::Buffer;
use pipewire::spa::buffer::meta::Metadata;
use tracing::{debug, trace};

/// Metadata extracted from a PipeWire buffer's SPA metadata array.
///
/// All fields are `Option` because compositors may not provide all types,
/// even when requested during stream negotiation.
#[derive(Debug, Clone, Default)]
pub struct BufferMeta {
    /// SPA_META_Header: presentation timestamp, flags, sequence number.
    /// Provides compositor-authoritative timing and buffer health signals
    /// (CORRUPTED, DISCONT, GAP flags).
    pub header: Option<HeaderMeta>,

    /// SPA_META_VideoTransform: buffer orientation (0-7).
    /// Maps 1:1 to wl_output.transform values.
    pub transform: Option<u32>,

    /// SPA_META_VideoCrop: source crop region within the buffer.
    /// Compositor may send oversized buffers with crop hints.
    pub crop: Option<CropRegion>,

    /// SPA_META_VideoDamage: changed regions since last buffer.
    /// Enables partial-frame encoding for bandwidth optimization.
    ///
    /// In the coordinates of the picture as the producer declares it: The transform it
    /// declares ([`claim`](Self::claim)) moves these rectangles along with the pixels, and a
    /// correction found by checking the pixels, or set by hand, doesn't.
    pub damage: Vec<DamageRect>,

    /// SPA_META_Cursor: cursor position, hotspot, and (when present) bitmap.
    pub cursor: Option<CursorMeta>,

    /// Chunk stride from spa_chunk (signed i32).
    /// Negative stride means the buffer is stored bottom-up (GL convention).
    /// Set from the buffer's data chunk, not from SPA metadata.
    pub chunk_stride: i32,

    /// Buffer data type (1=MemPtr, 2=MemFd, 3=DmaBuf).
    /// Different buffer types may require different transform handling
    /// due to compositor-specific code paths for each type.
    pub buffer_type: u32,

    /// Whether the producer set `SPA_DATA_FLAG_MAPPABLE` on the first data block.
    ///
    /// A CPU read of a block without this flag is out of contract. It does not
    /// fail loudly: mapping host-resident GPU memory succeeds and returns
    /// zeros, so this flag is the only advance warning that a mmap will produce
    /// nothing. Set from the data block, not from SPA metadata.
    pub mappable: bool,

    /// Whether the producer set `SPA_CHUNK_FLAG_EMPTY` on the first chunk.
    ///
    /// An explicit "nothing this cycle", as opposed to a zero size, which is
    /// only an absence. Set from the data chunk, not from SPA metadata.
    pub chunk_empty: bool,

    /// Best guess that a `SPA_CHUNK_FLAG_CORRUPTED` chunk is a cursor-only
    /// update rather than a failed paint.
    ///
    /// Mutter marks a buffer that carries only a cursor move corrupted with
    /// size 0, the same wire signature as a genuine recording failure (it
    /// clears the header flags on both paths). The only tell is a valid
    /// SPA_META_Cursor on the buffer, and a recycled slot can carry a stale
    /// one, so this is a heuristic, not a classification.
    ///
    /// Such a buffer always reaches the consumer, so the cursor change isn't
    /// lost. Mutter's has no pixels, so its frame comes with an empty buffer,
    /// and `VideoFrame::is_valid()` is false for it as for any corrupted frame.
    pub cursor_only_update: bool,
}

impl BufferMeta {
    /// What the producer says about the layout of this buffer's rows.
    ///
    /// Transform metadata states a transform, and a transform of 0 states upright rows. A
    /// negative chunk stride states that the rows run bottom-up, which comes after the stated
    /// transform as a flip top to bottom ([`FrameTransform::with_vertical_flip`]); without
    /// transform metadata it's the flip alone. With neither the producer has said nothing,
    /// which is [`OrientationClaim::Unknown`] and not a claim of upright: KWin delivers
    /// bottom-up memory buffers with no transform and a positive stride whenever it composites
    /// with OpenGL ES (6.0 to 6.7).
    ///
    /// A transform value outside the eight that `wl_output` defines states nothing, whatever
    /// the stride.
    pub fn claim(&self) -> OrientationClaim {
        let bottom_up = self.chunk_stride < 0;
        let stated = match self.transform {
            Some(code) => FrameTransform::from_wl_code(code),
            None if bottom_up => Some(FrameTransform::Upright),
            None => None,
        };
        stated.map_or(OrientationClaim::Unknown, |transform| {
            OrientationClaim::Declared(transform.with_vertical_flip(bottom_up))
        })
    }
}

/// Timing and health metadata from SPA_META_Header.
#[derive(Debug, Clone)]
pub struct HeaderMeta {
    /// Presentation timestamp in nanoseconds
    pub pts: i64,
    /// Decode timestamp offset from PTS
    pub dts_offset: i64,
    /// Sequence number (increments per frame)
    pub seq: u64,
    /// Buffer flags (CORRUPTED, DISCONT, GAP, DELTA_UNIT)
    pub flags: u32,
}

impl HeaderMeta {
    /// Producer marked this buffer as not continuous with the previous one.
    ///
    /// A capture consumer that tracks damage regions incrementally has to treat
    /// a discontinuity as a full-frame invalidation: the accumulated damage
    /// state describes a sequence this buffer is not part of.
    pub fn is_discont(&self) -> bool {
        self.flags & crate::ffi::spa_flags::SPA_META_HEADER_FLAG_DISCONT != 0
    }

    /// Producer marked this buffer's data as possibly corrupted.
    ///
    /// Independent of the chunk-level `SPA_CHUNK_FLAG_CORRUPTED`; a producer
    /// may set either, so both are read.
    pub fn is_corrupted(&self) -> bool {
        self.flags & crate::ffi::spa_flags::SPA_META_HEADER_FLAG_CORRUPTED != 0
    }

    /// Buffer carries media-neutral filler rather than real content.
    pub fn has_gap(&self) -> bool {
        self.flags & crate::ffi::spa_flags::SPA_META_HEADER_FLAG_GAP != 0
    }
}

/// Crop region from SPA_META_VideoCrop.
#[derive(Debug, Clone)]
pub struct CropRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Damage rectangle from SPA_META_VideoDamage.
#[derive(Debug, Clone)]
pub struct DamageRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Cursor metadata from SPA_META_Cursor.
#[derive(Debug, Clone)]
pub struct CursorMeta {
    /// Cursor ID. 0 is SPA's invalid id, "no new cursor data", and comes
    /// through as written with every other field zero. Mutter, KWin and the
    /// COSMIC portal write it when the pointer isn't on the stream; what it
    /// means for another producer is the consumer's call.
    pub id: u32,
    /// Position on screen, in the coordinates of the picture as the producer declares it,
    /// like the buffer's damage ([`BufferMeta::damage`]).
    pub position: (i32, i32),
    /// Hotspot offset within the cursor bitmap
    pub hotspot: (i32, i32),
    /// Raw offset to bitmap data within the SPA cursor struct.
    /// 0 = no bitmap, >= sizeof(spa_meta_cursor) = bitmap follows.
    /// Prefer [`CursorMeta::bitmap`] for the decoded pixels.
    pub bitmap_offset: u32,
    /// Decoded cursor bitmap, when the compositor attached one.
    ///
    /// Compositors send the cursor image only on a cursor change (most frames
    /// carry position-only updates), so this is usually `None`.
    pub bitmap: Option<CursorBitmap>,
}

/// A cursor image attached to SPA_META_Cursor.
///
/// A bitmap the producer marks as having no image data (SPA's data offset 0,
/// "invisible") comes through with zero size and no pixels. One with SPA's
/// invalid format 0, "no new bitmap information", doesn't come through.
#[derive(Debug, Clone)]
pub struct CursorBitmap {
    /// Raw SPA video format id of the pixels (e.g. BGRA).
    pub format: u32,
    /// Bitmap width in pixels.
    pub width: u32,
    /// Bitmap height in pixels.
    pub height: u32,
    /// Row stride in bytes (signed; negative means bottom-up).
    pub stride: i32,
    /// Pixel bytes, `height * stride.abs()` long, copied out of the buffer.
    pub pixels: Vec<u8>,
}

/// A buffer whose metadata blocks can be looked up: pipewire-rs's [`Buffer`], and the stream's own
/// buffer type, which a frame can keep past the callback.
pub trait MetaSource {
    /// The metadata block of type `T`, if the producer attached one.
    fn find_meta<T: Metadata>(&self) -> Option<&T>;
}

impl MetaSource for Buffer<'_> {
    fn find_meta<T: Metadata>(&self) -> Option<&T> {
        Buffer::find_meta::<T>(self)
    }
}

/// Extract all metadata from a PipeWire buffer's SPA metadata array.
///
/// Uses the safe libspa 0.10 metadata wrappers; the borrowed metadata is
/// copied into owned [`BufferMeta`] fields so the result outlives the buffer.
pub fn extract_buffer_meta(buffer: &impl MetaSource) -> BufferMeta {
    let mut meta = BufferMeta::default();

    if let Some(header) = buffer.find_meta::<MetaHeader>() {
        let flags = header.flags().bits();
        trace!(
            "SPA_META_Header: pts={}, dts_offset={}, seq={}, flags={:#x}",
            header.pts(),
            header.dts_offset(),
            header.seq(),
            flags
        );
        meta.header = Some(HeaderMeta {
            pts: header.pts(),
            dts_offset: header.dts_offset(),
            seq: header.seq(),
            flags,
        });
    }

    if let Some(transform) = buffer.find_meta::<MetaVideoTransform>() {
        let value = transform.transform().as_raw();
        debug!("SPA_META_VideoTransform: value={}", value);
        meta.transform = Some(value);
    }

    if let Some(crop) = buffer.find_meta::<MetaVideoCrop>() {
        let region = crop.meta_region();
        let position = region.position();
        let size = region.size();
        trace!(
            "SPA_META_VideoCrop: {}x{} at ({},{})",
            size.width, size.height, position.x, position.y
        );
        meta.crop = Some(CropRegion {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        });
    }

    if let Some(damage) = buffer.find_meta::<MetaVideoDamage>() {
        // The iterator handles validity and the zero-size terminator internally.
        meta.damage = damage
            .iter()
            .map(|region| {
                let position = region.position();
                let size = region.size();
                DamageRect {
                    x: position.x,
                    y: position.y,
                    width: size.width,
                    height: size.height,
                }
            })
            .collect();
        if !meta.damage.is_empty() {
            trace!("SPA_META_VideoDamage: {} regions", meta.damage.len());
        }
    }

    if let Some(cursor) = buffer.find_meta::<MetaCursor>() {
        // id 0 is SPA's "no new cursor data". It goes on as written rather than being
        // dropped, which hid it from consumers: Mutter, KWin and the COSMIC portal write
        // it, and nothing else, when the pointer isn't on the stream.
        if cursor.id() == 0 {
            trace!("SPA_META_Cursor: id=0 (no new cursor data)");
            meta.cursor = Some(CursorMeta {
                id: 0,
                position: (0, 0),
                hotspot: (0, 0),
                bitmap_offset: 0,
                bitmap: None,
            });
        } else {
            let position = cursor.position();
            let hotspot = cursor.hotspot();
            // SPA: A bitmap with format 0 carries no new bitmap information, and one with
            // data offset 0 has "no image data (invisible)". The latter goes on as an
            // empty bitmap, since no bitmap at all means "shape unchanged".
            let bitmap = cursor.bitmap().filter(|bitmap| bitmap.is_valid()).and_then(|bitmap| {
                if bitmap.offset() == 0 {
                    return Some(CursorBitmap {
                        format: bitmap.format().as_raw(),
                        width: 0,
                        height: 0,
                        stride: 0,
                        pixels: Vec::new(),
                    });
                }
                bitmap.bitmap_data().map(|pixels| {
                    let size = bitmap.size();
                    CursorBitmap {
                        format: bitmap.format().as_raw(),
                        width: size.width,
                        height: size.height,
                        stride: bitmap.stride(),
                        pixels: pixels.to_vec(),
                    }
                })
            });
            trace!(
                "SPA_META_Cursor: id={}, pos=({},{}), hotspot=({},{}), bitmap_offset={}, bitmap={}",
                cursor.id(),
                position.x,
                position.y,
                hotspot.x,
                hotspot.y,
                cursor.bitmap_offset(),
                bitmap.is_some()
            );
            meta.cursor = Some(CursorMeta {
                id: cursor.id(),
                position: (position.x, position.y),
                hotspot: (hotspot.x, hotspot.y),
                bitmap_offset: cursor.bitmap_offset(),
                bitmap,
            });
        }
    }

    meta
}

/// Most damage rectangles requested per buffer. Mutter reports up to 32 before
/// collapsing to one bounding box, KWin up to 16; requesting a range up to this
/// lets each producer use its own limit (see `request_buffer_metadata`).
pub const MAX_DAMAGE_REGIONS: usize = 32;

#[cfg(test)]
mod claim_tests {
    use super::*;

    fn meta(transform: Option<u32>, chunk_stride: i32) -> BufferMeta {
        BufferMeta {
            transform,
            chunk_stride,
            ..BufferMeta::default()
        }
    }

    #[test]
    fn transform_metadata_is_a_declared_layout() {
        for transform in FrameTransform::ALL {
            assert_eq!(
                meta(Some(transform.wl_code()), 7680).claim(),
                OrientationClaim::Declared(transform)
            );
        }
    }

    #[test]
    fn a_transform_of_zero_is_a_statement_and_its_absence_is_not() {
        assert_eq!(
            meta(Some(0), 7680).claim(),
            OrientationClaim::Declared(FrameTransform::Upright)
        );
        assert_eq!(meta(None, 7680).claim(), OrientationClaim::Unknown);
        assert_eq!(BufferMeta::default().claim(), OrientationClaim::Unknown);
    }

    #[test]
    fn a_negative_stride_without_a_transform_declares_bottom_up_rows() {
        assert_eq!(
            meta(None, -7680).claim(),
            OrientationClaim::Declared(FrameTransform::VerticalFlip)
        );
    }

    #[test]
    fn a_negative_stride_flips_after_the_stated_transform_for_all_sixteen() {
        use FrameTransform::{
            Mirrored, MirroredTurned90, MirroredTurned270, Turned90, Turned180, Turned270, Upright, VerticalFlip,
        };
        // Each transform followed by a flip top to bottom, worked out by hand: A half turn
        // then a flip is a mirror, a mirror then a flip is a half turn, and so on.
        let flipped_after = [
            (Upright, VerticalFlip),
            (Turned90, MirroredTurned90),
            (Turned180, Mirrored),
            (Turned270, MirroredTurned270),
            (Mirrored, Turned180),
            (MirroredTurned90, Turned90),
            (VerticalFlip, Upright),
            (MirroredTurned270, Turned270),
        ];
        for (stated, bottom_up) in flipped_after {
            assert_eq!(
                meta(Some(stated.wl_code()), 7680).claim(),
                OrientationClaim::Declared(stated),
                "{stated:?} with a positive stride"
            );
            assert_eq!(
                meta(Some(stated.wl_code()), -7680).claim(),
                OrientationClaim::Declared(bottom_up),
                "{stated:?} with a negative stride"
            );
        }
    }

    #[test]
    fn a_transform_value_out_of_range_states_nothing() {
        assert_eq!(meta(Some(8), 7680).claim(), OrientationClaim::Unknown);
        assert_eq!(meta(Some(u32::MAX), -7680).claim(), OrientationClaim::Unknown);
    }
}
