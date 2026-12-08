# M5 "Delight": critique and plan

Judged from fresh renders of the app as M4 left it (`script/shots looks`: every screen in light,
dark and night at scale 2; paper, thumbnails and the start screen at scale 1; a 420×520 and a
2400×1500 window). Compared with what the best viewers do well, from using them:

- **Preview** (macOS): calm chrome, the document's title in the bar, a View menu with Single
  Page / Continuous / Two Pages, Rotate, Slideshow, smooth animated zoom to fit, page thumbnails,
  window size remembered per document.
- **Acrobat**: every reading mode (single, two-up, cover page), Read Mode and full screen,
  rotate view, a page navigation scrubber, print and Save As.
- **Skim**: presentation mode that just works (full screen, keys page, the chrome gone), notes
  aside: the reader's tool.
- **Sioyek**: keyboard first, fast jumps, a ruler/overview for long technical documents, a
  "portal" to see the reference without losing your place.
- **pdf.js**: page number field, spread modes (none/odd/even), scroll modes (page, vertical,
  wrapped), rotate, presentation mode, a document-properties title, and a toolbar where every
  button has a tooltip.

## What the renders show

**First impression (start screen).** It works but is plain: a small generic sheet, a grey desk,
small type, and a single "Choose a File…". The recent grid shows generic placeholders for two of
six recent files (paper.pdf, images.pdf), which reads as broken. No sense of the app's own
identity; nothing invites the first drop other than a sentence.

**Toolbar.** Says `paper.pdf`, never "Planck 2018 results. VI. Cosmological parameters": the
metadata title is ignored. Hierarchy is flat: twelve controls of one weight; the page field and
zoom read as plain text; tooltips exist for most but not all (zoom −/+ have none; the fit
tooltips say "Ctrl 8" even on macOS). Hover states are there; pressed and keyboard-focus states
are not. There is no place for view options (spreads, rotate, presentation) to live.

**Pages.** The page, shadow and desk are good in light; in dark the shadow disappears into the
desk (pages float flat). Previews turn sharp with a visible *pop*. Zoom steps and fit-width jump
without motion; links, outline, find and Back jump instantly, so the reader loses the thread of
where they went. The page number only shows in the toolbar: while scrolling there's no
indicator near the pages. The scrollbar only scrolls: in a 5,364-page book there's no way to see
where a drag will land.

**Reading modes.** Continuous only. No facing pages (papers and books read two-up on a wide
screen), no rotate (scans come sideways), no presentation or full screen, no single-page
reading.

**Small things.** No Open Recent menu; the window always opens at the same size and place;
arrow keys step without easing; no Save a Copy, no "copy this page as a picture", no print.
On a 420×520 window the toolbar's controls collide with the title; on a 2400×1500 window
fit-width makes a letter page enormous (no sensible reading width).

**Accessibility.** Toolbar buttons can't be reached with Tab; there is no visible focus ring;
contrast has never been measured (ink-subtle on the desk in dark looks low).

**Scale 1.** Hairlines and the 12 px labels are fine; the 13 px icons lose detail. Scale 2 is
crisp (pages map 1:1 to device pixels).

## The plan, by impact

