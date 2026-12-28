# Slate Notices

Slate (formerly `hyshot`) is a GPL-3.0 Desktop Ephemeral Stage application maintained by lehkost16.

It is a derivative work that integrates and extends the following GPL-3.0 projects:

- `hyprshot-rs` by Andrew Nevsky (vremyavnikuda):
  https://github.com/vremyavnikuda/hyprshot-rs
- `annotator` by lehkost16:
  https://github.com/lehkost16/annotator
- `tinyasr` by dkaraush (GPL-3.0-or-later):
  https://github.com/dkaraush/tinyasr

Slate changes include the 6-crate workspace architecture (`slate-core`, `slate-kernels`,
`slate-ui`, `slate-capture`, `slate-stage`, `slate-hub`), domain-structured host binary
(`src/{capture,stage,hub,platform}`), unified floating cards and structured sticky notes,
Studio Hub and offline OCR/translation/QR/color workshop, recording and longshot
workflows, cross-platform backends, and release packaging.

Copyright notices from upstream contributors remain in force. Slate is distributed
under GPL-3.0; see `LICENSE.md`.
