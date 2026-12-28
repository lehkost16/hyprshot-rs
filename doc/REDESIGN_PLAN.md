# Slate Deep Redesign Execution Plan (M1–M4)

Goal: Replace the remaining "screenshot workbench + bolted-on sticky note" architecture with a true **Desktop Ephemeral Stage** core across domain models, floating card engine, Hub information architecture, tray, and CLI.

## Hard Constraints

- Do **NOT** modify `patches/gpui-0.2.2` or `patches/xattr-0.2.3`.
- Do **NOT** add any new crates.io dependencies (keep `--offline` builds working).
- Preserve exact **1:1 physical-pixel accuracy** under fractional scaling (`1.25x` / `1.5x` / `2.0x`) in capture, image cards, and longshot overlays.
- Preserve GPUI Wayland rounded-corner invariant: omit outer `.shadow()` on `size_full()` transparent roots and match concentric inner corner radii.
- Do **NOT** touch `SUPER + N` / `SUPER + SHIFT + N` in `~/.config/hypr/keybinds.lua`.
- Do **NOT** add legacy `hyshot` compatibility or fallback code.
- Do **NOT** run `sudo`; provide **`fish`** shell commands for packaging/install steps.

---

## M1 — Unified Domain, Config & Stage IPC (`slate-core`, `slate-ui`, `src/config.rs`)

### 1.1 `StageCatalog` & unified `StageItem` (`crates/core/src/stage.rs`)
- Expand `StageItemKind` to `Image`, `Video`, `Note`, `Palette` (or keep `Qr` if referenced).
- Wire `StageItem` as the unified timeline record across media and notes (`id`, `kind`, `title`, `subtitle`, `updated_at`, `pinned`, plus lightweight payload metadata).
- Add a lightweight pure-Rust `StageCatalog` aggregator combining media items + `note_store::list_sticky_notes()` sorted descending by `updated_at` (no database dependency).
- Add unit tests verifying mixed-kind sorting, search filtering, and kind filtering.

### 1.2 `[stage]` configuration section (`crates/ui/src/config.rs`, `src/config.rs`)
- Add `StagePreferences` (serde `#[serde(default)]`):
  - `default_tint: String` (default `"Paper"` or normalized `NoteTint` key)
  - `default_font_size: f32` (default `14.5`, clamped `12.0..=22.0`)
  - `default_opacity: f32` (default `1.0`, clamped `0.35..=1.0`)
  - `default_monospace: bool` (default `false`)
  - `auto_format_clipboard: bool` (default `true`)
- Expose `pub stage: slate_ui::StagePreferences` on `Config` in `src/config.rs` (with comment section in `Config::add_comments`) and mirror it in `HubConfig` (`crates/hub/src/model.rs`).

### 1.3 Generalized `stage.sock` IPC (`crates/core/src/stage.rs`)
- Upgrade `StageIpcCommand` / socket path from `stage-note.sock` to `stage.sock` supporting:
  - `Reload`
  - `Append { text: String }`
  - `ActivateTab { id: String }`
  - `Close`
  - `PinClipboard`
  - `FocusHub`
- Keep `#[cfg(unix)]` roundtrip unit test updated for the new variants and `stage.sock`.

### M1 Verification Gate
```fish
cargo fmt --all --check; and cargo clippy --workspace --all-targets --offline -- -D warnings; and cargo test --workspace --locked --offline
```

---

## M2 — Unified Stage Card Engine & Cross-Modal Conversion (`slate-stage`)

### 2.1 Shared `StageCardShell` (`crates/stage/src/shell.rs`)
- Extract common transparent floating card chrome shared by `image_card` and `note_card`:
  - Concentric outer/inner corner radius helpers without outer root shadow (prevents square corner clipping on Wayland).
  - Shared HiDPI scale/opacity helpers.
  - Shared drag-out hook (`slate_ui::drag::stage_and_begin_image_drag`).
  - Shared shortcut convention constants (`Esc` close/collapse, `Ctrl+Q` QR card, `Ctrl+Shift+C` copy card image).

### 2.2 Wire `[stage]` defaults into `note_card`
- Pass `StagePreferences` (or load via `config::Config`) when creating/seeding blank cards or resetting note workspace defaults so Hub settings take effect immediately.

### 2.3 Cross-modal bridges (Image Card ↔ Note Card)
- **Image Card → Note Card**: From inline OCR results inside `image_card/view.rs`, add a one-click `"转为便贴卡"` action (opens formatted note tab or ephemeral pin card via `seed_sticky_workspace` + `slate note --tab` or detached `slate pin --text`).
- **Note Card → Image Card**: From `note_card` actions menu, add `"在图片卡中标注"` (render current card via `slate_ui::renderer::render_text_card` to a staged PNG in `$XDG_RUNTIME_DIR/slate/handoff/` and spawn `slate edit <path>`).

