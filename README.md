# Hyshot

<p align="center">
  <img src="img/logo.svg" alt="Hyshot Logo" width="72" />
</p>

Hyshot is a native Rust + GPUI Wayland desktop application for screenshots, inline annotation, floating image pinning, scrolling screenshots, and region screen recording. Built for Hyprland and Sway, it unifies capture and editing into one Snipaste-style workflow with a light porcelain interface and hand-drawn ink icons.

This project is a derivative work of `hyprshot-rs` and `annotator`. Their copyright notices and GPL-3.0 terms are preserved; see [NOTICE.md](NOTICE.md).

## Showcase

### Inline Capture & Floating Annotation

Select a region or hover-snap any window, annotate directly on the frozen screen (rectangle, ellipse, arrow, line, freehand, highlighter, mosaic, blur, text, step badges, eraser), or pin the result at true 1:1 physical pixels on HiDPI monitors.

![Hyshot Inline Annotation Editor](img/inline-editor.png)

### Studio & Media Gallery

Open the Studio dashboard (`hyshot studio`) or press `G` inside Smart Capture to browse recent screenshots and recordings, annotate or pin existing captures, or trigger workflows with one click.

![Hyshot Studio Home](img/studio-home.png)

### Graphical Settings & Floating Control Pill

Configure directories, image format, system tray autostart, default tools, recording presets, and external OCR commands directly in `hyshot settings` (or press `,` in Smart Capture). Active recordings and scrolling captures show a compact floating control pill that automatically positions itself outside the capture region.

| General Settings | Annotation & Tool Settings |
| :---: | :---: |
| ![General Settings](img/settings-general.png) | ![Annotation and Tool Settings](img/settings-tools.png) |

<p align="center">
  <img src="img/control-pill.png" alt="Hyshot Recording Control Pill" width="248" />
</p>

## Features

- **Unified Smart Capture (`hyshot`)**: Freezes the active output in true fullscreen, snaps to windows on hover, provides a pixel magnifier with HEX/RGB/HSL color picker (`C`) and built-in offline OCR (`O`), and opens inline annotation tools immediately after selection.
- **12 Inline Annotation Tools**: Rectangle, ellipse, arrow, straight line, freehand pen, straight/free highlighter, mosaic, Gaussian blur, inline CJK-capable text, sequential step badges, and eraser with full undo/redo and continuous tool retention.
- **Standalone Color Picker & Offline OCR (`hyshot color`, `hyshot ocr`)**: Built-in `hyprpicker` and `nbocr` replacements powered by MNN PP-OCR models, with an interactive OCR result window (per-line copy, optional `trans` translation, pin text card, or pin QR card).
- **DPI-Aware Floating Pin Windows (`hyshot pin`, `hyshot qr`)**: Pin a selection, clipboard image, clipboard text card, or generated QR code on top of other windows at exact 1:1 physical pixel size (compensating for fractional Wayland scaling such as `1.25x` / `1.5x` / `2.0x`), scroll to zoom, and double-click or press `E` to expand annotation tools.
- **Lightweight Image Viewer (`hyshot <image.png>`)**: Browse images in the same folder with `←` / `→`, copy, OCR, pin, or jump straight into inline annotations.
- **Scrolling Screenshots (`hyshot longshot`)**: Records a selected region while you scroll, skips static headers, footers, and right-edge scrollbars, and stitches frames into a single crisp PNG.
- **Region Screen Recording (`hyshot record`)**: Captures any selected region to `webm`, `mp4`, `gif`, or `mkv` via `wl-screenrec` with a colored selection border overlay, safe non-overlapping control pill, and one-click GIF conversion in Studio Gallery.
- **Native Wayland System Tray (`hyshot tray`)**: Provides a `StatusNotifierItem` + `DBusMenu` tray icon with quick actions (capture, color picker, OCR, pin, QR) and optional XDG autostart managed from Settings.
- **Extensible External Tools (`hyshot external <name>`)**: Pipe a selected PNG into custom commands and copy cleaned output to the clipboard.

## Runtime Dependencies

Zero external `wl-screenrec`, `ffmpeg`, `ffprobe`, `grim`, `slurp`, `hyprpicker`, `wl-clipboard`, or `notify-send` CLI binaries are required at runtime:

- **Linux (Wayland)**: Compositor with `ext-image-copy-capture-v1` or `zwlr_screencopy_manager_v1` (tested on Hyprland and Sway). Video recording and MP4 thumbnails run in-process via `libavcodec`/`libavformat` (VAAPI hardware encoding with automatic `libx264` fallback) and `gifski`. Release builds can statically link a trimmed FFmpeg via `packaging/ffmpeg/build-static.sh` + `--features static-ffmpeg`.
- **macOS 14+ (Sonoma or newer)**: Uses built-in ScreenCaptureKit, VideoToolbox (`AVAssetWriter`), `NSPasteboard`, menu bar tray (`LSUIElement`), and global hotkeys (`⌥⇧A` / `⌥⇧R` / `⌥⇧L` / `⌥⇧O`). Package an app bundle and `.dmg` on macOS via `packaging/macos/bundle.sh`; grant **Screen Recording** and **Input Monitoring** (for keystroke overlay) in System Settings.
- **Built-in OCR**: Defaults to `v6-medium` (`[ocr].model_priority`) and loads MNN PP-OCR models from `$HYSHOT_OCR_MODELS_DIR` or the application data directory (`~/.local/share/hyshot/models` on Linux, `~/Library/Application Support/hyshot/models` on macOS).

