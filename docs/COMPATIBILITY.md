# Versions & Compatibility

This workspace publishes **one actively maintained line** of the
screen-capture crates, built on the **PipeWire / SPA Rust bindings 0.10**,
plus a frozen low-floor line and a legacy 0.9-era line. They differ in their
system-library floor, their metadata internals, and the capabilities they
expose. Pick the line that matches your target environment.

> All versions are MIT OR Apache-2.0, by Lamco Development LLC.
> Product pages: <https://lamco.ai/open-source/lamco-wayland/>.

## The published lines at a glance

| Line | `lamco-pipewire` | `lamco-wayland` (meta) | `lamco-video` | `lamco-portal` | PipeWire/SPA bindings | Metadata path | System libpipewire floor |
|---|---|---|---|---|---|---|---|
| **0.15.x (current)** | **0.13.0** | **0.15.0** | **0.9.0** | **0.6.2** | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | **0.3.62** (targeting by serial: 0.3.64, which a portal sending one already has) |
| 0.14.x (superseded) | 0.12.0 | 0.14.0 | 0.8.0 | 0.6.2 | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | 0.3.62 |
| 0.13.x (superseded) | 0.11.2 | 0.13.2 | 0.7.1 | 0.6.2 | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | 0.3.62 |
| 0.12.x (superseded) | 0.11.0 | 0.12.0 | 0.7.0 | 0.5.4 | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | 0.3.62 |
| 0.11.x (superseded) | 0.10.3 | 0.11.5 | 0.6.2 | 0.5.4 | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | 0.3.62 |
| 0.10.x (superseded) | 0.9.0 | 0.10.2 | 0.5.0 | 0.5.2 | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | 0.3.62 |
| 0.9.x (superseded) | 0.8.7 | 0.9.1 | 0.4.1 | 0.5.0 | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | 0.3.62 |
| 0.8.x (superseded: zbus 5, ashpd 0.13) | 0.8.6 | 0.8.6 | 0.4.1 | 0.4.7 | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | 0.3.62 |
| 0.7.x — superseded, no longer maintained | 0.7.0 | 0.7.1 | 0.3.1 | 0.4.5 | 0.10 | safe `find_meta` wrappers (`unsafe`-free) | 0.3.62 |
| 0.5.x — frozen, no longer maintained | 0.5.11 | 0.5.12 | 0.2.0 | 0.4.5 | 0.10 | raw `libspa_sys` FFI | 0.3.33 |
| 0.4.x — legacy (0.9) | 0.4.5 | 0.4.7 | 0.1.10 | 0.4.1 | 0.9 | raw `libspa_sys` FFI | 0.3.33 |

MSRV for the current line is **Rust 1.95** (edition 2024) for `lamco-pipewire`
(from 0.10.2), `lamco-video` (from 0.6.2) and `lamco-wayland` (from 0.11.4), and
**Rust 1.89** for `lamco-portal`. Each crate asks for what its dependencies need:
PipeWire 0.10 itself only requires Rust 1.80, parking_lot 0.13 requires 1.95, and
zbus 6 and ashpd 0.14, which `lamco-portal` 0.5 and 0.6 use, require 1.89. On an older
toolchain, `lamco-pipewire` 0.10.1, `lamco-video` 0.6.1 and `lamco-wayland` 0.11.3
are the last releases that build on Rust 1.89. `lamco-frame-orientation`, which
`lamco-pipewire` uses from 0.11.0 and `lamco-wayland` re-exports from 0.12.0, has
no dependencies and builds on Rust 1.89.

## Which line should I use?

- **New code, or any currently-supported distribution → `0.11.x` (0.11.0).**
  This is the maintained head. Metadata extraction runs entirely through
  libspa 0.10's **safe wrappers** (the `meta.rs` module is `unsafe`-free), it
  exposes the **real cursor image** (`CursorMeta::bitmap`), a **virtual
  microphone source** (`spawn_virtual_microphone`, new in 0.7.0, streaming correctly since 0.8.0), and it
  tracks the current dependency set (`nix` 0.31; the meta line pulls `ashpd`
  0.14 / `zbus` 6 through `lamco-portal` 0.6.0). It requires the system
  **libpipewire ≥ 0.3.62** (released 2022 — present on every currently-supported
  Linux distribution).

