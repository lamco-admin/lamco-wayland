# Changelog

All notable changes to lamco-frame-orientation will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-06

### Added
- `FrameTransform`, the eight orientations of a picture with the values `wl_output.transform` and
  `SPA_META_VideoTransform` give them, and their arithmetic: `then` and `inverse`,
  `with_vertical_flip` for a y-inverted buffer, `output_extent`, and `map_rect` and `map_point` to
  move rectangles and points, such as damage and pointer positions, from one orientation to
  another. `from_wl_code` and `wl_code` convert to and from the numbers, and `config_name` and
  `from_config_name` to and from short names for settings, each of which reads exactly like the
  value a producer declares (`flipped-270` is a mirror and then three quarter turns). `none` is
  written for the identity, and `normal`, the protocol's name for it, is read as well.
- `OrientationClaim`, what's said about the layout of a frame's rows before anyone has looked at the
  pixels: `Declared` by the producer, `Known` from the compositor's capability or a calibration, or
  `Unknown`, which isn't a claim of upright. A stated transform is the one that was applied to the
  buffer, as `SPA_META_VideoTransform` documents it, so the correction is its inverse. A
  producer's damage and pointer positions follow only the declared part of a correction.
- `Basis`, the names for what a claim or a later decision about a frame's orientation rests on, and
  `KnownBasis`, the two a `Known` claim can rest on (capability or calibration), so that a `Known`
  claim on any other basis doesn't compile.
- `PictureRect`, with `clipped_to_picture` for damage that hangs over an edge, and `PicturePoint`.
