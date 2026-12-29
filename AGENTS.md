# Kino Project Rules

## UI Icons (Google Material Symbols Rounded)

- Always use **Google Material Symbols Rounded** (`assets/fonts/MaterialSymbolsRounded.ttf`, `opsz=24, wght=400, FILL=0, GRAD=0`) rendered via `draw_material_icon` in `src/ui.rs` for every UI and OSD icon.
- Never hand-draw custom vector icon shapes (`rect_stroke`, `circle_stroke`, `line_segment`, etc.) when adding UI or OSD icons — keep visual consistency strictly tied to Google Material Symbols Rounded. (The only intentional exceptions are the animated play/pause morph `draw_morph_play_pause` and the Kino emblem.)
- Because `assets/fonts/MaterialSymbolsRounded.ttf` is a lightweight subset of the font, whenever you introduce a new icon codepoint:
  1. Regenerate `assets/fonts/MaterialSymbolsRounded.ttf` from the Google Fonts CSS API (`https://fonts.googleapis.com/css2?family=Material+Symbols+Rounded:opsz,wght,FILL,GRAD@24,400,0,0&icon_names=...`) with a non-WOFF2 User-Agent so it returns a TTF.
  2. Verify programmatically that **all** existing codepoints used in `src/` are still present in the updated TTF before replacing the file.
- Keep icons and adjacent text optically centered and aligned on the same horizontal centerline using `draw_material_icon` (`paint_ink_centered_text`) and `paint_cap_centered_text`, matching optical ink height (~10–12 px for OSD toasts).

## Dynamic Shortcut Tooltips

- Never hardcode keyboard shortcut labels in `.on_hover_text(...)` tooltips (e.g. `"Settings (,)"` or `"Fullscreen (F)"`).
- Always derive shortcut hints dynamically from `self.settings.shortcuts` via `format_tooltip_with_shortcut`, `format_tooltip_with_pair`, or `format_shortcut_display`, so rebinding or unbinding any shortcut under **Settings → Shortcuts** updates every hover tooltip immediately.