- **`0.5.x` (0.5.11) is frozen.** Same PipeWire 0.10 bindings and the same
  DMA-BUF race fix, with a lower system-library floor (libpipewire ≥ 0.3.33),
  for environments that do not ship 0.3.62. It received fixes in parallel
  with the modern line for a while; as of the 0.7.x and later lines it no longer does.
  Existing consumers keep working, but no new fixes or features land here.

- **Still pinned to the PipeWire 0.9 bindings → `0.4.x` (0.4.5).**
  Legacy. No 0.10; kept available for consumers that have not yet migrated.

Both lines contain the DMA-BUF mmap-cache cross-thread race fix, the
DestroyStream release-ordering fix, the `pw_lifecycle` init-only lifecycle
fix (deinit is never called — it reliably segfaulted a PipeWire-internal
worker thread), the real-node-id `monitor_index` fix, the
`SPA_CHUNK_FLAG_CORRUPTED` flag fix, and the disambiguated `modifier=0x0`
negotiation log (see CHANGELOG for the complete per-version history). If you
are on an earlier patch, update within your line.

## What changed across the 0.10 program

The 0.9 → 0.10 work landed as four steps; each is a published release.

1. **0.5.0 — PipeWire/SPA bindings 0.9 → 0.10.** Clean binding migration. The
   only hard API break in the bindings was `Loop::iterate`, which now takes a
   `Timeout` enum instead of a `Duration`. Capture behavior unchanged.

2. **0.6.0 — de-FFI metadata over libspa 0.10 safe wrappers.** `meta.rs` reads
   SPA metadata (`Header` / `VideoTransform` / `VideoCrop` / `VideoDamage` /
   `Cursor`) through `Buffer::find_meta::<T>()` instead of raw pointer access —
   the module is now `unsafe`-free, and the damage-region walk is the wrapper's
   iterator. The process callback uses the safe `dequeue_buffer` / `datas_mut`
   path (auto-requeue on drop). **New capability:** `CursorMeta::bitmap`
   (`CursorBitmap` with `format` / `width` / `height` / `stride` / `pixels`) —
   the actual cursor pixels, not just an offset. The libspa feature was raised
   `v0_3_33` → `v0_3_62`, which is what lifts the 0.6.x floor to libpipewire
   0.3.62. (`SpaDataType` → re-exported `DataType`.)

3. **0.6.1 — dependency sweep.** `nix` 0.30 → 0.31 (mman API source-compatible),
   and via `lamco-portal` 0.4.2: `ashpd` 0.13.7 → 0.13.12, `zbus` → 5.16. No code
   or behavior change. `cargo-deny` clean.

4. **0.6.2 / 0.5.1 — DMA-BUF mmap-cache cross-thread race fix.** With the
   `RT_PROCESS` stream flag, the `process()` callback runs on a **separate
   realtime data-loop thread** (confirmed against the PipeWire 1.4.2 source), so
   the DMA-BUF mmap cache it shared with the main-loop stream-destroy handler via
   `Rc<RefCell<…>>` was reachable from two threads — undefined behavior. The
   cache is now `Arc<Mutex<…>>` with a `Send`-justified pointer wrapper, so every
   access is synchronized. **No API or behavior change.** Shipped to both lines
   (0.6.2 on `master`, 0.5.1 on the `release/0.5` maintenance branch).

5. **0.7.0 — virtual microphone source; 0.5.x no longer maintained in
   parallel.** `spawn_virtual_microphone` / `VirtualMicrophone` /
   `VirtualMicrophoneHandle` / `PlaybackConfig` in the `audio` module: the
   mirror image of the existing capture engine, creating an `Audio/Source`
   node fed by PCM pushed in through a channel instead of reading from an
   existing sink/source. No breaking change to existing capture APIs. This
   is also the point at which the `0.5.x` line stops receiving fixes in
   parallel with the modern line — see "Which line should I use?" above.

