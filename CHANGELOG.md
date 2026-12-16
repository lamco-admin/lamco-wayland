# Changelog

All notable changes to the lamco-wayland workspace will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.15.0] - 2026-12-16

A consumer that reads a captured frame's DMA-BUF in place can now also let the compositor and the GPU
order their work with PipeWire explicit sync, instead of relying on the DMA-BUF's implicit fences. It is
off unless the consumer turns it on. Breaking for code that builds `StreamConfig` with a struct literal.

### Added
- **lamco-pipewire 0.13.0:** `StreamConfig::explicit_sync` (default `false`). With `dmabuf_passthrough` and
  `hold_buffers`, the stream asks the producer for explicit sync: a Buffers parameter that requires the
  sync timeline is offered ahead of a plain one, together with the `SPA_META_SyncTimeline` metadata. A
  compositor that has it, such as Mutter 50 and KWin 6.8 on PipeWire 1.2 or newer, answers with the
  timeline's two DRM syncobj file descriptors in each buffer. The stream waits for the compositor's acquire
  point before it sends a frame, and signals the release point when the frame's hold is dropped, so the
  consumer reads a buffer the compositor has finished drawing and the compositor doesn't reuse one the
  consumer still reads. It is only asked for while GPU buffers are on.
- **lamco-pipewire 0.13.0:** A runtime check per stream. The acquire wait is 250 ms, or the number of
  milliseconds in `LAMCO_PIPEWIRE_ACQUIRE_TIMEOUT_MS`. Three failed waits in a row turn explicit sync off for
  that stream and renegotiate without it, so a producer that advertises explicit sync without making it
  work, as some NVIDIA setups do, falls back to implicit sync with plain buffers. The wait statistics are
  logged every 300 frames.
- **lamco-pipewire 0.13.0:** A small DRM syncobj wrapper (import, timeline wait, timeline signal) that opens
  the first render node with timeline support. It is internal.

### Changed
- **lamco-pipewire 0.13.0:** A frame sent with explicit sync releases its buffer through the release point
  when its hold is dropped, where a frame without it is requeued as before.
- **lamco-video 0.9.0:** Requires lamco-pipewire 0.13.0. Its public API carries `lamco_pipewire::VideoFrame`,
  so a new lamco-pipewire line makes this a new line too. No code of its own changed.
- **lamco-wayland 0.15.0:** Requires lamco-pipewire 0.13.0 and lamco-video 0.9.0, and re-exports both.

### Tested
- Explicit sync, with the DMA-BUF lane and PipeWire 1.6, on Mutter 50.1 with an NVIDIA RTX 4060 and on KWin
  6.8.4 with the same card and with an Intel GPU under Mesa: buffers carry the sync blocks, the picture is
  right, forced failures fall back to plain buffers, and two output mode changes renegotiate with explicit
  sync each time. Mutter 50.1 aborts inside Mesa when an Intel virtual function is its render GPU, also at
  login with no capture running, so that combination can't be tested through this crate.

## [0.14.0] - 2026-12-16

A consumer that reads a captured frame's DMA-BUF in place, such as a hardware encoder, can now do so
safely: the stream keeps the PipeWire buffer until the frame is dropped, and offers the layouts the
consumer imports. Breaking for code that builds `StreamConfig`, `DmaBufDescriptor` or `RawFrameData`
with a struct literal or matches `PipeWireThreadCommand` exhaustively.

### Added
- **lamco-pipewire 0.12.0:** `StreamConfig::hold_buffers`. With `dmabuf_passthrough`, the stream keeps each
  DMA-BUF's PipeWire buffer out of the compositor's hands until the frame is dropped, instead of requeueing
  it as soon as the frame is sent. At most `HELD_BUFFERS_MAX` (two) buffers are kept; when all are in use the
  frame is skipped, which makes the compositor wait for the consumer. Dropping a frame records its buffer as
  released and the PipeWire thread requeues it on its next pass, because only that thread may; a buffer
  PipeWire is destroying is forgotten first and never requeued.
- **lamco-pipewire 0.12.0:** `StreamConfig::dmabuf_modifiers` and `stream::linear_modifiers()`. The DMA-BUF
  layouts a stream offers, linear only by default. A producer that offers no linear layout, such as mutter
  on NVIDIA, needs the layouts the consumer's importer takes.
- **lamco-pipewire 0.12.0:** `PipeWireThreadCommand::SetDmabufLane`, `PipeWireThreadManager::set_dmabuf_lane`
  and `DmabufSwitch` turn passthrough on or off for a running stream and offer its layouts again
  (`update_params`), so the producer renegotiates on the same stream.