## Build & Install

```bash
cargo build --release
install -Dm755 target/release/hyshot ~/.local/bin/hyshot
install -Dm644 resources/hyshot.desktop ~/.local/share/applications/hyshot.desktop
install -Dm644 resources/hyshot.svg ~/.local/share/icons/hicolor/scalable/apps/hyshot.svg
install -Dm644 resources/hyshot-symbolic.svg ~/.local/share/icons/hicolor/symbolic/apps/hyshot-symbolic.svg
```

## Usage & Shortcuts

### Entry Commands

```bash
hyshot                     # Launch fullscreen Smart Capture (default)
hyshot image.png           # Open an image in lightweight viewer mode
hyshot color               # Standalone screen color picker (HEX/RGB/HSL)
hyshot ocr                 # Built-in offline OCR region capture
hyshot pin                 # Pin clipboard image or text card as a floating window
hyshot pin image.png       # Pin an existing image file
hyshot qr [TEXT]           # Pin a QR code from TEXT or clipboard text
hyshot edit image.png      # Open an image in the built-in annotation editor
hyshot studio              # Open Hyshot Studio dashboard
hyshot gallery             # Open the media gallery directly
hyshot settings            # Open graphical settings
hyshot tray                # Start the native Wayland system tray daemon
hyshot record              # Start or stop region screen recording
hyshot longshot            # Start or stop scrolling screenshot capture
hyshot external <name>     # Run a configured external tool on a selected region
```

### Recommended Hyprland Keybindings

Two shortcuts cover the full Snipaste-style workflow:

```conf
bind = SUPER, S, exec, hyshot
bind = SUPER SHIFT, S, exec, hyshot pin
```

### Smart Capture Keyboard Controls

| State | Keys | Action |
| :--- | :--- | :--- |
| Before selection | `F` / `Ctrl+A` | Select full monitor |
| Before selection | `C` | Copy cursor pixel hex color |
| Before selection | `P` / `G` / `,` | Pin clipboard / Open Gallery / Open Settings |
| After selection | `1`..`0`, `X` | Toggle Rectangle, Ellipse, Arrow, Line, Freehand, Highlight, Mosaic, Blur, Text, Step Badge, Eraser |
| After selection | `Ctrl+Z` / `Ctrl+Y` | Undo / Redo |
| After selection | `P` / `R` / `L` | Pin selection / Start Recording / Start Longshot |
| After selection | `Enter` / Double-click / `Ctrl+C` | Copy annotated capture to clipboard |
| After selection | `Ctrl+S` | Save to disk and copy to clipboard |
| After selection | Arrow keys (`Shift` = 10px) | Nudge selection bounds |
| Any time | Right-click / `Esc` | Step back (cancel tool, clear selection, or close) |

## Configuration

Hyshot reads `~/.config/hyshot/config.toml` and persists per-tool remembered brush widths and colors separately in `~/.config/hyshot/editor-state.toml`. You can edit settings visually via `hyshot settings` or directly in TOML. See [config.example.toml](config.example.toml) for a complete documented template.

```toml
[paths]
screenshots_dir = "~/Pictures/Screenshots"

[capture]
notification = true
notification_timeout = 3000
file_type = "png"
jpeg_quality = 100
png_level = 6

[editor]
active_tool = "Rectangle"
marker_pen_straight_mode = true
auto_deactivate_tool_after_draw = false
exit_after_copy = false
exit_after_save = false

[longshot]
fps = 24
sad_threshold = 8.0
max_skip = 6
target_overlap = 0.3
after_save = "save" # "save" | "copy" | "edit" | "open"

[record]
save_dir = "~/Videos/Screenrecords"
format = "webm"     # "webm" | "mp4" | "gif" | "mkv"
quality = "balanced" # "compact" | "balanced" | "high"
fps = 30
hide_cursor = false
audio = false
after_save = "save" # "save" | "copy" | "open"

[external.ocr]
command = "tesseract {path} stdout -l chi_sim+eng"
```

## Architecture

See [doc/ARCHITECTURE.md](doc/ARCHITECTURE.md) for the workspace layout, Wayland surface contracts, fractional-DPI scaling math, session safety invariants, and verification commands.

## License

Hyshot is distributed under [GPL-3.0](LICENSE.md). When distributing binaries, make the corresponding source available under the same license.
