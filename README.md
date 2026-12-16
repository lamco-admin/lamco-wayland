# Lamco Wayland Libraries

Rust libraries for Wayland screen capture, XDG Portal integration, and video processing.

[![Crates.io](https://img.shields.io/crates/v/lamco-wayland.svg)](https://crates.io/crates/lamco-wayland)
[![Documentation](https://docs.rs/lamco-wayland/badge.svg)](https://docs.rs/lamco-wayland)
[![CI](https://github.com/lamco-admin/lamco-wayland/actions/workflows/ci.yml/badge.svg)](https://github.com/lamco-admin/lamco-wayland/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](README.md#license)

**[Website](https://lamco.ai/open-source/lamco-wayland/)** · **[Documentation](https://docs.rs/lamco-wayland)** · **[Source](https://github.com/lamco-admin/lamco-wayland)**

## Crates

| Crate | Version | Description |
|-------|---------|-------------|
| [lamco-wayland](https://crates.io/crates/lamco-wayland) | [![Crates.io](https://img.shields.io/crates/v/lamco-wayland.svg)](https://crates.io/crates/lamco-wayland) | Meta-crate with all libraries |
| [lamco-portal](https://crates.io/crates/lamco-portal) | [![Crates.io](https://img.shields.io/crates/v/lamco-portal.svg)](https://crates.io/crates/lamco-portal) | XDG Desktop Portal integration |
| [lamco-pipewire](https://crates.io/crates/lamco-pipewire) | [![Crates.io](https://img.shields.io/crates/v/lamco-pipewire.svg)](https://crates.io/crates/lamco-pipewire) | PipeWire screen capture |
| [lamco-video](https://crates.io/crates/lamco-video) | [![Crates.io](https://img.shields.io/crates/v/lamco-video.svg)](https://crates.io/crates/lamco-video) | Video processing & RDP bitmap conversion |
| [lamco-frame-orientation](https://crates.io/crates/lamco-frame-orientation) | [![Crates.io](https://img.shields.io/crates/v/lamco-frame-orientation.svg)](https://crates.io/crates/lamco-frame-orientation) | Frame orientation: The eight `wl_output` transforms and orientation claims |

## Quick Start

```toml
[dependencies]
# Use everything
lamco-wayland = "0.15"

# Or select what you need
lamco-wayland = { version = "0.15", default-features = false, features = ["portal"] }
```

## Versions & compatibility

The capture crates ship **one actively maintained line on the PipeWire/SPA
0.10 bindings**, plus a legacy 0.9-era line. The meta-crate version tracks
the line:

| Line | `lamco-wayland` | `lamco-pipewire` | `lamco-portal` | `lamco-video` | PipeWire bindings | libpipewire floor |
|------|-----------------|------------------|----------------|---------------|-------------------|-------------------|
| **0.15.x** (current) | **0.15.0** | 0.13.0 | 0.6.2 | 0.9.0 | 0.10 | **0.3.62** |
| 0.14.x (superseded) | 0.14.0 | 0.12.0 | 0.6.2 | 0.8.0 | 0.10 | 0.3.62 |
| 0.13.x (superseded) | 0.13.2 | 0.11.2 | 0.6.2 | 0.7.1 | 0.10 | 0.3.62 |
| 0.12.x (superseded) | 0.12.0 | 0.11.0 | 0.5.4 | 0.7.0 | 0.10 | 0.3.62 |
| 0.11.x (superseded) | 0.11.5 | 0.10.3 | 0.5.4 | 0.6.2 | 0.10 | 0.3.62 |
| 0.10.x (superseded) | 0.10.2 | 0.9.0 | 0.5.2 | 0.5.0 | 0.10 | 0.3.62 |
| 0.9.x (superseded) | 0.9.1 | 0.8.7 | 0.5.0 | 0.4.1 | 0.10 | 0.3.62 |
| 0.8.x (superseded: zbus 5, ashpd 0.13) | 0.8.6 | 0.8.6 | 0.4.7 | 0.4.1 | 0.10 | 0.3.62 |
| 0.7.x (superseded, no longer maintained) | 0.7.1 | 0.7.0 | 0.4.5 | 0.3.1 | 0.10 | 0.3.62 |
| 0.5.x (frozen, no longer maintained) | 0.5.13 | 0.5.12 | 0.4.4 | 0.2.0 | 0.10 | 0.3.33 |
| 0.4.x (legacy) | 0.4.7 | 0.4.5 | 0.4.1 | 0.1.10 | 0.9 | 0.3.33 |

- **New code → `lamco-wayland = "0.15"`:** Safe (`unsafe`-free) PipeWire metadata
  internals, real cursor pixels, frame orientation, current dependencies; needs system
  **libpipewire ≥ 0.3.62**.
- **0.5.x is frozen.** It received fixes in parallel with 0.6.x for a while;
  as of the 0.7.0 line it no longer does. Existing consumers on 0.5.x keep
  working, but new fixes and features land only on the current line.

MSRV on the current line is **Rust 1.95** (edition 2024) for `lamco-pipewire`, `lamco-video` and
`lamco-wayland`, which parking_lot 0.13 requires, and **Rust 1.89** for `lamco-portal`, which zbus 6
and ashpd 0.14 require. `lamco-frame-orientation` (0.1.0, new in 0.12.0) has no dependencies and
builds on **Rust 1.89** too. Each crate asks for what its dependencies need and no more. The
0.5.x, 0.7.x, 0.8.x, 0.9.x, 0.10.x and 0.11.x lines are not semver-compatible with each other, so
pin to one deliberately. Full detail: [`docs/COMPATIBILITY.md`](docs/COMPATIBILITY.md).

```rust
use lamco_wayland::prelude::*;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Create portal manager
    let manager = PortalManager::with_default().await?;

    // Create session (triggers permission dialog)
    let (session, _restore_token) = manager.create_session("my-session".to_string(), None).await?;

    // Access PipeWire for video capture
    let fd = session.pipewire_fd();
    let streams = session.streams();

    println!("Capturing {} streams on PipeWire FD {}", streams.len(), fd);

    Ok(())
}
```

## Features

| Feature | Default | Description |
|---------|---------|-------------|
| `portal` | Yes | XDG Desktop Portal integration |
| `pipewire` | Yes | PipeWire screen capture |
| `video` | Yes | Video frame processing |
| `frame-orientation` | Yes | Frame orientation types and transform arithmetic |
| `full` | No | All features from all sub-crates |

## Use Cases

- **RDP servers** - Lamco RDP Server, custom implementations
- **VNC servers** - Wayland support for VNC
- **Screen recording tools** - Capture Wayland displays
- **Video conferencing** - Screen sharing applications
- **Computer vision** - Process Wayland screen content
- **Accessibility tools** - Screen readers, automation

## Requirements

- **Wayland compositor** - GNOME, KDE Plasma, Sway, etc.
- **xdg-desktop-portal** - Desktop Portal implementation
- **PipeWire** - For video streaming (lamco-pipewire only)

Not compatible with X11 - Wayland only.

## Architecture

```text
┌─────────────────────────────────────────────────────────────────┐
│                        lamco-wayland                            │
├─────────────────┬─────────────────────┬─────────────────────────┤
│   lamco-portal  │   lamco-pipewire    │      lamco-video        │
│                 │                     │                         │
│  PortalManager  │  PipeWireManager    │  BitmapConverter        │
│  SessionHandle  │  VideoFrame         │  FrameProcessor         │
│  PortalConfig   │  PipeWireConfig     │  FrameDispatcher        │
└────────┬────────┴──────────┬──────────┴────────────┬────────────┘
         │                   │                       │
         ▼                   ▼                       ▼
   XDG Desktop Portal   PipeWire API            RDP Bitmap Format
```

## Platform Support

No test in this repository runs against a compositor; the tests that need a desktop are marked `#[ignore]`.

| Compositor | Status | Backend |
|------------|--------|---------|
| GNOME | ✅ Targeted | xdg-desktop-portal-gnome |
| KDE Plasma | ✅ Targeted | xdg-desktop-portal-kde |
| Sway / wlroots | ✅ Targeted | xdg-desktop-portal-wlr |
| Hyprland | ⚠️ Should work | xdg-desktop-portal-hyprland |
| Other Wayland | ⚠️ May work | Depends on portal backend |
| X11 | ❌ Not supported | Wayland only |

## Development

```bash
# Clone repository
git clone https://github.com/lamco-admin/lamco-wayland.git
cd lamco-wayland

# Build all crates
cargo build --workspace

# Run tests
cargo test --workspace

# Build documentation
cargo doc --no-deps --workspace --open
```

## About

These libraries are extracted from the [Lamco RDP Server](https://lamco.ai/products/lamco-rdp-server/) project but designed for general use. They work with any Wayland compositor and are not RDP-specific.

Built with production-tested code from real-world remote desktop deployment.

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

## Links

- [Documentation](https://docs.rs/lamco-wayland)
- [Crates.io](https://crates.io/crates/lamco-wayland)
- [GitHub](https://github.com/lamco-admin/lamco-wayland)
- [Lamco RDP Server](https://lamco.ai/products/lamco-rdp-server/)