- **lamco-pipewire 0.12.0:** `DmaBufDescriptor::device` (the `dev_t` of the buffer's device) and
  `DmaBufDescriptor::hold` (what keeps the buffer alive), and `RawFrameData::dmabuf`, which carries a GPU
  buffer from an in-process capture to the consumer as `FrameBuffer::DmaBuf`.
- **lamco-pipewire 0.12.0:** `meta::MetaSource`, implemented for pipewire-rs's `Buffer` and for the stream's own
  buffer type, which a frame can keep past the callback.

### Changed
- **lamco-pipewire 0.12.0:** `meta::extract_buffer_meta` takes any `MetaSource`, so existing callers that pass a
  `pipewire::buffer::Buffer` compile unchanged.
- **lamco-video 0.8.0:** Requires lamco-pipewire 0.12.0. Its public API carries `lamco_pipewire::VideoFrame`,
  so the changed frame types make this a breaking release. No code of its own changed.
- **lamco-wayland 0.14.0:** Requires lamco-pipewire 0.12.0 and lamco-video 0.8.0, and re-exports both.

## [0.13.2] - 2026-12-16

### Added
- **lamco-portal 0.6.2:** `PortalSessionHandle::close_session` closes the portal session over D-Bus
  and waits for the answer.

### Changed
- **lamco-video 0.7.1:** Requires lamco-pipewire 0.11.2, so `BitmapConverter` places the rows of an
  NV12 or I420 frame correctly. The metacrate requires lamco-pipewire 0.11.2, lamco-portal 0.6.2 and
  lamco-video 0.7.1.

### Fixed
- **lamco-wayland 0.13.2:** The two crate-level examples are compiled doctests against the real API. They
  called `pipewire_fd()` on the tuple `create_session` returns and builder methods that don't exist.
  The README example is corrected the same way, and the documentation no longer says "Tested on"
  GNOME, KDE Plasma and Sway, since no test in the repository runs against a compositor.
- **lamco-pipewire 0.11.2, lamco-video 0.7.1:** The documentation says Rust 1.95, not 1.77, passes the
  portal's file descriptor to `connect` as an `OwnedFd`, and calls the performance figures design targets.
  `BitmapConverter`, `BufferPool` and `DamageTracker` lost their unneeded `unsafe impl Send`.
- **lamco-portal 0.6.2:** `PortalSessionHandle::close` sends `Close` to the portal from a task on the current
  Tokio runtime instead of only dropping the handle, and `PortalManager::cleanup` closes the sessions
  the manager created. Both did nothing before, against their documentation.
- **lamco-pipewire 0.11.2:** `supported_formats()` returns the four formats a stream offers (`BGRx`, `BGRA`,
  `RGBx`, `RGBA`), not the nine it listed before.
- **lamco-pipewire 0.11.2:** `convert_format` honors the source and destination strides for NV12 and I420.
  `BitmapConverter` in `lamco-video` passes a 64-byte-aligned destination stride, and the rows of an
  NV12 or I420 frame came out misplaced whenever that wasn't `width * 4`.
- **lamco-pipewire 0.11.2:** `convert_format` returns `FormatConversionFailed` when the source or destination is
  shorter than the picture. A same-format conversion into a short destination panicked.

## [0.13.1] - 2026-12-15

### Added
- **lamco-pipewire 0.11.1:** A frame from a direct channel can carry the compositor's presentation
  time (`RawFrameData::presentation_time`) and the pointer (`RawFrameData::cursor` and
  `cursor_only`). `nix` is now built with its `time` feature.

### Fixed
- **lamco-pipewire 0.11.1:** A direct frame's `pts` is the source's presentation time, or the frame's
  arrival on `CLOCK_MONOTONIC` when the source gives none. The adapter made it up as the frame count
  times 33.3 ms.
- **lamco-portal 0.6.1:** `write_selection_data` sends clipboard data larger than the pipe holds. GNOME's
  pipe is non-blocking, so the write failed with `EAGAIN` once it was full.
- **lamco-portal 0.6.1:** The restore token is no longer written to the debug log. It's a persistent grant
  to capture the screen without asking, so only its length is logged now.

## [0.13.0] - 2026-12-08

### Added
- **lamco-portal 0.6.0:** `SourceType::from_portal` reads the type `ashpd` reports for a stream,
  for code that starts its own portal session.

### Changed
- **Breaking: lamco-portal 0.6.0.** `SourceType` has a new variant, `Unknown`, and is
  `#[non_exhaustive]`, so a `match` on it outside the crate needs a wildcard arm.
- `lamco-wayland` 0.13 is a new line, not semver-compatible with 0.12; 0.12.0 is the last 0.12.x.
  `lamco-pipewire`, `lamco-video` and `lamco-frame-orientation` are unchanged.

### Fixed
- **lamco-portal 0.6.0:** A stream's source type is the one the portal reported. Every stream was
  reported as a monitor, also a window or a virtual monitor the user picked.

## [0.12.0] - 2026-12-06

### Added
- **lamco-frame-orientation 0.1.0:** A new crate in the workspace that says which way up a
  captured frame is. `FrameTransform` names the eight `wl_output` transforms with the values
  `wl_output` and `SPA_META_VideoTransform` give them and does their arithmetic,
  `OrientationClaim` holds what a capture source says about the layout of its rows, and `Basis`
  names what that rests on. A stated transform is the one that was applied to the buffer, so the
  correction is its inverse, and a producer's damage and pointer positions follow only the
  declared part of a correction. It has no dependencies. `lamco-wayland` re-exports it as
  `frame_orientation` behind the new `frame-orientation` feature, which is on by default and part
  of `full`, and the prelude gains `FrameTransform` and `OrientationClaim`.
- **lamco-pipewire 0.11.0:** A frame says what its producer claims about the layout of its rows
  (`VideoFrame::claim()` and `BufferMeta::claim()`): The transform metadata, followed by a flip top
  to bottom when the chunk stride is negative. The copy out of PipeWire's buffer can write a
  frame's rows in reverse order when a consumer asks for it through
  `PipeWireThreadManager::copy_orientation()`, and `VideoFrame::applied()` and
  `FrameFlags::ROWS_REVERSED` say whether it did. A frame from a direct channel carries the
  source's damage (`RawFrameData::damage`) through to `VideoFrame`.

### Changed
- **Breaking: lamco-pipewire 0.11.0.** `RawFrameData` is `#[non_exhaustive]`, so a struct literal
  no longer compiles outside the crate; build one with `RawFrameData::new(data)` and set the
  fields the source knows. Every damage field and the cursor position say which coordinates
  they're in: Those of the picture as its producer declares it.
- **lamco-video 0.7.0:** Requires lamco-pipewire 0.11, whose `VideoFrame` its API takes.
- `lamco-wayland` 0.12 is a new line, not semver-compatible with 0.11; 0.11.5 is the last 0.11.x.

## [0.11.5] - 2026-11-26

### Fixed
- **lamco-pipewire 0.10.3:** The kernel no longer kills a process that captures the screen from a
  systemd user service. The capture stream ran its frame callback on PipeWire's real-time thread,
  where a long frame copy ran into the 200 ms `RLIMIT_RTTIME` limit. The callback now runs on the
  main loop.

## [0.11.4] - 2026-11-25

### Changed
- **lamco-pipewire 0.10.2 and lamco-video 0.6.2:** `parking_lot` 0.13, whose locks are faster
  under contention.
- The minimum Rust version of `lamco-pipewire`, `lamco-video` and `lamco-wayland` is 1.95, which
  `parking_lot` 0.13 requires. `lamco-portal` doesn't use it and stays at 1.89. `lamco-wayland`
  0.11.3 is the last release that builds on Rust 1.89.

## [0.11.3] - 2026-11-25

### Added
- **lamco-portal 0.5.4:** `PortalSessionHandle::granted_devices()` and `StartedSession::devices`
  give the input devices the portal granted, and the manager warns once when devices were asked
  for and none were granted. A session started without input, because remote interaction was
  turned off in the dialog or restored from a grant made without it, can be told from one that
  can be controlled.

### Changed
- **lamco-pipewire 0.10.1:** `nix` 0.32 is accepted as well as 0.30 and 0.31.

## [0.11.2] - 2026-11-21

### Fixed
- **lamco-video 0.6.1:** `BitmapConverter` no longer drops a frame that changed. It skipped a
  frame whose hash matched the last one, and the hash read only every 64th byte, so a change
  confined to the bytes in between (about 94 percent of one-pixel changes) produced an empty
  update and the client kept the old picture. The hash now covers every byte, and any one
  changed 32-bit pixel always changes it.

## [0.11.1] - 2026-11-21

### Fixed
- **lamco-portal 0.5.3:** `SelectionOwnerChanged` is read from the raw signal, so a desktop copy reaches the client on GNOME
  with xdg-desktop-portal-gnome 47 to 49 (RHEL, AlmaLinux and Rocky 10 among others). That backend
  sends the MIME types as a struct wrapping the array, `(as)`, where the portal specification has
  `as` (xdg-desktop-portal-gnome issue 136, fixed in 50), and ashpd's typed stream dropped such a
  signal without a word. Both shapes are accepted now, and a body that can't be read is logged
  with its signature.

## [0.11.0] - 2026-11-19

### Added
- **lamco-pipewire 0.10.0:** Streams target their node by PipeWire serial (`target.object`) when
  the ScreenCast portal gives one (interface version 6), instead of by node id, which PipeWire can
  reuse. `StreamConfig`, `StreamInfo` and `MonitorInfo` gain the field, which breaks struct
  literals.

### Changed
- **lamco-video 0.6.0:** Requires lamco-pipewire 0.10.

## [0.10.2] - 2026-11-19

### Added
- **lamco-portal 0.5.2:** `RemoteDesktopManager::start()` returns a `StartedSession` that also says whether the portal
  granted clipboard access (the Start response's `clipboard_enabled`), and
  `PortalSessionHandle::clipboard_enabled()` reports it for a session from
  `PortalManager::create_session`, which warns when it asked for the clipboard and didn't get it.
  The Clipboard portal refuses every call on a session without clipboard access, which happens
  when the user turns the clipboard off in the dialog or a session is restored from a grant made
  without it. `start_session()` is unchanged.

## [0.10.1] - 2026-11-18

### Fixed
- **lamco-portal 0.5.1:** A RemoteDesktop session now gets a restore token. `PortalManager::create_session` put
  `persist_mode` and `restore_token` on the session's `ScreenCast.SelectSources` as well as on
  `RemoteDesktop.SelectDevices`, and xdg-desktop-portal refuses that ("Remote desktop sessions
  cannot persist"). The first attempt failed, and a caller retrying without persistence never
  got a token, so the permission dialog came back on every start. Both options now go on
  `SelectDevices` only, where the portal reads them for a RemoteDesktop session.

## [0.10.0] - 2026-11-16

### Added
- **lamco-pipewire 0.9.0:** `PipeWireThreadManager::set_frame_buffer_reuse` lets a consumer's
  streams reuse their captured frames' pixel buffers instead of allocating one per frame, so
  in steady state capture allocates nothing per frame. It's off by default. With it on, a
  frame's buffer is shared with its stream, so `Arc::try_unwrap` and `Arc::get_mut` on it
  fail and `Arc::make_mut` copies.

### Changed
- **lamco-video 0.5.0** requires lamco-pipewire 0.9. The metacrate moves to both.

### Fixed
- **lamco-video 0.5.0:** `BitmapConverter` reuses its output buffer. Its pool never handed
  a released buffer back, so every converted frame allocated a new frame-sized buffer while
  up to eight old ones sat unused (32.8 MB at 1280x800, 66.4 MB at 1920x1080).

## [0.9.1] - 2026-11-15

### Added
- **lamco-pipewire 0.8.7:** `convert_format` takes `BGRx` as a target wherever it took
  `BGRA`, converts `BGRA` and `BGRx` to each other and accepts `RGBx` as a source. A
  consumer that asks for `BGRx`, as lamco-video's bitmap converter does, can now take a
  `BGRA` or `RGBA` frame; before, a compositor whose capture delivers `BGRA` (Hyprland)
  gave such a consumer no picture. The requirement moves to lamco-pipewire 0.8.7.

## [0.9.0] - 2026-11-06

### Changed
- **lamco-portal 0.5.0:** Moves to ashpd 0.14 and zbus 6, since zbus 5 is no longer
  maintained (RUSTSEC-2026-0370, RUSTSEC-2026-0371 and RUSTSEC-2026-0372 flag its
  `zbus_names`, `zvariant` and `zvariant_derive`). This is a breaking release:
  `PortalConfig::source_type` and `devices`, their builder methods and
  `RemoteDesktopManager::select_devices` take ashpd's `SourceType` and `DeviceType` flag
  types instead of `BitFlags<…>`, and their values are constants
  (`SourceType::MONITOR | SourceType::WINDOW`, `CursorMode::EMBEDDED`). `enumflags2` is no
  longer a dependency.
- The workspace MSRV rises to 1.89, which zbus 6 and ashpd 0.14 require.
- The requirement moves to lamco-portal 0.5.0.

### Added
- **lamco-portal 0.5.0:** `StreamInfo::pipewire_serial`, the stream's PipeWire serial from
  ScreenCast portal version 6 on. Unlike the node id it's never reused. It's `None` from a
  backend that doesn't provide it.

## [0.8.6] - 2026-11-01

### Fixed
- **lamco-pipewire 0.8.6:** A cursor-only buffer with no pixels, Mutter's way of sending
  a change of the pointer alone, reaches the consumer as a frame with an empty buffer and
  `cursor_only_update` set, instead of being dropped with its cursor metadata. On GNOME a
  new pointer shape, a hidden pointer or a move over a still screen is no longer lost
  until the screen changes. The requirement moves to lamco-pipewire 0.8.6.

## [0.8.5] - 2026-10-30

### Fixed
- **lamco-portal 0.4.7:** A permission dialog answered with Cancel makes `create_session`
  return `PortalError::PermissionDenied`, as that variant documents, instead of a
  `SessionCreation` message, so a caller can tell the user's answer from a fault.
- **lamco-pipewire 0.8.5:** An audio capture that finds no sink logs that it ended at
  INFO, instead of a WARN saying clients get no sound; what follows is the caller's to
  decide. The requirements move to lamco-portal 0.4.7 and lamco-pipewire 0.8.5.

## [0.8.4] - 2026-10-25

### Added
- **lamco-pipewire 0.8.4:** `spawn_ranked_virtual_microphone`,
  `VirtualMicrophone::with_session_priority` and `DEFAULT_SOURCE_PRIORITY` give a
  virtual microphone a `priority.session`, so the session manager makes it the default
  source while it exists. A remote desktop's microphone is then what applications
  recording the default source hear. Additive. See lamco-pipewire's own changelog. The
  requirement on lamco-pipewire moves to 0.8.4.

## [0.8.3] - 2026-10-25

### Fixed
- **lamco-pipewire 0.8.3:** A microphone started on an `AudioHost` is ranked one
  above the host's sink, so WirePlumber 0.5 makes it the default source instead
  of the sink's monitor. Applications recording the default source got what the
  session played. See lamco-pipewire's own changelog. The requirement on
  lamco-pipewire moves to 0.8.3.

## [0.8.2] - 2026-10-24

### Added
- **lamco-pipewire 0.8.2:** `AudioHost`, `AudioHostConfig` and `spawn_audio_host`
  run a sink, its captures and virtual microphones on one PipeWire connection
  handed in as a connected socket, for a process that can't reach the user's
  PipeWire socket itself. Additive, behind the `audio` feature. See
  lamco-pipewire's own changelog.

### Changed
- Every license file in the workspace names Lamco Development LLC and 2026, so
  `lamco-portal` 0.4.6 and `lamco-video` 0.4.1 are republished with no source
  change. The requirements on all three move to the new versions.

## [0.8.1] - 2026-10-19

### Changed
- **lamco-pipewire 0.8.1:** COSMIC delivers video in the right colours (the stream
  no longer claims the DRIVER flag, and frames carry the negotiated format), a
  maximum frame rate is requested so variable-rate producers limit themselves, and a
  new frame gate lets a consumer decline frames of a still desktop before they are
  copied. All of it is additive or a fix. See lamco-pipewire's own changelog.
- `lamco-video` and `lamco-portal` are unchanged and stay at 0.4.0 and 0.4.5.

## [0.8.0] - 2026-09-30

### Changed
- **Breaking: lamco-pipewire 0.8.0.** `RawFrameData` gained `monitor_index` and
  `BufferMeta` gained `cursor_only_update`, both public fields on structs that are
  not `#[non_exhaustive]`, and `MAX_DAMAGE_REGIONS` is now 32. Also new: an
  awaitable frame notification (`PipeWireThreadManager::frame_notify()`), KWin
  cursor-only buffers are classified correctly, damage and cursor metadata are
  requested as size ranges so Mutter and KWin each settle on their own
  maximum, the virtual microphone now streams real audio without gaps, and a
  missing audio sink is a warning instead of an error. See lamco-pipewire's own
  changelog.
- **Breaking: lamco-video 0.4.0.** Requires `lamco-pipewire` 0.8; no source change
  in the crate. See lamco-video's own changelog.
- `lamco-portal` is unaffected and stays at 0.4.5.

## [0.7.1] - 2026-09-11

### Changed
- **lamco-video 0.3.1:** widened the `lamco-pipewire` dependency requirement
  from `^0.6.0` to `^0.7.0`, discovered as a real blocker (not just cosmetic
  duplication) while wiring lamco-pipewire 0.7.0's new virtual-mic primitive
  into a consumer that also depends on lamco-video: the stale floor resolved
  a second, type-incompatible copy of `lamco-pipewire` alongside the direct
  0.7.0 dependency. See lamco-video's own changelog. `lamco-pipewire` and
  `lamco-portal` are unaffected and stay at 0.7.0 / 0.4.5.

## [0.7.0] - 2026-09-10

### Added
- **lamco-pipewire 0.7.0:** virtual microphone source (`spawn_virtual_microphone`,
  `VirtualMicrophone`, `VirtualMicrophoneHandle`, `PlaybackConfig`) — the mirror
  image of the existing audio capture engine, creating an `Audio/Source` node
  fed by PCM pushed in through a channel rather than reading from an existing
  one. See lamco-pipewire's own changelog. `lamco-portal` is unaffected and
  stays at 0.4.5; `lamco-video` is unaffected and stays at 0.3.0, only its
  `lamco-pipewire` dependency floor moved (`^0.6.0` -> `^0.7.0`) to keep
  resolving against the new version.

### Changed
- Bumped to 0.7.0 (from the 0.6.x line) alongside lamco-pipewire's own jump to
  0.7.0. The 0.5.x compatibility line is no longer maintained in parallel.

## [0.6.15] - 2026-08-30

### Added
- **lamco-pipewire 0.6.13:** `SPA_PARAM_Tag` read and write. Reads the tags a
  producer publishes on a stream (GNOME publishes the monitor scale as
  `org.gnome.scale`) and can publish tags back upstream, which is how a consumer
  states a preference such as `org.gnome.preferred-scale`. See lamco-pipewire's
  own changelog. `lamco-portal` is unaffected and stays at 0.4.5.

## [0.6.14] - 2026-08-30

### Fixed
- **lamco-pipewire 0.6.12:** the DMA-BUF mmap cache could serve a destroyed
  buffer's pixels after a format renegotiation, because it is keyed by raw file
  descriptor, had no per-buffer eviction, and an `mmap` outlives the descriptor
  that made it. The stream's `remove_buffer` callback is now wired to unmap
  those entries. See lamco-pipewire's own changelog. `lamco-portal` is
  unaffected and stays at 0.4.5.

### Added
- **lamco-pipewire 0.6.12:** `BufferMeta::mappable` and `BufferMeta::chunk_empty`,
  `HeaderMeta` flag accessors, and the `ffi::spa_flags` constants libspa 0.10
  does not define.

## [0.6.13] - 2026-08-29

### Changed
- **lamco-portal 0.4.5:** `ashpd` floor back to 0.13.7 (the version that
  introduced `Stream::mapping_id()`), so the shared `0.4.x` series does not
  raise the requirement for the low-floor 0.5.x line, plus README install
  snippets un-staled from `"0.1"`. No source change. `lamco-pipewire` is
  unaffected and stays at 0.6.11.

## [0.6.12] - 2026-08-29

### Added
- **lamco-pipewire 0.6.11:** `PipeWireThreadManager::corrupted_buffer_count()`,
  so a consumer seeing no frames can tell an idle desktop from a compositor
  that is producing nothing but buffers flagged `SPA_CHUNK_FLAG_CORRUPTED`.
  The per-buffer warning for those is now rate limited. See lamco-pipewire's
  own changelog. `lamco-portal` is unaffected and stays at 0.4.4.

## [0.6.11] - 2026-08-26

### Added
- **BREAKING**: `lamco-portal` 0.4.3's `StreamInfo::mapping_id` field
  (re-exported here via `lamco_wayland::portal`). See lamco-portal's own
  changelog. `lamco-pipewire` is unaffected and stays at 0.6.10.

## [0.6.10] - 2026-08-26

### Changed
- **lamco-pipewire 0.6.10:** stream timing now goes through pipewire-rs's own
  safe `Stream::time()` (pipewire-rs 0.10.0, upstream MR !268) instead of an
  in-crate unsafe wrapper around raw `pw_stream_get_time_n()`. No change to
  the public `StreamTime` surface re-exported here.

## [0.6.9] - 2026-08-24

### Fixed
- **lamco-pipewire 0.6.9: never call the real `pipewire::deinit()`.**
  `pw_lifecycle`'s `acquire()`/`release()` refcounting was already correct
  (confirmed by instrumenting it directly: a clean single 0 → 1 → 0 cycle,
  no premature or extra calls). The actual bug was `pw_deinit()` itself: it
  reliably segfaulted a PipeWire-internal worker thread (`dmesg` showed
  `pipewire-main`, a thread this crate neither names nor owns) even with
  exactly one registered user across the process's entire lifetime.
  Reproduced 5/5 on a real disconnect (portal-generic capture, audio-only
  PipeWire usage). Skipping the real `deinit()` call entirely eliminates the
  crash; `release()` now only decrements the bookkeeping counter. No public
  API change (the `unsafe` dropped from `release()`'s signature was
  crate-internal, `pub(crate)`).
- **lamco-pipewire 0.6.9: populate `VideoFrame::monitor_index` with the real
  PipeWire node id.** Every native construction site (DMA-BUF and MemFd) had
  the stream's real node id in scope (already used for `frame_id`) but
  hardcoded `monitor_index` to 0 regardless of which stream produced the
  frame, so a consumer capturing multiple monitors as separate streams had
  no way to tell them apart. The direct-frame-adapter path (single raw_rx
  channel, no per-stream identity) is unaffected and correctly stays at 0.
- **lamco-pipewire 0.6.9: honor `SPA_CHUNK_FLAG_CORRUPTED` on captured
  buffers.** `FrameFlags::CORRUPTED` and `VideoFrame::is_valid()` already
  existed and are already consumed downstream (`lamco-video`'s converter),
  but nothing ever set the flag from the buffer's real chunk flags. A
  corrupted chunk's other metadata (notably `SPA_META_VideoDamage`) can be
  stale data left in a recycled buffer slot rather than a fresh claim, per
  upstream guidance from a GNOME Mutter maintainer on
  [mutter#3903](https://gitlab.gnome.org/GNOME/mutter/-/issues/3903).
  Frames are still forwarded flagged, not dropped here; `is_valid()`
  downstream decides. No API change.
- **lamco-wayland 0.6.9:** metacrate bump re-bundling the three lamco-pipewire
  fixes above.

## [0.6.8] - 2026-08-22

### Fixed
- **lamco-pipewire 0.6.8: disambiguate `modifier=0x0` in the stream
  negotiation log.** `DRM_FORMAT_MOD_LINEAR` is itself `0x0`, so when
  negotiation fell back to an SHM pod (no DMA-BUF modifier at all), the log
  line was indistinguishable from a genuine LINEAR DMA-BUF negotiation. The
  log now checks `VideoInfoRaw::flags().contains(VideoFlags::MODIFIER)` and
  reports "none (SHM pod selected)" when the modifier field isn't actually
  present, instead of printing a bare `0x0`. Requires the new `v0_3_65`
  libspa feature (compile-time bindgen gate only: does not raise the
  runtime libpipewire floor past 0.3.62, see the dependency comment in
  Cargo.toml). No API change.
- **lamco-wayland 0.6.8:** metacrate bump re-bundling lamco-pipewire 0.6.8.

## [0.6.7] - 2026-08-21

### Fixed
- **lamco-pipewire 0.6.7: fix a use-after-free on disconnect when audio and
  video capture race their independent `pipewire::init()`/`deinit()` calls.**
  `pipewire::deinit()` is process-global, not per-caller: it frees a shared
  SPA plugin handle via `unref_handle()`. This crate has three independent
  PipeWire users, each on its own thread with its own `init()`/`deinit()`
  lifecycle assuming (incorrectly) that it's the sole user of the library:
  the video capture loop (`pw_thread.rs`), the audio capture loop
  (`audio.rs`), and `connection::PipeWireConnection`. When one finished
  first and called `deinit()`, it could free library state a still-running
  sibling's loop was built on top of; that sibling's next `Loop::iterate()`
  call then dereferenced freed memory. Confirmed via valgrind on a real
  reproduction (RDP client disconnect on GNOME/Mutter): the audio thread's
  `deinit()` on capture-stop froze the exact allocation the still-running
  video thread's `MainLoopBox` depended on, segfaulting inside
  `Loop::enter()` on its next iteration.
  All four call sites (the three above, plus the crate's own public
  `init()`/`deinit()`) now share one process-wide reference count in a new
  internal `pw_lifecycle` module: the real `pipewire::init()` runs only on
  the first acquire, and the real `pipewire::deinit()` only on the last
  release, so no caller's shutdown can free memory a sibling still needs.
  No public API change.
- **lamco-wayland 0.6.7:** metacrate bump re-bundling lamco-pipewire 0.6.7.

## [0.6.6] - 2026-08-17

### Fixed
- **lamco-pipewire 0.6.6: log the formats we offered when a stream enters
  error state.** PipeWire's own error only names the failure mode (e.g. "no
  more input formats"), not what either side actually offered, making
  format-negotiation failures opaque to debug from server logs alone. The
  DmaBuf/SHM EnumFormat pods are now built up front (rather than
  immediately before `stream.connect()`) so a summary of the formats and
  DMA-BUF modifier we offered can be captured into the `state_changed`
  listener and logged alongside the error message. We still can't see the
  producer's own EnumFormat pods from the stream API — that would need
  extra node/port introspection — so this covers only what we can see
  locally. No API or behavioral change.
- **lamco-wayland 0.6.6:** metacrate bump re-bundling lamco-pipewire 0.6.6.

## [0.6.5] - 2026-07-23

### Fixed
- **lamco-pipewire 0.6.5: honor the requested audio capture rate and channel
  count.** The capture code set only the sample format on the SPA `AudioInfoRaw`,
  leaving rate and channels unset (advertised as "any"), so PipeWire ignored
  `config.sample_rate` and always delivered its graph-native rate (typically
  48 kHz). It now pins rate and channels, so a consumer asking for 44.1 kHz
  receives a resampled 44.1 kHz stream. Fixes RDP desktop audio playing at the
  wrong pitch and drifting progressively out of sync on clients whose endpoint is
  44.1 kHz (e.g. mstsc), which were fed 48 kHz data. No API change.
- **lamco-wayland 0.6.5:** metacrate bump re-bundling lamco-pipewire 0.6.5.

## [0.6.4] - 2026-07-23

### Changed
- **lamco-pipewire 0.6.4: quiet the empty-frame capture path.** On some
  compositors a large fraction of PipeWire buffers arrive size-zero (skip /
  heartbeat frames). The capture thread logged each at `debug` and then emitted a
  second, misleadingly-worded "could not extract pixel data" line for the same
  frame, so debug-level capture logs were dominated by normal empty frames. Both
  are now `trace`. No API or behavioral change.
- **lamco-wayland 0.6.4:** metacrate bump re-bundling lamco-pipewire 0.6.4.

## [0.6.3] - 2026-07-07

### Fixed
- **lamco-pipewire 0.6.3: let the PipeWire server release a destroyed stream
  before `DestroyStream` reports success.** The command drain loop processes
  queued commands back-to-back with no main-loop `iterate()` between them, so a
  `DestroyStream` immediately followed by a `CreateStream` never let the server
  release the old node first — a suspected contributor to a reconnect-volume
  zero-frame capture failure in downstream consumers. The destroy handler now
  pumps the loop a bounded number of times after teardown so the release is
  processed server-side before responding. No API change. Also present on the
  0.5.x line as 0.5.2.
- meta-crate re-bundles lamco-pipewire 0.6.3.

## [0.6.2] - 2026-06-30

### Fixed
- **lamco-pipewire 0.6.2: fixed a cross-thread data race on the DMA-BUF mmap
  cache.** With the `RT_PROCESS` stream flag, the `process()` callback runs on a
  separate realtime data-loop thread (confirmed against the PipeWire 1.4.2
  source), so the mmap cache it shared with the main-loop stream-destroy handler
  via `Rc<RefCell<…>>` was reachable from two threads — undefined behavior. The
  cache is now `Arc<Mutex<…>>` with a `Send`-justified pointer wrapper, so every
  access is synchronized. No API or behavior change; per-frame mmap caching and
  `DMA_BUF_IOCTL_SYNC` bracketing are unchanged. The defect is present in
  0.5.0 / 0.6.0 / 0.6.1; backported to the 0.5.x line as 0.5.1.
- meta-crate re-bundles lamco-pipewire 0.6.2.

## [0.6.1] - 2026-06-30

### Changed
- Dependency sweep — no API or behavior change:
  - lamco-portal 0.4.2: `ashpd` 0.13.7 → 0.13.12; `zbus` resolves to 5.16.
  - lamco-pipewire 0.6.1: `nix` 0.30 → 0.31 (the `mman` mmap/munmap API is
    source-compatible — no code change required).
- cargo-deny clean on the updated dependency tree. lamco-video is unchanged
  (0.3.0) and is not republished.

## [0.6.0] - 2026-06-30

### Changed
- **lamco-pipewire 0.6.0: metadata extraction rewritten over libspa 0.10's safe
  wrappers.** `meta.rs` now reads SPA_META_Header / VideoTransform / VideoCrop /
  VideoDamage / Cursor through `Buffer::find_meta::<T>()` instead of raw
  `libspa_sys` pointer access — the module is now `unsafe`-free, and the
  hand-walked damage-region array (the source of the earlier aarch64 overflow
  bug) is replaced by the wrapper's iterator.
  - The process callback now uses the safe `Stream::dequeue_buffer()` → `Buffer`
    (which requeues itself on drop) and `Buffer::datas_mut()`, replacing
    `dequeue_raw_buffer` + a manual `pw_buffer` queue guard + `from_raw_parts_mut`.
  - `extract_buffer_meta` is now a safe `fn(&Buffer)` (was
    `unsafe fn(*const spa_buffer)`).
  - libspa feature raised `v0_3_33` → `v0_3_62` for the typed `MetaVideoTransform`
    wrapper (raises the system-library floor to libpipewire 0.3.62).
  - `ffi::SpaDataType` removed in favor of `ffi::DataType` (re-exported
    `libspa::buffer::DataType`); `BufferType::from_spa_type` now takes `DataType`.

### Added
- `CursorMeta::bitmap` (new `CursorBitmap` with `format` / `width` / `height` /
  `stride` / `pixels`): the actual cursor image, decoded via
  `MetaCursor::bitmap()` / `MetaBitmap::bitmap_data()` when the compositor
  attaches one (cursor-change frames). Previously only `bitmap_offset` was
  exposed. Serves the `cursor` feature.

### Note
- Sub-crate versions: lamco-pipewire 0.6.0, lamco-video 0.3.0 — both minor
  (breaking) bumps for the public-API changes above.

## [0.5.0] - 2026-06-30

### Changed
- **PipeWire / SPA Rust bindings upgraded from 0.9 to 0.10** (`pipewire`,
  `pipewire-sys`, `libspa`, `libspa-sys`). The `v0_3_33` feature flag and all
  capture behavior are unchanged — this is a clean version migration; 0.10's
  new safe metadata wrappers are adopted in a follow-up release.
  - `Loop::iterate` now takes a `Timeout` enum instead of a `Duration`: the
    non-blocking 0 ms poll in the capture loop is now `Timeout::None`, and the
    connection (10 ms) and audio (100 ms) loops use `Timeout::Finite(..)`.
  - Sub-crate versions: lamco-pipewire 0.4.5 → 0.5.0, lamco-video 0.1.10 →
    0.2.0. Both are minor (breaking) bumps because the 0.10 bindings appear in
    their public APIs.
- MSRV is unchanged (1.87); pipewire 0.10 requires only Rust 1.80.

### Fixed
- Advisory RUSTSEC-2026-0190: bumped the transitive `anyhow` to 1.0.103
  (Stacked Borrows UB in `Error::downcast_mut`, reachable only via the
  `audio` feature).

## [0.4.7] - 2026-06-14

### Fixed
- lamco-pipewire 0.4.5: damage detection on aarch64 (NEON) no longer reports zero
  damage for fully-changed tiles (8-bit horizontal-add overflow); AVX2 threshold
  comparison corrected. Detection now matches the scalar reference on all targets.

### Changed
- Updated lamco-pipewire to 0.4.5 and lamco-video to 0.1.10.

## [0.4.6] - 2026-06-09

### Changed
- Updated lamco-pipewire to 0.4.4
- lamco-pipewire 0.4.4: per-frame capture logging demoted from info to
  trace/debug (was ~7 info lines per frame — 200+ journal lines/sec at 30fps).

### Fixed
- lamco-pipewire 0.4.4: DMA-BUF capture negotiates `DRM_FORMAT_MOD_LINEAR`
  instead of `DRM_FORMAT_MOD_INVALID`. The CPU-mmap consume path can only read
  row-major linear buffers; advertising "any modifier" let compositors fixate
  tiled or host-resident layouts that read back as garbage on real GPUs and
  all-zeros on virtio-gpu (issue #5). Producers that cannot supply linear fall
  through to the existing SHM/MemFd param automatically.
- lamco-pipewire 0.4.4: the process callback now checks the negotiated modifier
  before CPU-reading a DMA-BUF and skips non-linear frames with a throttled
  error instead of delivering garbage; the passthrough descriptor carries the
  negotiated modifier instead of a hardcoded 0.
- lamco-pipewire 0.4.4: direct-frame-adapter thread now honors shutdown — it
  previously blocked on `recv()` until upstream closed, leaving a zombie
  process for minutes after SIGINT. Also adds drop-rate warnings and a 10s
  ingress heartbeat.
- lamco-pipewire 0.4.4: DestroyStream cleanup uses `try_borrow_mut` on the
  DMA-BUF mmap cache, preventing a `BorrowMutError` panic on reentrant
  PipeWire dispatch (resize path).

## [0.4.5] - 2026-06-03

### Changed
- Relicensed to Lamco Development LLC; removed `authors` metadata.
- Workspace MSRV raised to 1.87 to match ashpd 0.13 / zbus 5.
- `thiserror` updated from 1.0 to 2.0 across all crates (removes a duplicate dep).
- CI hardened: clippy `--all-targets` in both default and all-features modes,
  cargo-deny, a 1.87 MSRV gate, a fuzz-smoke job (with PipeWire system deps), and
  THIRD_PARTY_NOTICES.
- Sub-crate versions: lamco-portal 0.4.1, lamco-pipewire 0.4.3, lamco-video 0.1.9.

### Fixed
- lamco-pipewire 0.4.3: the YUV `convert_to_bgra` and damage `detect` entry points
  no longer panic or over-read on malformed frames (size mismatch, oversized
  dimensions, or odd dimensions for 4:2:0). Found by fuzzing; added fuzz targets
  and regression tests.
- Advisory RUSTSEC-2026-0007: bumped the transitive `bytes` to 1.11.1.

## [0.4.4] - 2026-03-28

### Changed
- Updated lamco-pipewire to 0.4.2 (corrected DMA-BUF sync ioctl constant)

## [0.4.3] - 2026-03-28

### Changed
- Updated lamco-pipewire to 0.4.1 (DMA-BUF sync fix for GPU buffer readback)

## [0.3.1] - 2026-03-15

### Changed
- Updated lamco-portal to 0.3.4 (ashpd 0.13.7 upgrade, Session::Closed fix)

## [0.3.0] - 2026-03-15

### Changed
- Bump to Rust edition 2024, minimum supported Rust version 1.85
- Updated all sub-crate dependencies:
  - lamco-pipewire 0.3.3 (DmaBuf negotiation fix, BufferMeta, edition 2024)
  - lamco-portal 0.3.3 (zbus 5, edition 2024)
  - lamco-video 0.1.5 (edition 2024)

## [0.2.9] - 2026-03-12

### Changed
- Updated lamco-pipewire to 0.3.2 (MemFd SIGSEGV fix)

## [0.2.8] - 2026-03-08

### Changed
- Updated lamco-pipewire to 0.3.1 (DRIVER stream flag, format parsing)

## [0.2.7] - 2026-03-04

### Changed
- Updated all dependencies for PipeWire 0.9, zbus 5, edition upgrades
- lamco-pipewire 0.3.0, lamco-portal 0.3.2, lamco-video 0.1.4

## [0.2.6] - 2026-02-26

### Changed
- Updated lamco-pipewire dependency to v0.2.0 (OwnedFd API, MANDATORY DmaBuf, stream state push)
- Updated lamco-video dependency to v0.1.3 (lamco-pipewire 0.2.0 compatibility)

## [0.2.5] - 2026-01-29

### Changed
- Updated lamco-portal dependency to v0.3.1 (clipboard timing and session cleanup fixes)

## [0.2.4] - 2026-01-15

### Changed
- Updated lamco-pipewire dependency to v0.1.4 (size=0 frame handling fix)

## [0.2.3] - 2025-12-31

### Changed
- Updated lamco-portal dependency to v0.3.0 (restore token support)

## [0.2.0] - 2025-12-21

### Changed
- Updated lamco-portal to v0.2.0 (adds `dbus-clipboard` feature)

## [0.1.1] - 2025-12-17

### Fixed

- Updated dependencies to latest versions:
  - lamco-portal 0.1.2
  - lamco-pipewire 0.1.2
  - lamco-video 0.1.1

### Added

- Added CHANGELOG.md

### Note

- docs.rs builds will fail for this crate because it depends on lamco-pipewire which requires `libpipewire-0.3` system library not available in the docs.rs build environment. This is expected and unavoidable.

## [0.1.0] - 2025-12-15

### Added

- Initial release on crates.io
- **`lamco-wayland`** meta-crate providing unified access to:
  - `lamco-portal` - XDG Desktop Portal integration
  - `lamco-pipewire` - PipeWire screen capture
  - `lamco-video` - Video frame processing
- Feature flags for selective inclusion:
  - `portal` (default) - XDG Portal integration
  - `pipewire` (default) - PipeWire capture
  - `video` (default) - Video processing
  - `full` - All features from all sub-crates
- Prelude module with commonly used types
- Comprehensive documentation with architecture diagrams

### Platform Support

- Linux only (Wayland required)
- Tested on GNOME, KDE Plasma, Sway

[Unreleased]: https://github.com/lamco-admin/lamco-wayland/compare/v0.6.2...HEAD
[0.6.2]: https://github.com/lamco-admin/lamco-wayland/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/lamco-admin/lamco-wayland/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/lamco-admin/lamco-wayland/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/lamco-admin/lamco-wayland/compare/v0.4.7...v0.5.0
[0.4.7]: https://github.com/lamco-admin/lamco-wayland/compare/v0.4.6...v0.4.7
[0.4.6]: https://github.com/lamco-admin/lamco-wayland/compare/v0.4.5...v0.4.6
[0.4.5]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-wayland-v0.2.6...v0.4.5
[0.2.4]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-wayland-v0.2.3...lamco-wayland-v0.2.4
[0.2.3]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-wayland-v0.2.0...lamco-wayland-v0.2.3
[0.2.0]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-wayland-v0.1.1...lamco-wayland-v0.2.0
[0.1.1]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-wayland-v0.1.0...lamco-wayland-v0.1.1
[0.1.0]: https://github.com/lamco-admin/lamco-wayland/releases/tag/lamco-wayland-v0.1.0
