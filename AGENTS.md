# Hyshot Project Rules

- Read `doc/ARCHITECTURE.md` before changing Wayland surface, scaling, or session logic.
- Do not modify `patches/gpui-0.2.2` or `patches/xattr-0.2.3` unless fixing a confirmed upstream crate defect.
- Preserve 1:1 physical-pixel accuracy under fractional scaling (`1.25x`/`1.5x`/`2.0x`); avoid touching `packaging/` or `config.example.toml` unless required.
