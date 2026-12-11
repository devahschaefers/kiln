# gpui-kit projection (PLAN step 5.4)

`kiln_ui::install_with(theme, InstallOptions { project_gpui_kit: ProjectGpuiKit::Yes }, cx)`
projects the app's kiln `Theme` onto gpui-kit's own theme (`gpui_component::Theme`), as
docs/theme-api.md §2 lays out: `Theme::change(mode)` first, then one `Theme::update` for
colours, fonts and `cursor_blink`. `font_size` stays 16 (the root's rem size), and
`gpui_base::Theme` is never written: `Theme::update` ends in `sync_base`, which rebuilds it.
This step turns it on in both apps (two commits, one per app).

## Summary

- **What gpui-kit draws in these apps is small.** Neither app uses a gpui-component widget.
  Both use gpui-base's `Input` (and Flint its `Textarea`), plus Flint's `TextView` /
  `SelectableText` for mail bodies, all inside gpui-kit's `Root`. Of those, only the inputs
  read colours the app doesn't set itself: **placeholder, caret, selection**, plus the
  **textarea scrollbar** (Flint only).
- **Today those come from gpui-kit's default *light* theme** (`gpui_kit::init` runs
  `Theme::change(Light)`), in two dark apps: a near-black caret (`#0a0a0a`, invisible on
  Flint's `#151515`), a whitish selection veil (`#f5f5f5` at 0.4) and `#737373` placeholders.
- **Under projection** they follow the app's palette: caret `fg` (STRONG `#dddddd`),
  selection `accent` at 0.4 (ACCENT `#6f9df0`), placeholder `fg_muted` (DIM `#999999`),
  and the textarea scrollbar takes gpui-kit's *dark* scrollbar colours.
- **Visible changes:** Flint's caret appears; selections in every field turn from grey to
  blue; placeholders get brighter (`#737373` → `#999999`); Flint's textarea scrollbar thumb
  goes from `#a3a3a3` to `#525252`. Markify's caret (hearth's own) does not change.
- **Mapping choices:** none of §2's mapping was changed. Two per-app adjustments, both for dev
  runs only: each app holds its caret still through `motion.caret_blink = false` (Markify
  used to write `gpui_base::Theme` directly for this; Flint had no still caret, and now that
  its caret is visible a blinking one makes focused captures non-deterministic).
- **Baseline** (re-run 2026-12-10 against main `260818a`): 8 of the 32 manifest screens change,
  all placeholders only: Flint `compose`, Markify `library`, `library-albums`, `library-300`,
  `liblist-portrait-300`, `palette`, `palette-300`, `palette-900x600`. The other 24 are identical.

## Where gpui-kit's theme reaches (both apps)

gpui-component's `Theme` reaches the screen in these ways; the apps' own views read none of
it (they paint from their own consts and `kiln_ui` looks).

