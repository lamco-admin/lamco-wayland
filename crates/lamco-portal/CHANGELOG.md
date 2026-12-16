# Changelog

All notable changes to lamco-portal will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.6.2] - 2026-12-16

### Added
- `PortalSessionHandle::close_session`, which sends `Close` to the portal and waits for the answer.
  A session the portal already closed isn't an error.

### Fixed
- **A session is closed on the portal, not just dropped.** `PortalSessionHandle::close` only
  dropped the handle, though its documentation said it closed all resources, and `ashpd` sends no
  `Close` when a session is dropped. It now sends `Close` from a task on the current Tokio runtime,
  and with no runtime it logs a warning and sends nothing. It can't report a failure or wait, so use
  `close_session().await` for that.
- **`PortalManager::cleanup` closes the sessions the manager created.** It did nothing, though the
  crate documentation told callers to use it. It sends `Close` for every session whose handle
  hasn't been closed, tries all of them, and returns the first error. The lifecycle documentation no
  longer says that dropping a handle closes its session.

## [0.6.1] - 2026-12-15

### Fixed
- `write_selection_data` sends clipboard data larger than the pipe holds. GNOME's `SelectionWrite`
  pipe is non-blocking, so the write failed with `EAGAIN` once it was full; it now waits for room and
  gives up after 3 seconds in which the reader takes nothing.
- The restore token is no longer written to the debug log. It's a persistent grant to capture the
  screen without asking, so only its length is logged now.

## [0.6.0] - 2026-12-08

### Added
- `SourceType::from_portal` reads the type `ashpd` reports for a stream, for code that starts its
  own portal session and takes the streams from it.

### Changed
- **Breaking:** `SourceType` has a new variant, `Unknown`, and is `#[non_exhaustive]`, so a `match`
  on it outside the crate needs a wildcard arm. Later variants won't be breaking.

### Fixed
- `StreamInfo::source_type` is the type the portal reported for the stream (the `source_type`
  stream property). Every stream was reported as `Monitor`, also a window or a virtual monitor the
  user picked. A stream with no reported type, as from a ScreenCast interface older than version 3,
  or with an unrecognized one, is `Unknown`.

## [0.5.4] - 2026-11-25

### Added
- `PortalSessionHandle::granted_devices()` and `StartedSession::devices` give the input devices the
  portal granted. A session can start with none, when the user turned remote interaction off in
  the permission dialog or the session was restored from a grant made without it, and the portal
  then refuses every Notify call ("Session is not allowed to call NotifyPointer methods"). The
  manager warns once when devices were asked for and none were granted, so a caller can treat the
  session as view-only before its first key or pointer event fails.

## [0.5.3] - 2026-11-21

### Fixed
- `SelectionOwnerChanged` is read from the raw signal, so a desktop copy reaches the client on GNOME
  with xdg-desktop-portal-gnome 47 to 49 (RHEL, AlmaLinux and Rocky 10 among others). That backend
  sends the MIME types as a struct wrapping the array, `(as)`, where the portal specification has
  `as` (xdg-desktop-portal-gnome issue 136, fixed in 50), and ashpd's typed stream dropped such a
  signal without a word. Both shapes are accepted now, and a body that can't be read is logged
  with its signature.

## [0.5.2] - 2026-11-19