1. **Reading modes** (biggest gap against every competitor)
   - Facing pages: two-up and two-up with a cover, meeting at a spine (a book's look), in the
     continuous column (`Layout` rows).
   - Single page: one page (or spread) at a time, keys and wheel turn pages.
   - Rotate view by quarter turns (the engine renders turned; selection, links, find and Ask
     follow).
   - Presentation: full screen, chrome gone, black surround, each page fitted; arrows, Space,
     Page keys, click to advance; Esc leaves. Chrome comes back on pointer movement and hides
     again.
   - Scrubber: hovering or dragging the scrollbar shows the page number with that page's
     preview, for long jumps.
   - A View menu button in the toolbar holds these, with their shortcuts; the choice is
     remembered per document.
2. **Motion** (judged against frame budgets: none may drop a frame)
   - Preview→sharp crossfade (120 ms) instead of a pop.
   - Animated zoom (fit width / fit page / steps / actual size), 180 ms ease-out, keeping the
     point under the pointer or the middle.
   - Smooth scroll-to for links, outline, find, Back/Forward, Go to Page (glide, capped so
     long jumps don't crawl).
   - A page indicator that fades in while scrolling, near the scrollbar.
   - Panels and bars already slide; the find bar and the page indicator ease in/out too.
   - Reduce motion: a Settings switch (and the system's, where GPUI exposes it) turns all of
     this into instant changes.
3. **Visual system**
   - One scale: spacing 4/8/12/16/24, type 11/12/13/15/19, icons 14/16, radii 6/8/12 in
     `theme.rs`.
   - Toolbar: document title (metadata title, else the file name) with the file name as a
     tooltip; grouped controls (navigation | zoom | view), quieter separators; hover, pressed
     and focus states on every control; every control has a tooltip with its shortcut, the
     right one per platform.
   - Pages: a deeper, softer shadow with a hairline edge in dark so pages sit on the desk.
   - Checked at scale 1 and 2.
4. **First run and start screen**: an app mark, a large drop target that lights up on drag,
   recents with their real first pages (fix the missing thumbnails), keyboard hints.
5. **Small things**: Open Recent (File menu), window size and position remembered, smooth
   keyboard scrolling, a drop highlight over an open document too, Save a Copy…, Copy Page as
   Image, print (if GPUI/Linux allows; else written down why), a reading-width cap on huge
   windows and a compact toolbar on tiny ones.
6. **Accessibility**: Tab reaches every toolbar control with a visible focus ring; contrast
   measured for text and icons in all three looks (a test), fixed where under WCAG AA.

Every existing check and bench stays green, with zero dropped frames. Screenshots go in
`docs/shots/m5/`, with a before/after set for the biggest changes.

## What was delivered

Against the plan above (details and reasons in DECISIONS.md, "M5: delight"; pictures in
`shots/m5/`, with `shots/m5/before/` for the biggest changes):

1. **Reading modes**: all of it. Continuous and single page; two pages and two pages with a
   cover, meeting at a spine; rotate left/right; presentation (full screen, black surround,
   keys and clicks turn, auto-hiding controls); the scrubber with the hovered page's preview
   (fetched even for a page thousands away); the View menu with keys; remembered per document.
2. **Motion**: all of it. Crossfade (140 ms), animated zoom (190 ms, log-space, exact end),
   glides for links, outline, find, history and Go to Page (with a cut for long jumps), the page
   indicator, scrollbar and zoom pill fading, page-turn slides; Reduce motion in Settings and
   `FOLIO_REDUCE_MOTION`. Panels already slid (M2).
3. **Visual system**: the toolbar with the document's own title, grouped and adaptive;
   tooltips with platform keys on every control; pressed and keyboard-focus states; a dark-mode
   page edge. *Not done*: a full spacing/type token table in `theme.rs` (sizes are still
   literals at each call site, though they follow the 4/8/12/16 and 11/12/13/15/19 steps).
4. **Start screen**: the drop card with the app's mark that lights up on drag, the recents bug
   fixed (every card has its first page), the key beside the button. *Not done*: a fuller
   keyboard-hints row.
5. **Small things**: Open Recent, window size and place remembered, keyboard scrolling (already
   smooth), drop highlight over a document, Save a Copy, Copy Page as Image, a reading-width cap
   (Fit Width ≤ 250%) and a compact toolbar. *Print*: not possible with GPUI on Linux without a
   toolkit; written down why.
6. **Accessibility**: Tab reaches every toolbar control with a visible ring, Enter/Space press
   it, Esc returns to the pages; contrast is a test in all three looks and the two secondary
   inks were darkened to pass AA.
