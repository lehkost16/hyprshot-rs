# Slate Architecture (1.0.0)

Slate is a cross-platform **Desktop Ephemeral Stage** built in Rust with GPU-accelerated GPUI interfaces. It focuses on the short-term screen-to-action loop: **Capture → Stage (floating cards & structured notes) → Deliver & Hub (export, drag-out, offline OCR/translate, QR, color palette)**.

## Workspace Topology (6 Library Crates + Domain-Structured Binary)

```mermaid
flowchart TB
    BIN["Root Binary (slate)\nsrc/{capture,stage,hub,platform}/"]
    CAP["slate-capture\noverlay, control_pill, input_overlay"]
    STG["slate-stage\nimage_card, note_card"]
    HUB["slate-hub\nmodel, view"]
    UI["slate-ui\nSlateAssets, annotations, renderer, ocr, qr, clipboard, drag, platform ext"]
    KRN["slate-kernels\ncodec, naming, redact, scroll, shadow"]
    CORE["slate-core\npaths, document, geometry, stage/IPC, note_store, note_format, table, color_history"]

    BIN --> CAP
    BIN --> STG
    BIN --> HUB
    BIN --> UI
    BIN --> KRN
    BIN --> CORE

    CAP --> UI
    CAP --> KRN
    CAP --> CORE

    STG --> UI
    STG --> KRN
    STG --> CORE

    HUB --> UI
    HUB --> KRN
    HUB --> CORE

    UI --> KRN
    UI --> CORE
```

- Root binary layout:
  - `src/capture/`: `mod.rs` (smart capture studio), `session.rs`, `process.rs`, `longshot/`, `record/`
  - `src/stage/`: `mod.rs` (pin/editor workflow), `save.rs`, `external.rs`
  - `src/hub/`: `mod.rs` (Hub bridge)
  - `src/platform/`: `a11y.rs`, `compositor.rs`, `geometry.rs`, `utils.rs`, `linux/`, `macos/`, `windows/`
- The crate dependency graph is strictly acyclic: `slate-capture`, `slate-stage`, and `slate-hub` are independent leaves sharing `slate-ui`, `slate-kernels`, and `slate-core`.
- `slate-core` has zero UI or compositor dependencies.

## Wayland Surface Classes & Storage

| Surface | `app_id` / `namespace` | Window Kind & Background | Purpose |
| :--- | :--- | :--- | :--- |
| Smart Capture | `slate-capture` | `Fullscreen`, `Opaque` | Covers top bars and docks on Hyprland without conflicting with floating card rules. |
| Image Card, Note Card & Control Pill | `slate` (`slate-pill`, `slate-input-overlay`, `slate-countdown`, `slate-overlay`) | `PopUp`, `Transparent` | Borderless floating pins, structured sticky notes, and recording/longshot HUD overlays. |
| Studio Hub & OCR Window | `slate-studio` | `Normal`, `Opaque` | Dashboard, unified Gallery (Media + Notes), Workshop, and Settings windows. |

### XDG Storage

- **Config**: `~/.config/slate/{config,editor-state}.toml`.
- **Data**: `SLATE_DATA_DIR` → `~/.local/share/slate/` (`media/`, `notes/workspace.json`, `colors.txt`, `models/`).
- **Cache**: `~/.cache/slate/{thumbs,posters}/` for gallery thumbnails and video posters.
- **Runtime IPC**: `$XDG_RUNTIME_DIR/slate/stage.sock` handles live `Reload` / `Append` / `ActivateTab` / `Close` / `PinClipboard` / `FocusHub` routing without restarting the note window.

## Key Contracts & Invariants

### Fractional DPI & 1:1 Pixel Pinning

- During Smart Capture, inline annotations live in background image pixel coordinates so moving or resizing the selection box keeps strokes pixel-locked.
- In `image_card` and floating Pin windows, `100%` zoom maps 1 image pixel to 1 physical pixel on the active monitor:
  `logical_size = round(physical_pixels * zoom / display_scale).max(1)` (shared single helper in `slate_stage::shell`).
- `src/stage/mod.rs` supplies the focused monitor's exact compositor scale upfront to avoid frame-1 size jumps. `EditorView` observes compositor scale transitions via `cx.observe_window_bounds` (ahead of `frame()` draining `pending_resize`) with `ScaleSync` bounce-back suppression so crossing heterogeneous-DPI monitors resizes cleanly without patching GPUI or oscillating inside the boundary dead zone.
- Explicit view resets (`Ctrl+0` / zoom pill / context menu) clear any oscillation latch, re-align `display_scale` to `window.scale_factor()`, refresh the active monitor's logical bounds via `query_screen_size`, and recompute `fit_scale`.
- Annotation pixel coordinates, stroke widths, badge radii, text sizes, and arrow-key nudges stay locked to the immutable `source_scale` captured at open time so exported PNG dimensions remain consistent regardless of which monitor hosts the window.
- The local GPUI Wayland patch (`patches/gpui-0.2.2`) ensures `xdg_surface.set_window_geometry` receives logical surface coordinates during interactive resizes.

### Session Isolation & Control Pill Avoidance

- Recording and Longshot maintain independent state files (`record.json`, `longshot.json`) and orphan journals (`record.orphans.json`, `longshot.orphans.json`).
- `compute_safe_pill_placement()` keeps the Control Pill strictly outside the capture region plus its outward overlay border moat.
- `src/capture/longshot/overlay.rs` renders both the `slate-overlay` `tiny-skia` viewfinder border (1:1 physical-pixel tight-rect SHM with a `3px` logical transparent safety moat) and the `slate-pill` interactive control capsule on a single native Wayland connection.

### Explicit Memory Ceilings

- 64 MiB per decoded video frame, 128 MiB for the stitched RGB canvas, and 256 MiB for decoded editor RGBA buffers.

## Verification

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --locked --offline
cargo build --release --locked --offline
```