### Added
- `RemoteDesktopManager::start()` returns a `StartedSession` that also says whether the portal
  granted clipboard access (the Start response's `clipboard_enabled`), and
  `PortalSessionHandle::clipboard_enabled()` reports it for a session from
  `PortalManager::create_session`, which warns when it asked for the clipboard and didn't get it.
  The Clipboard portal refuses every call on a session without clipboard access, which happens
  when the user turns the clipboard off in the dialog or a session is restored from a grant made
  without it. `start_session()` is unchanged.

## [0.5.1] - 2026-11-18

### Fixed
- A RemoteDesktop session now gets a restore token. `PortalManager::create_session` put
  `persist_mode` and `restore_token` on the session's `ScreenCast.SelectSources` as well as on
  `RemoteDesktop.SelectDevices`, and xdg-desktop-portal refuses that ("Remote desktop sessions
  cannot persist"). The first attempt failed, and a caller retrying without persistence never
  got a token, so the permission dialog came back on every start. Both options now go on
  `SelectDevices` only, where the portal reads them for a RemoteDesktop session.
- With a restore token, `create_session` no longer logs that a permission dialog will appear.

## [0.5.0] - 2026-11-06

### Changed
- Moves to ashpd 0.14 and zbus 6, since zbus 5 is no longer maintained (RUSTSEC-2026-0370,
  RUSTSEC-2026-0371 and RUSTSEC-2026-0372 flag its `zbus_names`, `zvariant` and
  `zvariant_derive`). This is a breaking release: `PortalConfig::source_type` and `devices`,
  `PortalConfigBuilder::source_type` and `devices`, and `RemoteDesktopManager::select_devices`
  take ashpd's `SourceType` and `DeviceType` flag types instead of `BitFlags<…>`. ashpd's
  values are now constants: `SourceType::MONITOR | SourceType::WINDOW`, `DeviceType::KEYBOARD`,
  `CursorMode::EMBEDDED`. `enumflags2` is no longer a dependency.
- MSRV 1.89, which zbus 6 and ashpd 0.14 require.

### Added
- `StreamInfo::pipewire_serial`, the stream's PipeWire serial from ScreenCast portal version 6
  on. Unlike the node id it's never reused. It's `None` from a backend that doesn't provide it.

## [0.4.7] - 2026-10-30

### Fixed
- A permission dialog answered with Cancel now makes `create_session` return
  `PortalError::PermissionDenied`, as that variant documents. It was folded into
  `PortalError::SessionCreation("Session start: ...")`, so a caller couldn't tell the
  user's answer from a fault; lamco-rdp-server took it for a failure and asked again
  for a view-only screen share.

## [0.4.6] - 2026-10-24

### Changed
- The license files name Lamco Development LLC and 2026. They said
  "Copyright 2025 Lamco".

No source change.

## [0.4.5] - 2026-08-29

### Changed
- The `ashpd` requirement drops from 0.13.12 back to **0.13.7**, the version
  that actually introduced `Stream::mapping_id()`. 0.13.12 came in through a
  routine dependency sweep, not a code requirement. Because the `0.4.x` series
  is shared by both workspace lines, publishing the tighter floor from `master`
  would have raised it for the low-floor `0.5.x` line as well, which is the one
  thing that line exists to avoid.
- README install snippets said `lamco-portal = "0.1"`, four minor versions
  stale. crates.io and docs.rs render that README, so this is the copy people
  were actually reading. Fixed, along with the line-mapping note.

No source change: `src/` is byte-identical to 0.4.4.

## [0.4.4] - 2026-08-26

Published from the `release/0.5` maintenance branch. Same source as 0.4.3, with
the `ashpd` floor at 0.13.7 for the low-floor line. Recorded here after the
fact: the `0.4.x` series is shared by both lines, so its numbering alternates
between them.

## [0.4.3] - 2026-08-26

### Added
- **BREAKING**: `StreamInfo` gained a `mapping_id: Option<String>` field,
  populated from ashpd's `Stream::mapping_id()` (ScreenCast portal interface
  >= 5). Correlates a stream to its EIS absolute-pointer/touch device for the
  same monitor, needed for correct input targeting in multi-monitor
  RemoteDesktop sessions. `None` on portal backends that don't provide it.
  Existing struct-literal construction of `StreamInfo` needs the new field
  added (`mapping_id: None` if unused).

## [0.3.4] - 2026-03-15

### Changed
- **BREAKING**: Upgrade ashpd from 0.12.3 to 0.13.7
  - All proxy types drop lifetime parameter (e.g., `RemoteDesktop<'a>` -> `RemoteDesktop`)
  - Session types simplified: `Session<'static, RemoteDesktop<'static>>` -> `Session<RemoteDesktop>`
  - `select_devices()` and `select_sources()` now use builder-style options
  - All `notify_*()` methods take typed options structs
  - Clipboard methods generic over `IsClipboardSession` trait
  - `set_selection()` uses `SetSelectionOptions` builder
  - `request()` takes `RequestClipboardOptions`

### Added
- Portal version detection: `RemoteDesktopManager::version()`, `ClipboardManager::version()`
- Clipboard grant verification via `is_clipboard_enabled()` on start response
- Session::Closed signal now properly delivered (ashpd PR #359 fix)

### Fixed
- Session::Closed signal was silently discarded in ashpd 0.12 (upstream bug)

## [0.3.3] - 2026-03-15

### Changed
- Bump to Rust edition 2024, minimum supported Rust version 1.85

## [0.3.2] - 2026-03-04

### Changed
- Upgrade to zbus 5 and ashpd 0.12.3
- Code cleanup and reduced boilerplate

## [0.3.1] - 2026-01-29

### Fixed
- Fixed clipboard request timing - call immediately after CreateSession instead of after SelectDevices/SelectSources
  - Portal spec requires clipboard.request() when session state is INIT
  - Resolves "Invalid state" errors from portal daemon on GNOME Flatpak
- Added session cleanup in all error paths to prevent orphaned D-Bus session objects
  - Portal sessions now properly closed when device/source selection fails
  - Prevents stale session state that causes subsequent clipboard requests to fail

### Changed
- Improved code quality and comment clarity
- Reduced verbose logging in clipboard operations

## [0.3.0] - 2025-12-31

### Added
- **Restore token support** for session persistence (Portal v4+ required)
  - `create_session()` now returns `(PortalSessionHandle, Option<String>)` with restore token
  - `start_session()` now returns restore token from portal response
  - Enables unattended operation - no permission dialogs on subsequent runs
  - Token should be stored securely and passed via `PortalConfig::restore_token`

### Changed
- **BREAKING:** `PortalManager::create_session()` return type changed from `Result<PortalSessionHandle>` to `Result<(PortalSessionHandle, Option<String>)>`
- **BREAKING:** `RemoteDesktopManager::start_session()` return type changed from `Result<(RawFd, Vec<StreamInfo>)>` to `Result<(RawFd, Vec<StreamInfo>, Option<String>)>`
- Default `persist_mode` changed from `DoNot` to `ExplicitlyRevoked` for better session persistence UX

### Notes
- Restore tokens are only available on Portal v4+ (GNOME 45+, KDE Plasma 6+)
- Tokens should be stored securely (e.g., system keyring, encrypted file)
- If portal doesn't support tokens, returns `None` (behavior unchanged for Portal v3)
- See examples and documentation for proper token storage and restoration patterns

## [0.2.2] - 2025-12-24

### Fixed
- Fixed non-blocking FD handling for clipboard read (EAGAIN error)
  - Portal's `selection_read()` returns a non-blocking pipe FD
  - Now sets FD to blocking mode using fcntl before reading
  - Uses `spawn_blocking` for proper blocking I/O on tokio threadpool
  - Fixes Linux→Windows image clipboard copy which was failing with "Resource temporarily unavailable (os error 11)"

## [0.2.1] - 2025-12-23

### Fixed
- **CRITICAL:** Fixed FD ownership issue causing PipeWire stream to close prematurely
- Changed return type from `OwnedFd` to `RawFd` with `std::mem::forget()` to prevent auto-close
- Fixes black screen bug where PipeWire stream stuck in Connecting state

### Added
- Enhanced debug logging for Portal session startup

## [0.2.0] - 2025-12-21

### Added
- `dbus-clipboard` feature for D-Bus clipboard integration (GNOME fallback when Portal clipboard unavailable)

## [0.1.2] - 2025-12-17

### Fixed

- Added `#![cfg_attr(docsrs, feature(doc_cfg))]` for proper docs.rs conditional documentation
- Converted to workspace package inheritance (edition, rust-version, license, homepage, repository, authors)
- Converted to workspace lint inheritance

### Added

- Added LICENSE-MIT and LICENSE-APACHE files to crate directory
- Added CHANGELOG.md

## [0.1.1] - 2025-12-15

### Added

- Initial release on crates.io
- **`PortalManager`** - Main entry point for portal interactions
  - Session creation with ScreenCast + RemoteDesktop combined sessions
  - Clipboard integration support
  - Graceful resource cleanup
- **`PortalConfig`** - Configuration builder
  - Cursor mode selection (hidden, embedded, metadata)
  - Source type selection (monitors, windows)
  - Persist mode for remembering permissions
  - Multi-monitor support
- **`PortalSessionHandle`** - Session state management
  - PipeWire file descriptor access
  - Stream information (node ID, position, size)
  - ashpd session reference for input injection
- **`ScreenCastManager`** - Screen capture coordination
- **`RemoteDesktopManager`** - Input injection (keyboard, mouse, scroll)
- **`ClipboardManager`** - Portal-based clipboard access
- **`PortalClipboardSink`** - Integration with lamco-clipboard-core (optional)
- **`DbusClipboardBridge`** - D-Bus clipboard for GNOME fallback (optional)
- Typed error handling with `PortalError`
- Re-exports of ashpd types for convenience

### Platform Support

- Linux only (Wayland required)
- Tested on GNOME, KDE Plasma, Sway

[Unreleased]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-portal-v0.2.0...HEAD
[0.2.0]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-portal-v0.1.2...lamco-portal-v0.2.0
[0.1.2]: https://github.com/lamco-admin/lamco-wayland/compare/lamco-portal-v0.1.1...lamco-portal-v0.1.2
[0.1.1]: https://github.com/lamco-admin/lamco-wayland/releases/tag/lamco-portal-v0.1.1