6. **0.8.0 — breaking: new fields, cursor and damage metadata, awaitable frames.**
   `RawFrameData::monitor_index` and `BufferMeta::cursor_only_update` are new
   public fields on structs that are not `#[non_exhaustive]`, so code that builds
   or exhaustively destructures either must add the field; `MAX_DAMAGE_REGIONS`
   is now 32. `PipeWireThreadManager::frame_notify()` lets a consumer await the
   next frame instead of polling. Damage and cursor metadata are requested as
   size ranges, so Mutter and KWin each settle on their own maximum and the
   cursor position and shape now reach the consumer on both; KWin cursor-only
   buffers are classified correctly. The virtual microphone streams real audio
   without gaps, and a host with no audio sink logs one warning instead of an
   error. `lamco-video` moves to 0.4.0 in lockstep because `lamco-pipewire` is a
   public dependency of it.

See [`../CHANGELOG.md`](../CHANGELOG.md) for the complete per-version history.

## Capability matrix (`lamco-pipewire`)

| Capability | 0.4.x | 0.5.x (frozen) | 0.7.x to 0.11.x |
|---|---|---|---|
| PipeWire/SPA 0.10 bindings | — | ✅ | ✅ |
| DMA-BUF zero-copy (`DRM_FORMAT_MOD_LINEAR` CPU-mmap) | ✅ | ✅ | ✅ |
| YUV → BGRA (NV12 / I420 / YUY2) | ✅ | ✅ | ✅ |
| Damage-region tracking | ✅ | ✅ | ✅ |
| Cursor position / offset | ✅ | ✅ | ✅ |
| **Cursor bitmap (real pixels, `CursorMeta::bitmap`)** | — | — | ✅ |
| `unsafe`-free metadata module | — | — | ✅ |
| DMA-BUF mmap-cache race fix | — | ✅ (0.5.1) | ✅ (0.6.2) |
| DestroyStream release-ordering fix | — | ✅ (0.5.2) | ✅ (0.6.3) |
| **Virtual microphone source (`spawn_virtual_microphone`)** | — | — | ✅ (0.7.0, streams from 0.8.0) |
| **Awaitable frames (`frame_notify`)** | — | — | ✅ (0.8.0) |
| **Per-output frame identity (`RawFrameData::monitor_index`)** | — | — | ✅ (0.8.0) |
| **KWin cursor-only buffer classification** | — | — | ✅ (0.8.0) |
| **Frame buffer reuse (`set_frame_buffer_reuse`, opt-in)** | — | — | ✅ (0.9.0) |
| **Orientation claim and row-reversed copy (`VideoFrame::claim`, `copy_orientation`, opt-in)** | — | — | ✅ (0.11.0) |
| **Damage from a direct channel (`RawFrameData::damage`)** | — | — | ✅ (0.11.0) |

## Dependency floors by line

| Dependency | 0.5.x (frozen) | 0.7.x and 0.8.x | 0.9.x to 0.11.x |
|---|---|---|---|
| `pipewire` / `pipewire-sys` / `libspa` / `libspa-sys` | 0.10 | 0.10 | 0.10 |
| libspa feature flag | `v0_3_33` | `v0_3_62` | `v0_3_62` |
| system **libpipewire** (build/runtime floor) | **0.3.33** | **0.3.62** | **0.3.62** |
| `nix` | 0.30 | 0.31 | 0.31 |
| `ashpd` (via `lamco-portal`) | 0.13.7 | 0.13.12 | 0.14 |
| `zbus` (via `lamco-portal`) | 5.x | 5.16 | 6 |
| Rust MSRV | 1.87 | 1.87 | 1.89; 1.95 from `lamco-pipewire` 0.10.2 |

## Choosing in `Cargo.toml`

```toml
# Current line (recommended for new code)
lamco-pipewire = "0.12"
# or the whole stack:
lamco-wayland  = "0.14"

# Frozen low-floor line, for older/minimal libpipewire environments
lamco-pipewire = "0.5"
lamco-wayland  = "0.5"
```

Cargo's caret ranges keep you on the chosen line: `lamco-pipewire = "0.13"` resolves to
the latest `0.13.z`, `lamco-wayland = "0.15"` to the latest `0.15.z`, and `"0.5"` to the
latest `0.5.z` (frozen at 0.5.13/0.5.12).
The two lines are **not** semver-compatible with each other, so pin to one
line deliberately.
