# Slate

<p align="center">
  <img src="img/logo.svg" alt="Slate Logo" width="72" />
</p>

**Slate** is a cross-platform Rust + GPUI **Desktop Ephemeral Stage** designed for the fast screen-to-action loop: **Capture → Stage (floating cards & structured notes) → Deliver & Hub**. Built natively for Linux Wayland (Hyprland / Sway), macOS 14+, and Windows, it preserves exact 1:1 physical-pixel accuracy under fractional scaling (`1.25x` / `1.5x` / `2.0x`).

This project is a GPL-3.0 derivative work incorporating `hyprshot-rs` and `annotator`; see [NOTICE.md](NOTICE.md).

## Core Capabilities

- **Capture (`slate capture`, `slate record`, `slate longshot`, `slate color`, `slate ocr`, `slate scan`)**: Fullscreen frozen capture with window/element hover snapping, pixel loupe, 12 inline annotation tools, scrolling screenshots (`Auto`/`Vertical`/`Horizontal`), in-process MP4/GIF recording (`libav` + `gifski`) with keystroke/click overlay, screen color picker, offline PP-OCRv6, and QR scanning.
- **Stage (`slate pin`, `slate note`, `slate qr`)**: Unified desktop floating cards:
  - Image & annotation cards at exact 1:1 physical pixels with scroll zoom and drag-out.
  - Independent ephemeral formatted text/table/key-value/checklist/code pin cards (`slate pin`) with toggleable pushpin promotion.
  - Persistent multi-tab working scratchpad (`slate note`, `slate note -a` append, `slate note -c` clipboard capture) backed by local Unix-socket IPC (`stage-note.sock`), card-image drag-out, QR export, and send-to-translate.
- **Hub & Workshop (`slate studio`, `slate gallery`, `slate settings`)**: Unified search across screenshots, recordings, and sticky notes, plus integrated OCR/translation, color palette history, QR encoder/decoder, and GUI settings.
- **Native System Tray (`slate tray`)**: `StatusNotifierItem` + `DBusMenu` tray icon (Linux) and menu bar / notification-area trays (macOS / Windows) with quick stage actions and autostart.

## Workspace Architecture

```text
slate (src/)               # CLI, domain orchestration: capture/, stage/, hub/, platform/
├── crates/core            # slate-core: paths, StageItem/IPC, ImageDocument, note_store, note_format, table, color_history
├── crates/kernels         # slate-kernels: pure codec, naming, redact, scroll, shadow kernels
├── crates/ui              # slate-ui: shared GPUI kit, SlateAssets, annotations, renderer, ocr, qr, clipboard, drag
├── crates/capture         # slate-capture: fullscreen overlay, control_pill, input_overlay
├── crates/stage           # slate-stage: image_card & note_card floating windows
└── crates/hub             # slate-hub: Studio Hub & Workshop (model + view)
```

See [doc/ARCHITECTURE.md](doc/ARCHITECTURE.md) for the full dependency graph, surface classes, and invariants.

## Usage & Shortcuts

```bash
slate                     # Open Slate Hub (or tray-only if [app] launch = "tray")
slate capture             # Fullscreen Smart Capture
slate pin [IMAGE]         # Pin clipboard image/formatted card or file as an independent floating card
slate note                # Toggle persistent working sticky note
slate note -c             # Seed a working note tab from clipboard text
slate note -a             # Append clipboard text to the active note tab
slate record              # Start or stop region screen recording
slate longshot            # Start or stop scrolling screenshot capture
slate color               # Standalone screen color picker (HEX/RGB/HSL)
slate ocr                 # Offline OCR region capture & result workbench
slate qr [TEXT]           # Pin a QR code card from text or clipboard
slate scan                # Scan QR/barcode on screen
slate gallery             # Open the unified Media & Notes Gallery
slate settings            # Open graphical settings
slate tray                # Start the native system tray daemon
```

### Recommended Hyprland Keybindings

```lua
hl.bind("SUPER + S",         hl.dsp.exec_cmd("slate capture"))
hl.bind("SUPER + SHIFT + S", hl.dsp.exec_cmd("slate pin"))
hl.bind("SUPER + A",         hl.dsp.exec_cmd("slate note"))
hl.bind("SUPER + SHIFT + A", hl.dsp.exec_cmd("slate note -c"))
hl.bind("SUPER + R",         hl.dsp.exec_cmd("slate record"))
hl.bind("SUPER + I",         hl.dsp.exec_cmd("slate gallery"))
```

## XDG Paths

| Kind | Path |
| :--- | :--- |
| Config & tool memory | `~/.config/slate/{config,editor-state}.toml` |
| Media, notes, palette, OCR models | `~/.local/share/slate/` |
| Thumbnails & video posters | `~/.cache/slate/` |
| Runtime sockets & staging | `$XDG_RUNTIME_DIR/slate/` |

Environment overrides: `SLATE_DATA_DIR`, `SLATE_DIR`, `SLATE_OCR_MODELS_DIR`, `SLATE_OCR_BASE_URL`.

## Build & Verify

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

Arch packaging:

```bash
cd packaging && makepkg -f
```