| gpui-kit surface | what it reads | used by |
|---|---|---|
| gpui-base `Input` / `Textarea` text | the inherited text style (the app's `text_color`, `text_size`) | both |
| … placeholder | `InputEditorStyle.muted_foreground`, unset → Base token `muted_foreground` ← component `muted_foreground` | both |
| … caret | `InputEditorStyle.caret`, unset → the resolved foreground ← component `foreground` (component's `caret` is **not** read by gpui-base) | Flint (Markify hides it, below) |
| … selection | `InputEditorStyle.selection`, unset → component `accent` at alpha 0.4; painted only in the active window | both |
| … caret blink | Base `cursor_blink` ← component `cursor_blink` | both (Markify's caret reads it too) |
| … background, border | only for line numbers, indent guides and inline completions | neither (not drawn) |
| `Textarea` scrollbar | Base `ScrollbarTheme` ← component `scrollbar` (track), `tokens.scrollbar_thumb[_hover]` (thumb), `radius`, `scrollbar_mode` | Flint |
| `Root` surface | component `font_family`, `tokens.background`, `foreground`; rem size from `font_size` | both, but the app's `root_frame` fills the window over it with its own bg, fg and font |
| `window_border()` (Linux client decorations only) | `is_dark()` for its border colour | neither on macOS; not drawn on Xvfb |
| `TextView` (Flint mail HTML) | an explicit `TextViewStyle` from Flint; only `paragraph_gap` (`rems(0.75)`) and the code-block syntax highlighter come from gpui-kit | Flint; rem size unchanged, highlighter only for fenced code with a language (none in the demo mailbox) |
| `SelectableText` (Flint plain mail) | explicit `selection_color(ACCENT 0.3)` | Flint; unchanged |
| `TextSelection` (Flint rendered HTML mail) | painted by Flint (ACCENT 0.3) | Flint; unchanged |

Markify's hearth `Caret` sets `InputEditorStyle { caret: transparent-but-set }` on every
field, hiding gpui-base's one-pixel caret, and paints its own 2 pt ACCENT caret; it reads
only the Base `cursor_blink`.

## Values today and under projection

Both apps map their palettes the same way (hearth's consts are Flint's), so one column
serves both. "Today" is what `gpui_kit::init` leaves (its default light theme), read back
from a TestAppContext; "projected" is the kiln palette role per §2.

| component field | today (default light) | projected | from (kiln role ← app const) |
|---|---|---|---|
| `mode` | Light | Dark | `appearance` |
| `foreground` | `#0a0a0a` | `#dddddd` | `fg` ← STRONG |
| `muted_foreground` | `#737373` | `#999999` | `fg_muted` ← DIM |
| `accent` | `#f5f5f5` | `#6f9df0` | `accent` ← ACCENT |
| `primary` / `primary_foreground` | `#171717` / white | `#6f9df0` / `#10131a` | `accent` / `on_accent` |
| `background` | `#ffffff` | `#151515` | `surface` ← BG |
| `popover` (Base `surface`) | `#ffffff` | `#1d1d1d` | `overlay` ← POPOVER |
| `border` | `#e5e5e5` | `#262626` | `border` ← LINE |
| `danger` | `#ef4444` | `#e06c6c` | `danger` ← DANGER |
| `ring` | `#a3a3a3` | `#6f9df0` at 0.6 | `focus_ring` |
| `caret` (component inputs only) | `#0a0a0a` | `#ffffff` | `caret` ← INK |
| `selection` (Base token; TextView default, SelectableText default) | `#55a0fc` at 0.3 | `#6f9df0` at 0.3 | `selection` |
| `font_family` / `mono_font_family` | `.SystemUIFont` / platform mono | Helvetica Neue / Menlo | `fonts` |
| `font_size` | 16 | 16 (kept) | — |
| `cursor_blink` | 500 ms | 500 ms (steady in dev runs) | `motion.caret_blink` |
| `scrollbar` (track) | `#fafafa` at 0 | `#171717` at 0 | not projected: gpui-kit's dark theme |
| `tokens.scrollbar_thumb` / `_hover` | `#a3a3a3` at 0.9 / 1.0 | `#525252` at 0.9 / 1.0 | not projected: gpui-kit's dark theme |
| `radius` (scrollbar thumb) | 6 | 6 | not projected |
| `scrollbar_mode` | the platform's (Hover on Xvfb) | unchanged | not projected |

So what each surface shows:

| surface | today | projected |
|---|---|---|
| input placeholder | `#737373` | `#999999` (DIM) |
| input caret (Flint) | `#0a0a0a`, 1 px | `#dddddd` (STRONG), 1 px |
| input caret (Markify) | hearth's ACCENT caret | unchanged |
| input selection | `#f5f5f5` at 0.4 | `#6f9df0` at 0.4 |
| textarea scrollbar thumb (Flint) | `#a3a3a3` at 0.9 | `#525252` at 0.9 |

## Per app

### Flint

| screen / state | gpui-kit widget | fields | change under projection |
|---|---|---|---|
| Search sheet field (`search.rs`) | `Input` | placeholder, caret, selection, blink | caret visible; selection blue; placeholder "Search mail…" brighter |
| Compose To, Subject (`compose.rs`), incl. To with contact suggestions open, files attached or dragged over | `Input` | same | same |
| Compose body (`editor.rs` `editor_surface_fill`) | `Textarea` | same + scrollbar | same; thumb darker |
| Thread reply (`thread.rs`, `editor_surface`) | `Textarea` (auto-grow 4–18 lines) | same + scrollbar | same |
| Settings account form (`settings.rs`) | `Input` (one masked) | placeholder, caret, selection | same |
| Settings signature (`settings.rs`) | `Textarea` (auto-grow 2–8) | same + scrollbar | same |
| Thread body | `TextView`, `SelectableText`, Flint-painted `TextSelection` | explicit styles | none |
| Window | `Root` | bg, fg, font, rem | none (covered; rem 16 kept) |

### Markify

| screen / state | gpui-kit widget | fields | change under projection |
|---|---|---|---|
| Search page field (`pages.rs`, `app.rs` `SearchState`, both scopes) | `Input` + hearth `Caret` | placeholder, selection, blink | selection blue; placeholder brighter; caret unchanged |
| Command palette (`palette.rs`) | `Input` + `Caret` | same | same |
| Library filter (`library.rs`) | `Input` + `Caret` | same | same |
| Every scrolling page | GPUI `overflow_y_scroll` | — | none: Markify draws no gpui-kit scrollbar (it has no `Textarea`; a single-line `Input` has none) |
| Window | `Root` | bg, fg, font, rem | none |

## Choices

- **Caret follows `fg`, not the palette's `caret` role.** gpui-base reads no caret colour
  from the theme; it uses the resolved foreground unless an input sets
  `InputEditorStyle.caret`. Flint's `caret` role is INK (`#ffffff`), its `fg` STRONG
  (`#dddddd`); both read well on BG, so §2 stands and nothing per input is set. (Before,
  Flint's caret was `#0a0a0a` on `#151515`: effectively invisible.)
- **Selection is `accent` at 0.4,** gpui-base's rule. Flint selects mail text at ACCENT 0.3,
  so a field's selection is a shade stronger than a mail body's. Readable (STRONG text on
  about `#394b6d`); left as §2 has it. Setting `InputEditorStyle.selection` per input would
  match it exactly.
- **Placeholders become DIM (`#999999`),** from `#737373`: §2 maps `muted_foreground` to
  `fg_muted`. They stay clearly fainter than typed text (STRONG/INK), so this is not wrong,
  but it is the most visible change, and it makes Flint's compose "To"/"Subject"
  placeholders brighter than the "From" label beside them. If the owner prefers the old
  weight, the per-app fix is `InputEditorStyle.muted_foreground = fg_subtle` (LABEL
  `#707070`) on each field; mapping `muted_foreground` to `fg_subtle` in kiln-ui instead would
  also dim `TextView`'s muted text for any app that uses the default.
- **Scrollbar colours are not projected.** They come from gpui-kit's dark theme once the
  mode is Dark: a `#525252` thumb on Flint's `#151515`–`#1d1d1d`, which is what macOS's own
  dark scrollbars look like. The kiln palette has no scrollbar role; adding one is a theme-api
  change, not needed for this step.
- **Dev runs hold the caret still through the theme** (`motion.caret_blink = false` when
  `MARKIFY_SHOT`/`MARKIFY_OPEN`, or in Flint debug builds `FLINT_OPEN`/`FLINT_SHOT`).
  Markify did this by writing `gpui_base::Theme::global_mut(cx).cursor_blink`, which §2
  forbids (any later `sync_base` undoes it). Flint had no still caret; with projection its
  caret is visible, and a blinking one never lets a capture of a focused field settle.
  Release builds and normal runs blink as before (500 ms).

## Renders

Re-run on 2026-12-10, after `projection` was merged with main (branch `projection-update`):
main `260818a` against `projection-update`. Each was built once and rendered back to back on a
private display (`:93`, `RENDER_SCALE=2`, so pixel coordinates are twice the points). States
with a focused field were driven with xdotool: `windowfocus`, typing, `shift+Left` or
`shift+Home` for a selection, and a hover over the textarea's scrollbar track. xdotool focus
makes the window active, which gpui-base needs before it paints a selection or a blinking
caret. The first run (main `31d97c2`, 2026-12-06) found the same changes on the screens that
existed then.

The PNGs and `index.md` (every screen, one line each) are in
`/mnt/hdd/devah-home/kiln-review/projection/`:
- `baseline/` and `states/` hold `<screen>.{main,proj}.png`, plus `<screen>.sbs.png` (main
  left, projection right, cropped to the change) and `<screen>.diff.png` (changed pixels in
  red), for every pair that differs.
- `overview-*.png` are contact sheets of all the side-by-sides.
- `work/` holds the scripts (`states.sh`, `run.sh`, `collect.py`), the lists (`baseline.tsv`,
  `states.tsv`) and the raw renders.

Main's Flint caret blinks in dev runs, so its focused states never held still (render.sh
exit 8; the last frame is kept). In those frames main's caret is `#0a0a0a`, whether it was on
or off.

### Baseline (32 screens in docs/baseline/screens.tsv, plus 5 newer Flint screens)

24 of the 32 are identical. 8 differ, all placeholders only (`#737373` → `#999999`, max
channel delta 38):

| screen | what changed |
|---|---|
| flint `compose` | "To", "Subject", "Write something..." placeholders |
| markify `library`, `library-albums`, `library-300`, `liblist-portrait-300` | the "Filter" placeholder |
| markify `palette`, `palette-300`, `palette-900x600` | "Go to, play, queue…" placeholder (hearth's caret unchanged) |

Flint screens added since 2026-12-06 that are not in the manifest: `compose-attach`,
`compose-attach:big` and `compose-drop:hover` differ the same way (placeholders only).
`compose-to:da` (the contact suggestions cover the placeholders) and `draft-files` (every
field is filled) are identical.

### Focused fields, selections, scrollbars (31 states)

Every pair that changed, and why:

| state | change | cause |
|---|---|---|
| flint `search-empty-focus` | caret appears; "Search mail…" brighter | caret `fg`; placeholder `fg_muted` |
| flint `search-caret` ("garden", end) | caret appears | caret `fg` |
| flint `search-selection` ("party" selected) | selection grey → blue; caret appears | `accent` 0.4; `fg` |
| flint `compose-to-caret` | To caret appears; three placeholders brighter | as above |
| flint `compose-to-selection` | To selection grey → blue; Subject/body placeholders brighter | as above |
| flint `compose-to-typed` ("da", contact suggestions open) | To caret appears | caret `fg` |
| flint `compose-to-typed-selection` ("dana" selected, suggestions open) | selection grey → blue; placeholders brighter | as above |
| flint `compose-body-selection` | body selection grey → blue; To/Subject placeholders brighter | as above |
| flint `compose-body-scroll-z1` | caret; To/Subject placeholders brighter (no scrollbar on screen at this zoom) | as above |
| flint `compose-body-scroll-z2` (zoom ×2.0) | scrollbar thumb `#a3a3a3` → `#525252`; caret; placeholders | gpui-kit dark scrollbar; as above |
| flint `compose-attach` (focused), `compose-attach-big`, `compose-drop-hover` | Subject caret (focused one); placeholders brighter | as above |
| flint `draft-files` (focused) | body caret appears | caret `fg` |
| flint `settings-signature-selection` | selection grey → blue; caret appears | as above |
| flint `settings-signature-scroll-z1` | thumb darker; caret appears | as above |
| flint `settings-account-form` (Add iCloud account) | email caret appears; the three placeholders brighter (incl. the masked password's) | as above |
| flint `settings-account-typed` | email selection grey → blue; two placeholders brighter | as above |
| flint `reply-focus` | reply caret appears; "Reply to Dana…" brighter | as above |
| flint `reply-selection` | selection grey → blue; caret appears | as above |
| markify `search-empty-focus`, `libsearch-focus` | placeholder brighter | `fg_muted` |
| markify `search-selection`, `search-selection-z2` | selection grey → blue | `accent` 0.4 |
| markify `palette-focus`, `palette-z2` | placeholder brighter | `fg_muted` |
| markify `palette-selection` | selection grey → blue | `accent` 0.4 |
| markify `libfilter-focus` | "Filter" brighter | `fg_muted` |
| markify `libfilter-selection` | selection grey → blue | `accent` 0.4 |

Identical: markify `liked-scrolled-z1` and `liked-scrolled-z2` (wheel-scrolled with the
pointer over the list; Markify has no gpui-kit scrollbar). In every Markify pair the caret
(hearth's, ACCENT, 2 pt) is pixel-identical.

No change was found that projection doesn't explain. In each diff image the red pixels are
only placeholders, carets, selections and the textarea scrollbar thumb.
