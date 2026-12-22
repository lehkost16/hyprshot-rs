# Hyshot Architecture

Hyshot is a cross-platform native desktop application (Linux Wayland, macOS 14+, and Windows) organized as a Rust workspace. The root binary owns command dispatch, display/compositor queries, configuration persistence, process/session supervision, system tray / menu bar integration, in-process recording, and vertical/horizontal scrolling-screenshot stitching. The shared `hyshot-core`, `hyshot-kernels`, and `hyshot-editor` crates provide immutable pixel documents, pure image/scroll kernels, and GPU-accelerated GPUI interfaces for Smart Capture, inline annotation, floating Pin windows, the recording Control Pill, and the Studio Hub.

## Cross-Platform Backend Matrix

Platform-specific backends are selected at compile time (`#[cfg(target_os = ...)]`) behind matching module interfaces while keeping annotation, OCR, QR, `GifSink` (`gifski`), `LiveStitcher`, and managed media vaults shared:

| Capability | Linux (Wayland) | macOS 14+ (Aqua / Metal) | Windows (Win32) |
| :--- | :--- | :--- | :--- |
| Capture & Displays | `ext-image-copy-capture` / `grim-rs` + `zxdg_output` / Hyprland | `ScreenCaptureKit` (`SCScreenshotManager`) + CoreGraphics | Win32 GDI BitBlt + monitor enumeration |
| Recording (`VideoSink`) | In-process `record-worker` (`LibavSink` VA-API → `libx264` + AAC) & `GifSink` | In-process `AvAssetWriterSink` (`SCStream` H.264 + AAC) & `GifSink` | In-process `record-worker` (`MediaFoundationSink` H.264 / `GifSink`) |
| Longshot Frame Stream | Wayland SHM capture → `LiveStitcher` (`Auto`/`Vertical`/`Horizontal`) | `SCStream` RGBA capture → `LiveStitcher` | Win32 GDI RGBA capture → `LiveStitcher` |
| Input Overlay | `ext-image-copy-capture-v1` cursor session + `evdev` + `layer-shell` | `CGEventTapCreate` + click-through floating GPUI window | `GetCursorPos` + `GetAsyncKeyState` + click-through GPUI window |
| Clipboard & File Drag | `wl-clipboard-rs` + `wl_data_device` | `NSPasteboard` + `NSDraggingSession` | Win32 Clipboard / native editor integration |
| Tray, Hotkeys & Autostart | `zbus` SNI tray, compositor bindings, XDG desktop autostart | `tray-icon` menu bar (`LSUIElement`), `global-hotkey`, `SMAppService` | `tray-icon`, `global-hotkey`, Run registry |
| Managed Data Vault | `~/.local/share/hyshot/media/` | `~/Library/Application Support/hyshot/media/` | `%LOCALAPPDATA%\hyshot\media\` |

## Workspace Topology

```mermaid
flowchart TB
    subgraph Root["Root Binary (hyshot)"]
        CLI["cli.rs & app.rs"]
        STUDIO["capture_studio.rs"]
        HUBB["hub_bridge.rs"]
        TRAY["tray.rs (zbus SNI + DBusMenu)"]
        WORKFLOW["workflow.rs"]
        SESSION["capture_session.rs + process.rs"]
        REC["record/mod.rs"]
        LS["longshot/ (mod, decoder, stitcher, canvas, overlay)"]
        COMP["compositor.rs & utils.rs"]
        CFG["config.rs & editor_state.rs"]
        SAVE["save.rs & external.rs"]
    end

    subgraph Editor["crates/editor (hyshot-editor / GPUI)"]
        CAPUI["capture_ui.rs (Fullscreen Smart Capture)"]
        EDVIEW["ui/editor_view.rs (Editor & Pin Window)"]
        HUBVIEW["ui/hub_view.rs & hub.rs (Studio & Settings)"]
        PILL["control_pill.rs (Floating Control Pill)"]
        ANN["annotations.rs & renderer.rs (tiny-skia + cosmic-text)"]
        THEME["ui/theme.rs & ui/layout.rs & assets/icons/"]
    end

    subgraph Core["crates/core (hyshot-core)"]
        DOC["document.rs (ImageDocument)"]
        GEO["geometry.rs (LogicalRect)"]
    end

    CLI --> STUDIO
    CLI --> HUBB
    CLI --> TRAY
    CLI --> WORKFLOW
    CLI --> REC
    CLI --> LS

    STUDIO --> CAPUI
    STUDIO --> SAVE
    HUBB --> HUBVIEW
    WORKFLOW --> EDVIEW
    REC --> SESSION
    LS --> SESSION
    SESSION --> PILL

    CAPUI --> ANN
    EDVIEW --> ANN
    Editor --> Core
    Root --> Core