### 2.4 Clean naming
- Provide clean domain names (`ImageCardView` / `NoteCardView` aliases or direct renames across `crates/stage/src/`) without breaking crate public contracts unnecessarily.

### M2 Verification Gate
```fish
cargo fmt --all --check; and cargo clippy --workspace --all-targets --offline -- -D warnings; and cargo test --workspace --locked --offline
```

---

## M3 — Stage-First Hub Redesign (`slate-hub`, `src/hub/mod.rs`)

### 3.1 Navigation & Routes (`crates/hub/src/view/sidebar.rs`, `view/mod.rs`)
- Rename the 4 navigation pillars to match Slate's Desktop Ephemeral Stage positioning:
  1. `工作台` (`Route::Stage` — default home)
  2. `暂存库` (`Route::Vault` — unified media + notes count `recent_items.len() + sticky_notes.len()`)
  3. `工坊` (`Route::ToolOcr | Route::ToolColor | Route::ToolQr`)
  4. `设置` (`Route::Settings`)

### 3.2 Stage Home (`crates/hub/src/view/overview.rs`)
- Reorder hero action strip to lead with Slate's core stage verbs:
  1. **`贴浮卡 (P)`** (`HubAction::PinClipboard`, primary accent CTA)
  2. **`工作便贴 (N)`** (`HubAction::StickyNote`)
  3. **`智能采集 (S)`** (`HubAction::SmartCapture`)
  4. **`录屏 / 长图 (R / L)`**
- Replace the screenshot-only home grid with:
  - Active sticky notes strip (click to open tab or tear off as independent floating card).
  - Unified recent `StageItem` feed mixing images, videos, and sticky notes sorted by `updated_at`.

### 3.3 Stage Vault (`crates/hub/src/view/gallery.rs` → `crates/hub/src/view/vault.rs`)
- `全部` tab displays the **mixed unified timeline** (`StageItem` = notes + images + videos, sharing one search bar).
- Filters: `全部` / `便贴` / `图片` / `视频`.
- Unified right-hand inspector supporting both:
  - Media items (dimensions/preview, edit, pin, OCR, copy, open, delete)
  - Note items (full formatted preview, tear-off independent pin, open in working note, append clipboard, copy card image, copy text, delete).

### 3.4 Settings (`crates/hub/src/view/settings.rs`)
- Add `舞台与浮卡` section (`SettingsSection::Stage`):
  - `常规` · `舞台与浮卡` · `采集与录屏` · `OCR` · `自定义`
- Edit `[stage]` preferences (`default_tint`, `default_font_size`, `default_opacity`, `default_monospace`, `auto_format_clipboard`) and persist cleanly to `~/.config/slate/config.toml`.

### 3.5 Hub Bridge (`src/hub/mod.rs`)
- Wire `StagePreferences` into `HubConfig` load/save and construct `StageCatalog` items for `HubRuntimeStatus`.
- Support new `HubAction` variants cleanly if needed (e.g., tear-off note, append clipboard to note, annotate note card image).

### M3 Verification Gate
```fish
cargo fmt --all --check; and cargo clippy --workspace --all-targets --offline -- -D warnings; and cargo test --workspace --locked --offline
```

---

## M4 — Entrypoint, Tray, CLI & Final 1.0 Package (`src/cli.rs`, `src/platform/linux/tray.rs`, `packaging/PKGBUILD`)

### 4.1 CLI Polish (`src/cli.rs`)
- Add `#[command(version)]` on `Args` so `slate --version` prints `slate 1.0.0`.
- Add `#[command(alias = "stage")]` on `Studio` and `#[command(alias = "vault")]` on `Gallery` so `slate stage` and `slate vault` work naturally alongside existing verbs.

### 4.2 Tray Menu Reordering (`src/platform/linux/tray.rs`)
Reorder menu items into 3 clear Slate groups separated by dividers:
1. **桌面舞台**：贴剪贴板浮卡 · 工作便贴 (显示/收起) · 追加剪贴板到便贴 · 新建空白便贴
2. **屏幕采集**：智能截图 · 区域录屏 · 滚动长图 · 屏幕取色 · 文字识别 (OCR) · 扫码识别 (QR)
3. **中枢**：打开 Slate 工作台 · 暂存库 · 偏好设置 · 退出托盘

### 4.3 Final Build & Package
```fish
cargo fmt --all --check
and cargo clippy --workspace --all-targets --offline -- -D warnings
and cargo test --workspace --locked --offline
and cd /home/nana/Projects/personal/slate/packaging
and makepkg -f
```
Deliver install command in **`fish`**:
```fish
sudo pacman -U /home/nana/Projects/personal/slate/packaging/slate-1.0.0-1-x86_64.pkg.tar.zst; and begin; pkill -x slate; or true; slate tray >/dev/null 2>&1 &; disown; end
```
Verify `slate --version` outputs `slate 1.0.0` and perform live Hyprland verification of Stage Home, Vault mixed feed, `舞台与浮卡` settings, Image↔Note conversion, and the reordered tray menu.
