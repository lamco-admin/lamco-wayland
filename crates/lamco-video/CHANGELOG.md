# Changelog

All notable changes to lamco-video will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.7.1] - 2026-12-16

### Changed
- Requires lamco-pipewire 0.11.2. Its `convert_format` honors strides for NV12 and I420, and
  `BitmapConverter` passes it a 64-byte-aligned destination stride, so with 0.11.1 or earlier the
  rows of an NV12 or I420 frame came out misplaced whenever that wasn't `width * 4`.

### Fixed
- **`BitmapConverter`, `BufferPool` and `DamageTracker` are `Send` without `unsafe impl Send`.**
  Every field already is, so the compiler derives it and a field that isn't breaks the build.
  The requirements say Rust 1.95, not 1.77. The performance figures are described as design
  targets, since the crate has no benchmarks, and the SIMD claim is gone because the conversions
  are scalar.

## [0.7.0] - 2026-12-06

### Changed
- Breaking: Requires lamco-pipewire 0.11. This crate's own API is unchanged, but it takes
  lamco-pipewire's `VideoFrame`, so it moves to the new lamco-pipewire line with it. 0.6.x stays
  on lamco-pipewire 0.10.

## [0.6.2] - 2026-11-25

### Changed
- `parking_lot` 0.13, whose locks are faster under contention.
- The minimum Rust version is 1.95, which `parking_lot` 0.13 requires. 0.6.1 is the last release
  that builds on Rust 1.89.

## [0.6.1] - 2026-11-21

### Fixed
- `BitmapConverter` no longer drops a frame that changed. It skipped a frame whose hash
  matched the last one, and the hash read only every 64th byte, so a change confined to the
  bytes in between (about 94 percent of one-pixel changes)
  produced an empty update and the client kept the old picture. The hash now covers every
  byte: any one changed 32-bit pixel always changes it, and a wider change goes unseen only by
  a chance of about one in 2^64. It costs about 0.4 ms for a 1920x1080 frame, about what
  copying the frame costs.

## [0.6.0] - 2026-11-19

### Changed
- Requires lamco-pipewire 0.10. lamco-video's API takes lamco-pipewire's `VideoFrame`, so the
  new lamco-pipewire line is a new lamco-video line too. No other change.

## [0.5.0] - 2026-11-16

### Changed
- Requires lamco-pipewire 0.9. lamco-video's API takes lamco-pipewire's `VideoFrame`, so the
  new lamco-pipewire line is a new lamco-video line too.

### Fixed
- `BitmapConverter` reuses its output buffer. Its pool never handed back a buffer it had
  been given, so every converted frame allocated and zero-filled a new frame-sized buffer
  while the pool kept up to eight old ones it would never use: 32.8 MB at 1280x800 and
  66.4 MB at 1920x1080. A conversion now takes the buffer the last one released, so one
  buffer serves every frame.

## [0.4.1] - 2026-10-24

### Changed
- The license files name Lamco Development LLC and 2026. They said
  "Copyright 2025 Greg Lamberson".

No source change.

## [0.4.0] - 2026-09-30

### Changed
- **Breaking:** requires `lamco-pipewire` 0.8 (was 0.7). `lamco-pipewire` is a
  public dependency: its frame types appear in this crate's API, so a consumer
  moves to 0.8 in lockstep or resolves two type-incompatible copies. See
  lamco-pipewire's changelog for the 0.8.0 changes, notably the new
  `RawFrameData::monitor_index` and `BufferMeta::cursor_only_update` fields and
  the fixes for KWin cursor-only buffers and damage and cursor metadata sizing.
- No source change in this crate.

## [0.3.1] - 2026-09-11

### Changed
- No functional changes. Widens the `lamco-pipewire` dependency requirement
  from `^0.6.0` to `^0.7.0` (0.6.14 → 0.7.0's virtual microphone source
  addition), so a consumer that has already picked up `lamco-pipewire` 0.7.0
  directly doesn't end up resolving a second, semver-incompatible copy of it
  through `lamco-video`'s stale floor.

## [0.1.10] - 2026-06-14

### Changed
- No functional changes. Released alongside lamco-pipewire 0.4.5; suppresses a
  clippy `nonminimal_bool` false positive on the `is_x86_feature_detected!` macro
  in SIMD support detection so the workspace lint gate stays clean.

## [0.1.6] - 2026-03-26

### Changed
- Updated for lamco-pipewire 0.4.0 FrameBuffer API
- Converter uses `frame.data()` accessor instead of direct field access
- Requires lamco-pipewire >= 0.4.0

## [0.1.5] - 2026-03-15

### Changed
- Bump to Rust edition 2024, minimum supported Rust version 1.85
- Minor clippy fixes for edition 2024 compatibility

## [0.1.4] - 2026-03-04

### Changed
- Updated dependency: lamco-pipewire 0.2.0 → 0.3.0

## [0.1.3] - 2026-02-26

### Changed
- Updated dependency: lamco-pipewire 0.1.3 → 0.2.0

## [0.1.2] - 2025-12-23

### Changed
- Updated dependency: lamco-pipewire 0.1.2 → 0.1.3

## [0.1.1] - 2025-12-17

### Fixed

- Added `#![cfg_attr(docsrs, feature(doc_cfg))]` for proper docs.rs conditional documentation
- Converted to workspace package inheritance (edition, rust-version, license, homepage, repository, authors)

### Added

- Added CHANGELOG.md

### Note

- docs.rs builds will fail for this crate because it depends on lamco-pipewire which requires `libpipewire-0.3` system library not available in the docs.rs build environment. This is expected and unavoidable.

## [0.1.0] - 2025-12-15

### Added

- Initial release on crates.io
- **`FrameProcessor`** - Video frame processing pipeline
  - Frame rate limiting with configurable target FPS
  - Age-based frame dropping
  - Queue depth management
  - Adaptive quality support
- **`ProcessorConfig`** - Processor configuration
  - Target FPS, queue depth, damage threshold
  - Metrics collection toggle
- **`BitmapConverter`** - RDP bitmap conversion
  - PipeWire frame to RDP bitmap format
  - Multiple output formats (BgrX32, Bgr24, Rgb16, Rgb15)
  - Buffer pooling for memory efficiency
- **`BitmapUpdate`** - RDP-ready output
  - Rectangle-based updates
  - Damage region optimization
- **`FrameDispatcher`** - Multi-stream coordination
  - Priority-based dispatch
  - Backpressure handling with high/low water marks
  - Load balancing across streams
- **`DispatcherConfig`** - Dispatcher configuration
  - Channel size, priority dispatch, max frame age
  - Backpressure thresholds
- Typed error handling with `ConversionError`, `ProcessingError`, `DispatchError`
- Statistics collection for monitoring

### Platform Support

- Linux only (requires lamco-pipewire)

[Unreleased]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-video-v0.1.3...HEAD
[0.1.3]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-video-v0.1.2...lamco-video-v0.1.3
[0.1.2]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-video-v0.1.1...lamco-video-v0.1.2
[0.1.1]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-video-v0.1.0...lamco-video-v0.1.1
[0.1.0]: https://github.com/lamco-admin/lamco-wayland/releases/tag/lamco-video-v0.1.0