```

## Unified Capture & Session Flow

```mermaid
flowchart LR
    START["hyshot (default)"] --> MON["compositor::focused_monitor()\n+ grim-rs output capture"]
    MON --> OVERLAY["CaptureOverlayView\n(app_id: hyshot-capture, fs=2)"]
    OVERLAY -->|"Inline 11 tools\n(pixel-locked)"| OVERLAY
    OVERLAY -->|"Enter / Double-click"| COPY["save::save_image(None)\nBuilt-in clipboard + toast"]
    OVERLAY -->|"Ctrl+S / Save"| SAVE["save::save_image(Some(path))\nWrite file + built-in clipboard + action toast"]
    OVERLAY -->|"P / Pin"| PIN["hyshot pin <handoff.png>\n1:1 DPI EditorView (collapsed)"]
    OVERLAY -->|"R / Record"| REC["record::handle_record\nrecord-worker + Overlay + InputOverlay + ControlPill"]
    OVERLAY -->|"L / Longshot"| LS["longshot::handle_longshot\nlongshot-worker + Overlay + ControlPill -> LiveStitcher"]
    OVERLAY -->|"OCR / External"| EXT["external::run\nTemp PNG -> sh -c -> built-in clipboard"]
    OVERLAY -->|"G / , (top HUD)"| HUB["HubView\nGallery / Settings"]
