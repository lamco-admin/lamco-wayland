//! Which way up a captured frame is.
//!
//! A screen capture source often knows something about the rows it hands over
//! that nothing downstream can work out from the pixels alone: Transform
//! metadata, a negative stride, a y-inverted flag. This crate gives that
//! knowledge one vocabulary, so that the code that captures a frame and the
//! code that turns it upright mean the same thing by "flipped", and it does
//! the arithmetic for the eight orientations a rectangular picture can be in.
//!
//! It touches no pixels and depends on nothing.
//!
//! # The eight transforms
//!
//! [`FrameTransform`] has one variant for each value of the Wayland
//! `wl_output.transform` enum, which PipeWire's `SPA_META_VideoTransform`
//! numbers the same way:
//!
//! | Value | `wl_output` name | Variant | What it does to a picture |
//! |------:|------------------|---------|---------------------------|
//! | 0 | `normal` | [`Upright`](FrameTransform::Upright) | Nothing |
//! | 1 | `90` | [`Turned90`](FrameTransform::Turned90) | A quarter turn counter-clockwise |
//! | 2 | `180` | [`Turned180`](FrameTransform::Turned180) | A half turn |
//! | 3 | `270` | [`Turned270`](FrameTransform::Turned270) | Three quarter turns counter-clockwise |
//! | 4 | `flipped` | [`Mirrored`](FrameTransform::Mirrored) | A mirror left to right |
//! | 5 | `flipped_90` | [`MirroredTurned90`](FrameTransform::MirroredTurned90) | A mirror, then a quarter turn |
//! | 6 | `flipped_180` | [`VerticalFlip`](FrameTransform::VerticalFlip) | A mirror, then a half turn, which flips it top to bottom |
//! | 7 | `flipped_270` | [`MirroredTurned270`](FrameTransform::MirroredTurned270) | A mirror, then three quarter turns |
//!
//! A mirrored value mirrors first and turns second, and every turn is
//! counter-clockwise, as both protocols define them.
//! [`from_wl_code`](FrameTransform::from_wl_code) and
//! [`wl_code`](FrameTransform::wl_code) convert to and from the numbers;
//! [`then`](FrameTransform::then) and [`inverse`](FrameTransform::inverse)
//! compose and undo transforms; [`map_rect`](FrameTransform::map_rect) and
//! [`map_point`](FrameTransform::map_point) move rectangles and points, such
//! as damage and pointer positions, through them.
//!
//! # Damage and pointer positions
//!
//! A producer's damage rectangles and pointer positions are in the
//! coordinates of the picture as the producer declares it. The transform it
//! declares moves them along with the pixels; a correction found by checking
//! the pixels, or set by hand, moves the pixels alone. A producer that
//! declares nothing but delivers its rows the other way up still reports its
//! damage in the picture it declares, so only the declared part of a
//! correction applies to rectangles and points.
//!
//! # Claims
//!
//! An [`OrientationClaim`] is what's said about the layout of a frame's rows
//! before anyone has looked at the pixels, and it holds the transform that was
//! stated. A stated transform is the one that was applied to the upright
//! picture to give the buffer, as `SPA_META_VideoTransform` documents it, with
//! rotations counter-clockwise as `wl_output` defines them; the correction that
//! makes the picture upright is its [`inverse`](FrameTransform::inverse).
//!
//! - [`Declared`](OrientationClaim::Declared): The producer states the layout
//!   itself, in transform metadata, a negative stride or a y-inverted flag.
//! - [`Known`](OrientationClaim::Known): The producer states nothing, but
//!   what it does is known, either from the compositor and its version or
//!   from a calibration; its [`KnownBasis`] can be nothing else.
//! - [`Unknown`](OrientationClaim::Unknown): Nothing says. That isn't a claim
//!   of upright, since some producers send bottom-up rows with no metadata
//!   and a positive stride.
//!
//! # Bases
//!
//! A [`Basis`] names what a statement about a frame's orientation rests on.
//! A claim rests on [`Declared`](Basis::Declared),
//! [`Capability`](Basis::Capability), [`Calibrated`](Basis::Calibrated) or,
//! for an unknown claim, [`Unjudged`](Basis::Unjudged). The other three,
//! [`Setting`](Basis::Setting), [`Remembered`](Basis::Remembered) and
//! [`Verified`](Basis::Verified), are for the decision a consumer makes after
//! the claim, so that one set of names can say why a frame was shown the way
//! it was, from the producer's statement to the picture on the screen.
//!
//! # Example
//!
//! A producer sends transform metadata 6 (`flipped_180`) with a 1920 by 1080
//! buffer: Its rows run bottom-up.
//!
//! ```
//! use lamco_frame_orientation::{Basis, FrameTransform, OrientationClaim, PictureRect};
//!
//! let stated = FrameTransform::from_wl_code(6).expect("one of the eight values");
//! assert_eq!(stated, FrameTransform::VerticalFlip);
//! let claim = OrientationClaim::Declared(stated);
//! assert_eq!(claim.basis(), Basis::Declared);
//!
//! // A flip is its own inverse, so applying it and undoing it give the same picture.
//! assert_eq!(stated.inverse(), stated);
//! assert_eq!(stated.output_extent(1920, 1080), (1920, 1080));
//!
//! // A strip along the top of the picture ends up along the bottom.
//! let top_strip = PictureRect { x: 0, y: 0, width: 1920, height: 40 };
//! assert_eq!(
//!     stated.map_rect(top_strip, 1920, 1080),
//!     PictureRect { x: 0, y: 1040, width: 1920, height: 40 },
//! );
//!
//! // Two flips make nothing, and a half turn followed by a flip is a mirror.
//! assert_eq!(stated.then(stated), FrameTransform::Upright);
//! assert_eq!(FrameTransform::Turned180.then(stated), FrameTransform::Mirrored);
//!
//! // A buffer declared as turned a quarter counter-clockwise is turned back by three.
//! assert_eq!(FrameTransform::Turned90.inverse(), FrameTransform::Turned270);
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod claim;
mod geometry;
mod transform;

pub use claim::{Basis, KnownBasis, OrientationClaim};
pub use geometry::{PicturePoint, PictureRect};
pub use transform::FrameTransform;
