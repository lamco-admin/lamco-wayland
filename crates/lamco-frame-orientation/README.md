# lamco-frame-orientation

Which way up a captured frame is: The eight `wl_output` transforms, what a capture source claims
about its rows, and the arithmetic that moves rectangles and points between orientations.

[![Crates.io](https://img.shields.io/crates/v/lamco-frame-orientation.svg)](https://crates.io/crates/lamco-frame-orientation)
[![Documentation](https://docs.rs/lamco-frame-orientation/badge.svg)](https://docs.rs/lamco-frame-orientation)
[![License](https://img.shields.io/crates/l/lamco-frame-orientation.svg)](LICENSE-MIT)

**[Website](https://lamco.ai/open-source/lamco-wayland/)** · **[Documentation](https://docs.rs/lamco-frame-orientation)** · **[Source](https://github.com/lamco-admin/lamco-wayland)**

## Overview

A screen capture source often knows something about the rows it hands over that nothing downstream
can work out from the pixels alone: Transform metadata, a negative stride, a y-inverted flag. This
crate gives that knowledge one vocabulary, so that the code that captures a frame and the code that
turns it upright mean the same thing by "flipped".

It does the arithmetic for the eight orientations a rectangular picture can be in: Composing them,
undoing them, and moving rectangles and points, such as damage and pointer positions, from one
orientation to another.

A producer's damage rectangles and pointer positions are in the coordinates of the picture as the
producer declares it. The transform it declares moves them along with the pixels; a correction
found by checking the pixels, or set by hand, moves the pixels alone. So only the declared part of
a correction applies to rectangles and points.
Every transform is worked out from one mirror and up to three quarter turns, and the tests check
each result against a picture whose pixels are all different, so no table is written out by hand.

It touches no pixels, has no dependencies and no `unsafe` code, and builds on any platform.

## Features

- **`FrameTransform`**: The eight orientations, numbered as Wayland's `wl_output.transform` and
  PipeWire's `SPA_META_VideoTransform` number them, with `then`, `inverse`, `output_extent`,
  `map_rect` and `map_point`, and short names for settings (`none`, `90`, ..., `flipped-270`) that
  read exactly like the value a producer declares
- **`OrientationClaim`**: What's said about a frame's rows before anyone has looked at the pixels:
  Declared by the producer, known from the compositor or a calibration, or unknown
- **`Basis`**: The names for what a claim, or a later decision, rests on
- **`PictureRect` and `PicturePoint`**: Damage rectangles and pointer positions, with clipping of
  reported damage to the picture

## The eight transforms

| Value | `wl_output` name | Variant | What it does to a picture |
|------:|------------------|---------|---------------------------|
| 0 | `normal` | `Upright` | Nothing |
| 1 | `90` | `Turned90` | A quarter turn counter-clockwise |
| 2 | `180` | `Turned180` | A half turn |
| 3 | `270` | `Turned270` | Three quarter turns counter-clockwise |
| 4 | `flipped` | `Mirrored` | A mirror left to right |
| 5 | `flipped_90` | `MirroredTurned90` | A mirror, then a quarter turn |
| 6 | `flipped_180` | `VerticalFlip` | A mirror, then a half turn, which flips it top to bottom |
| 7 | `flipped_270` | `MirroredTurned270` | A mirror, then three quarter turns |

A mirrored value mirrors first and turns second, and every turn is counter-clockwise, as both
protocols define them. Rows stored bottom-up are in the `VerticalFlip` layout.

## Claims and bases

A claim holds the transform that was stated: The one that was applied to the upright picture to
give the buffer, as `SPA_META_VideoTransform` documents it, with rotations counter-clockwise as
`wl_output` defines them. The correction that makes the picture upright is its `inverse()`.

| Claim | Meaning | Basis |
|-------|---------|-------|
| `Declared(t)` | The producer states it itself | `Declared` |
| `Known { transform, basis }` | The producer states nothing, but what it does is known | `Capability` or `Calibrated`, the two values of `KnownBasis` |
| `Unknown` | Nothing says, which isn't a claim of upright | `Unjudged` |

`Basis` has three more names, `Setting`, `Remembered` and `Verified`, for the decision a consumer
makes after the claim, so that one set of names can say why a frame was shown the way it was.

## Quick Start

A producer sends transform metadata 6 (`flipped_180`) with a 1920 by 1080 buffer: Its rows run
bottom-up.

```rust
use lamco_frame_orientation::{Basis, FrameTransform, OrientationClaim, PictureRect};

let stated = FrameTransform::from_wl_code(6).expect("one of the eight values");
assert_eq!(stated, FrameTransform::VerticalFlip);
let claim = OrientationClaim::Declared(stated);
assert_eq!(claim.basis(), Basis::Declared);

// A flip is its own inverse, so applying it and undoing it give the same picture.
assert_eq!(stated.inverse(), stated);
assert_eq!(stated.output_extent(1920, 1080), (1920, 1080));

// A strip along the top of the picture ends up along the bottom.
let top_strip = PictureRect { x: 0, y: 0, width: 1920, height: 40 };
assert_eq!(
    stated.map_rect(top_strip, 1920, 1080),
    PictureRect { x: 0, y: 1040, width: 1920, height: 40 },
);

// Two flips make nothing, and a half turn followed by a flip is a mirror.
assert_eq!(stated.then(stated), FrameTransform::Upright);
assert_eq!(FrameTransform::Turned180.then(stated), FrameTransform::Mirrored);

// A buffer declared as turned a quarter counter-clockwise is turned back by three.
assert_eq!(FrameTransform::Turned90.inverse(), FrameTransform::Turned270);
```

The same steps, printed, are in `examples/bottom_up_buffer.rs`:
`cargo run -p lamco-frame-orientation --example bottom_up_buffer`.

## Installation

```toml
[dependencies]
lamco-frame-orientation = "0.1"
```

The crate has no features.

## Used by

- [`lamco-pipewire`](https://crates.io/crates/lamco-pipewire) gives each captured frame's claim
  (`VideoFrame::claim()`) and can write a frame's rows in reverse order as it copies them out of
  PipeWire's buffer. It re-exports `Basis`, `FrameTransform` and `OrientationClaim`.
- [`lamco-wayland`](https://crates.io/crates/lamco-wayland) re-exports the whole crate as
  `lamco_wayland::frame_orientation`.

## About

Developed by [Lamco Development LLC](https://lamco.ai/open-source/lamco-wayland/). Part of the
lamco-wayland ecosystem for building Wayland-native applications in Rust.

## Requirements

- **Rust 1.89+** (edition 2024)

## Related Crates

- [`lamco-pipewire`](https://crates.io/crates/lamco-pipewire) - PipeWire screen capture
- [`lamco-portal`](https://crates.io/crates/lamco-portal) - XDG Desktop Portal integration
- [`lamco-video`](https://crates.io/crates/lamco-video) - Video frame processing
- [`lamco-wayland`](https://crates.io/crates/lamco-wayland) - All of the above in one crate

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the
work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any
additional terms or conditions.