```

## Wayland Surface Classes

Hyshot uses three distinct GPUI surface configurations so compositor rules never conflict with fullscreen capture or floating overlays:

| Surface | `app_id` | Window Kind & Background | Purpose |
| :--- | :--- | :--- | :--- |
| Smart Capture | `hyshot-capture` | `Fullscreen`, `Opaque` | Covers top bars and docks on Hyprland without being constrained by floating `hyshot` window rules. |
| Editor, Pin & Control Pill | `hyshot` | `PopUp`, `Transparent` | Borderless floating image pins, docked annotation bars, and the `228x44` recording/longshot control pill. |
| Studio & Settings Hub | `hyshot` | `Normal`, `Opaque` (`960x620`) | Main dashboard, media gallery, and graphical settings window. |

| Floating Annotation & Pin (`hyshot`) | Studio & Settings (`hyshot`) | Control Pill (`hyshot`) |
| :---: | :---: | :---: |
| ![Editor Surface](../img/inline-editor.png) | ![Studio Surface](../img/studio-home.png) | ![Control Pill](../img/control-pill.png) |

## Module Map

### Root Binary (`src/`)

- `src/cli.rs` and `src/app.rs`: Command-line parsing and dispatch, including fast-path startup for internal helper processes (`overlay`, `control-pill`, `clipboard-serve`, `notify-wait`, `tray`) without loading full config.
- `src/capture_studio.rs`: Captures the focused output via `grim-rs`, queries Hyprland window candidates for hover snapping, runs `CaptureOverlayView`, and executes the resulting `CaptureOutcome`.
- `src/compositor.rs` and `src/utils.rs`: Resolves monitor geometry and fractional scale (`hyprctl monitors -j` with Wayland `zxdg_output` fallback), process timeouts, and PNG/JPEG/PPM encoding.
- `src/workflow.rs`: Connects host config, remembered tool styles, and focused monitor DPI metadata to `hyshot_editor::run`.
- `src/hub_bridge.rs`: Bridges `Config`, recent media scanning, system tray controls, and dependency health checks into `HubView`.
- `src/tray.rs`: Native Wayland system tray implementing `org.kde.StatusNotifierItem` and `com.canonical.dbusmenu` over `zbus`, plus XDG autostart desktop entry management.
- `src/capture_session.rs` and `src/capture_session/process.rs`: Atomic lockfile (`SessionLock`), pidfd-backed process identity and liveness checks, isolated orphan journals (`record.orphans.json` and `longshot.orphans.json`), safe non-overlapping Control Pill placement (`compute_safe_pill_position`), and Hyprland window positioning.
- `src/record/mod.rs`: Region recording with in-process `record-worker`, `ext-image-copy-capture-v1` + `evdev` click-through input overlay, hidden intermediate files, GIF encoding via `gifski`, and non-clobbering final publish.
- `src/longshot/`: Scrolling screenshot orchestration (`mod.rs`), bounded `ffmpeg` frame decoding (`decoder.rs`), incremental column-SAD stitching with `Auto`/`Vertical`/`Horizontal` modes (`stitcher.rs`), bounded RGB canvas (`canvas.rs`), and `wp_viewporter` 1:1 double-buffered `zwlr_layer_shell_v1` selection border (`overlay.rs`, `OUTER_GAP = 3`).
- `src/config.rs` and `src/editor_state.rs`: Atomic TOML persistence separating explicit preferences (`~/.config/hyshot/config.toml`) from remembered per-tool brush styles (`~/.config/hyshot/editor-state.toml`).
- `src/save.rs` and `src/external.rs`: Built-in Wayland clipboard serving (`wl-clipboard-rs`), gallery-first actionable D-Bus notifications (`notify-rust` via `notify-wait`, actions: `查看画廊` / `删除`), `.desktop` MIME handler launching, and sandboxed temporary-PNG external command execution.

### Shared Crates (`crates/`)

- `crates/core`: `ImageDocument` (immutable `Arc<RgbaImage>` with EXIF normalization and 256 MiB decode ceiling) and `LogicalRect`.
- `crates/kernels`: Pure pixel/codec/scroll kernels including tiled RGB transpose (`scroll::transpose_rgb`) for horizontal longshot stitching.
- `crates/editor`:
  - `annotations.rs` & `renderer.rs`: Grouped annotation model (Standard/Curved arrows, WYSIWYG plain text, unified Shape/Connector/Pen groups) and `tiny-skia` + `cosmic-text` rasterization.
  - `capture_ui.rs`: Fullscreen frozen selection, window snapping, pixel loupe, live selection-local compositing cache, top mode HUD (`截图`/`录屏`/`长图`), and compact unified annotation toolbar.
  - `ui/editor_view.rs` & `ui/layout.rs`: Standalone editor and floating Pin window with DPI-aware 1:1 scaling, scroll zoom, and collapsible toolbars (`PRIMARY_TOOLBAR_WIDTH = 538`).
  - `hub.rs` & `ui/hub_view.rs`: 4-pillar Studio navigation (`开始 · 画廊 · 工坊 · 设置`) with unified `工坊` sub-tabs (`识字翻译 | 取色板 | 码签`).
  - `input_overlay.rs`: High-DPI `tiny-skia` renderer for quadratic-smoothed cursor silk ribbon, optical click ripples, and keyboard-only bottom keycap capsule.
  - `control_pill.rs`: Compact `224x40` recording / `264x40` longshot timer pill with live axis/px telemetry, stop, and cancel actions.
  - `ui/theme.rs` & `assets/icons/`: Xuan-paper & porcelain light preset (automatically adapting to system GTK/Aqua/Win32 dark/light themes) and unified SVG icons embedded via `rust-embed`.

## Key Contracts & Invariants

### Fractional DPI & 1:1 Pixel Pinning

Wayland compositors scale logical surface coordinates by `scale_factor` (for example `1.25` on a `2560x1600` panel running at `2048x1280` logical size).

- During Smart Capture, all inline annotations live in background image pixel coordinates so moving or resizing the selection box keeps strokes pixel-locked.
- In `EditorView` and floating Pin windows, `100%` zoom maps 1 image pixel to 1 physical screen pixel:
  `logical_size = physical_pixels * zoom / display_scale`.
- `workflow.rs` supplies the focused monitor's exact compositor scale upfront to prevent frame-1 size jumps, and `EditorView::render` tracks live `window.scale_factor()` transitions when a window moves across monitors with different DPI scales.
- The local GPUI Wayland patch (`patches/gpui-0.2.2`) ensures `xdg_surface.set_window_geometry` receives logical surface coordinates during interactive resizes.

### Session Isolation & Control Pill Avoidance

- Recording and Longshot maintain independent state files (`record.json`, `longshot.json`) and independent orphan journals (`record.orphans.json`, `longshot.orphans.json`) so one workflow never terminates the other.
- Stale state files whose tracked processes have already exited are detected via `Session::is_any_process_alive()` and cleared before starting a fresh session.
- `compute_safe_pill_placement()` places the Control Pill strictly outside the selected capture region plus its outward overlay border moat, falling back to an adjacent monitor when a capture spans an entire output.
- The Wayland selection border (`src/longshot/overlay.rs`) renders via `wp_viewporter` 1:1 physical-pixel double-buffered SHM with a `3px` logical transparent safety gap outside the capture rect; `StartedCapture::start` maps and settles the border before starting frame capture so compositor `layersIn`/`layersOut` animations never flash into screenshots or recordings.

### Explicit Memory Ceilings & Longshot Stitching

- Longshot decodes the captured stream in two passes: bounded reservoir sampling to detect static top/bottom headers and footers, followed by incremental matching.
- `column_sample()` distributes 9 vertical matching strips across `[10%, 88%]` of frame width so static right-edge scrollbars never poison overlap detection.
- Explicit failure limits prevent runaway allocations: 64 MiB per decoded video frame, 128 MiB for the stitched RGB canvas, and 256 MiB for decoded editor RGBA buffers.

## Verification

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

For end-to-end Longshot stitching verification with `ffmpeg`/`ffprobe`:

```bash
cargo test synthetic_video_pipeline_preserves_dimensions_and_colors -- --ignored
```

Interactive Wayland verification remains necessary for compositor fractional scaling, clipboard ownership, system tray D-Bus menus, and live recording completion.
