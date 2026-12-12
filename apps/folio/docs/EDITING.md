# Folio: marking up PDFs (design)

The owner: "add some editing features… make sure they don't overwhelm the UI. I need to be able
to add text and signatures most of all, but any editing features that usually come with a PDF
viewer should probably also be included."

Three milestones: **M1** (this note's subject) edit mode, text boxes, signatures, undo/redo,
saving. **M2** highlight/underline/strike-through on a selection, freehand ink, shapes, notes.
**M3** filling AcroForm fields, page rotate/delete/reorder. Everything below is shaped so M2 and
M3 slot in without rework; how is said at the end.

## 1. UI: reading stays as it is

- **One toggle.** A Markup button in the toolbar's right group (a pen, in Folio's icon-button
  style, accent-tinted while on), ⇧⌘A / Ctrl+Shift+A (free in `app.rs`; Preview's key). View ▸
  Show Markup and Edit ▸ Undo/Redo name it in the menus. Nothing else is added to the chrome.
- **One strip.** Markup on shows a small floating pill centred under the toolbar, over the
  pages (it doesn't push the pages down, so turning Markup on re-lays-out and re-renders
  nothing). M1's strip, in groups split by hairlines:

  `[ Select | Text | Sign ▾ ]  [ ↶ | ↷ ]`

  M2 adds a group after the first (`Highlight Underline Strike | Ink | Shapes ▾ | Note`), M3 a
  `Pages ▾` group. Each tool is a 30×28 icon button with a tooltip and its key, as in the
  toolbar; the pill is a `pill_bg`/`toolbar_bg` card with the popover shadow.
- **Markup off** hides the strip and the selection; the edits stay on the pages (they're drawn by
  pdfium like any annotation, see §3). Text selection, links, find and Ask work as before when
  Markup is off. With Markup on and the Select tool, a press on an edit grabs it and a press
  elsewhere selects text as usual; the Text and Sign tools place things.
- **Text.** Text tool, click: a text box at the click, with the caret in it. Type; Return makes
  a new line (lines are the reader's, nothing wraps: Fill & Sign's model, so what's typed is
  where it lands). Esc or a click outside finishes it; an empty box goes away. Click a box to
  select it (a thin accent frame, corner handles); drag to move; drag a corner to resize, which
  scales the text (size follows); double-click (or Return) to edit the words. A small popover
  above the selected box: five sizes (9, 11, 14, 18, 24 pt), five colours (near-black, blue,
  red, green, grey), Delete. Delete/Backspace deletes a selected box.
- **Signatures.** Sign ▾ opens a picker: the saved signatures (most recently used first, each
  with a small × on hover to forget it) and "New Signature…". Choosing one puts it under the
  pointer as a ghost; a click places it (Esc cancels). Placed signatures move, resize (aspect
  kept, from the corners) and delete like text boxes. "New Signature…" opens a sheet with three
  tabs: **Draw** (pointer or trackpad on a baseline pad; Clear), **Type** (the name in a script
  face), **Image** (choose a PNG or JPEG; near-white becomes transparent, the ink is cropped).
  Save keeps it for later documents and starts placing it.
- **Undo/redo** ⌘Z / ⇧⌘Z (Ctrl+Z / Ctrl+Shift+Z) for every edit while the document is open,
  and in the strip.
- **Unsaved.** The title gets a quiet "— Edited" (and macOS's edited dot via the window title,
  which GPUI can't set separately). ⌘S saves in place; ⇧⌘S "Save As…" (it was Save a Copy…:
  with edits it now writes them, and the window follows the new file). Close, quit, the window's
  close button and opening another file with unsaved edits ask: **Save / Don't Save / Cancel**,
  in a Folio sheet (same on every platform, so scripts can drive it). So do the system's own
  quits on macOS (the Dock's Quit, logging out, restarting): see "As built".
- **When editing isn't possible**, the Markup button says why in its tooltip and a press tells
  the reader plainly: a PDF whose author forbids changes ("The author of this PDF doesn't allow
  changes to it."), pages turned in Folio's view (rotation is the view's; marking up turned
  pages is M3's page work), or a document still opening.

## 2. Data model (`folio-core::markup`, no GPUI)

```
Item { id, page, rect: [x0,y0,x1,y1] fractions of the page as shown (page /Rotate applied,
       top-left origin: the space links and text already use), body, nm, from_file }
Body::Text { text, size_pt, color }
Body::Sign(Sig)   Sig::Vector { w, h, paths } (drawn: strokes; typed: filled glyph outlines)
                  Sig::Image { w, h, png }   (RGBA with alpha)
```

- A document's markup is `Markup { lifted, state, undo, redo, saved }`. `lifted[page]` is what
  the file itself holds (Folio's own annotations read back, §4), learnt per page as pages come
  into view with Markup on. `state` holds the pages the reader has touched, each with its whole
  list of items; an untouched page is the file's. Every edit is one `State → State` step:
  `undo`/`redo` are stacks of whole states (items are small; images are `Arc`s), so undo is
  exact by construction and tests compare states. `saved` is the state last saved;
  `dirty = state != saved`, so undoing back to the saved state clears "Edited".
- Text layout is Folio's own, from Inter's metrics (`ttf-parser`): explicit lines, line height
  1.21 em, a box padded 2 pt. The same layout drives the hit-testing, the frame, the editor's
  placement and the glyph outlines written to the PDF, so they agree.
- Typed signatures become outlines when made (Dancing Script, SIL OFL 1.1, shipped in
  `folio-core/fonts/`): the PDF never needs the font, and the result is the same everywhere.
- Drawn strokes are smoothed (midpoint quadratic → cubic Béziers) once, at the end of a stroke.

## 3. pdfium: what's written, and how it's drawn while editing

**Every edit is a Stamp annotation** whose appearance pdfium builds from page objects we append
(`FPDFAnnot_AppendObject`: path objects for text outlines and strokes, an image object for an
image signature, alpha as an SMask). Checked before choosing (probes in this branch's history):
- pdfium won't build an appearance for a FreeText annotation (nothing renders) and, given one
  with a `/DA`, it adds an `/AcroForm` with a broken `/Helv 0 0 R` to the catalog (poppler
  complains). Writing our own FreeText appearance needs font resources `FPDFAnnot_SetAP` can't
  add. So text is a Stamp too, its words in `/Contents` for other apps' comment lists.
- Stamp appearances with paths and an alpha image render the same in pdfium and in poppler
  (`pdftoppm`), including in the encrypted `spec.pdf` after an incremental save.
- Text as outlines: no font is embedded (Inter would add 400 KB per file), every glyph Inter has
  works, and it looks the same in every viewer. The cost: other apps can't edit the words
  (Folio can) and can't select them (they can't select stamp text anyway).

Each annotation carries `/NM (folio-<16 hex>)` and `/FolioEdit (<JSON>)`: the item's body as
Folio needs it to edit it again (text, size, colour; strokes; the typed name). Image pixels are
read back from the stamp's image object (`FPDFImageObj_GetRenderedBitmap`, alpha kept), not
duplicated in the JSON.

**Signatures are annotations, not flattened into the page.** Flattening (writing into the
page's content stream) makes a signature harder to lift off, but pdfium's content regeneration
rewrites page streams Folio didn't author (a risk to every page that gets one), and it would
make signatures uneditable by Folio after saving. An annotation is what Preview and Acrobat's
Fill & Sign write by default, and anyone determined can lift a flattened signature too (it's a
picture either way). Recorded in DECISIONS.md; a "flatten on save" option can come later.

**Drawing.** The render workers apply the markup to their own in-memory copies of the document
(`ToWorker::Markup { doc, page, stamps }`, the page's whole list): they hide the file's own
Folio annotations on that page (the `Hidden` flag, in memory only) and create the stamps. So
pages, previews, thumbnails, night mode, view rotation and Copy Page as Image all show the edits
exactly as they'll be saved, and nothing new is drawn per frame. The app draws only the item
being edited or dragged (GPUI text / paths / image over the page), which the workers leave out
while that lasts; it keeps drawing it until the page's next picture (with the item in it)
arrives, so committing never flickers. Each page has a markup revision: a picture rendered
before the latest revision counts as missing (it's still drawn until its replacement comes, as
night mode's old pictures are), so the scheduler re-renders exactly the touched pages. A
respawned worker is sent every touched page again after it reopens the document.

## 4. Reading back (lifting)

With Markup on, the pages in view are asked for their Folio annotations
(`ToWorker::Lift { doc, page }` → `FromWorker::Lifted { page, items }`: NM, rect, the JSON, image
pixels). Until a page's answer is in, a press there waits for it (a few ms). Annotations made by
other apps aren't touched: they render as before and M1 doesn't edit them.

## 5. Saving

`ToWorker::Save { id, src, out, pages }` goes to one worker (the others keep rendering), which:
1. opens `src` afresh (not its rendering copy), refuses if the document is encrypted and its
   permissions don't allow annotations (bit 6), or `FPDF_GetSecurityHandlerRevision` says a
   handler pdfium can't write;
2. on each touched page removes the file's Folio annotations and creates the stamps;
3. writes with `FPDF_SaveAsCopy`: **incremental** when the cross-reference table is valid
   (`FPDF_DocumentHasValidCrossReferenceTable`): the original bytes stay as they are and a save
   of huge.pdf takes ~30 ms; a full rewrite took 5 s and doubled it to 58 MB. A damaged file
   (pdfium repaired it to open it) is written whole, so the result isn't an update of a broken
   file;
4. fsyncs, closes, then opens what it wrote and checks it: same page count, and each touched
   page holds exactly the stamps sent. Only then does it answer `Saved { ok }`.

The app writes into `<dir>/.<name>.folio-save-<pid>-<n>.pdf` (same directory, so the rename is
atomic), gives it what the original has that a new file wouldn't (attributes, owner, mode: "As
built"), checks that the original hasn't changed on disk since it was opened (device, inode,
size, mtime; if it has, it asks, and a save reads the version shown), renames over it and
fsyncs the directory. Any failure
removes the temporary file and leaves the original untouched. A read-only file or folder is
found before anything is written ("You can't save changes to “x.pdf”: it's read-only." Save
As… / Cancel). After a save the workers keep their copies (already showing the edits); the
state the save started from becomes `saved`, the store's entry follows the new content (its path matches, so
the place, bookmarks and chats stay), and undo history is kept.

Save As writes the same way to the chosen path (never over the open file) and then reopens the
document from there, keeping the place.

## 6. Signatures kept (store v6)

```
CREATE TABLE signatures (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, meta TEXT NOT NULL,
                         png BLOB, w REAL NOT NULL, h REAL NOT NULL,
                         created_at INTEGER NOT NULL, used_at INTEGER NOT NULL);
```
A plain `CREATE TABLE` step (v5 → v6); v3, v4 and v5 stores migrate through it (tests: each
older store opens, keeps every row, gains the table). Nothing is set aside or dropped. At most
24 are kept (the least recently used beyond that go).

## 7. What doesn't change

Find, selection and copy read the page's text (annotations aren't in it). Links, outline,
bookmarks, recents and the Ask panel don't look at annotations. The render pipeline is the same
for documents never marked up: the markup revision is 0 everywhere and the check costs one
comparison per picture. Turning Markup on doesn't move the pages.

## 8. How M2 and M3 fit

- **M2**: highlight/underline/strike are `Body::TextMarkup { kind, quads, color }` built from a
  text selection; pdfium builds their appearances itself (`FPDFAnnot_AppendAttachmentPoints`,
  `GenerateAnnotAP`), so they're real Highlight/Underline/StrikeOut annotations. Ink is a real
  Ink annotation (`FPDFAnnot_AddInkStroke`), shapes are Square/Circle/Line, notes are Text
  annotations with a popup. Each is one more `Body` variant, one more stamp kind on the wire
  (the protocol's `Stamp` grows a `kind`), one more tool in the strip; undo, saving, lifting and
  drawing don't change. Lifting widens to any annotation of those types, so other apps'
  highlights can be edited too.
- **M3**: form fields need the form-fill environment (`FPDFDOC_InitFormFillEnvironment`) in the
  worker and a `Fields` state per page beside the items; their values save through the same
  `Save` (pdfium writes the field appearances). Page rotate/delete/reorder are document-level
  steps in the same `State` (a page order and turns), applied with `FPDFPage_SetRotation`,
  `FPDFPage_Delete` and `FPDF_MovePages` at save, and in the layout meanwhile.

## As built (M1)

Where the build differs from the plan above, and what's left:
- **Menus**: Edit ▸ Undo, Redo, Markup; File ▸ Save, Save As… (Save a Copy… is gone from the
  menus; its dev step stays for `check-files`).
- **Text boxes**: a click with the Text tool opens a box whose first line sits on the click; the
  tool goes back to Select. A click on a box selects it; a click on the selected box types in
  it. One handle, bottom right, resizes (the text's size follows, 4–144 pt). Lines are 1.25 em,
  padding 0.2 em, no kerning (`folio-core::markup::layout_text`); the editor is a GPUI textarea
  in Inter at the same metrics, so the words stay where they were typed when the box is set.
- **Signatures**: no ghost under the pointer: the cursor is a crosshair and a pill says "Click
  where the signature goes". Placed signatures are 40 pt tall, centred on the click; the
  handle resizes them with their proportions kept. Strokes are smoothed with Catmull–Rom (not
  midpoints). Ink colours: black or blue. The pad, the picker's previews and the Type preview
  sit on paper-coloured cards in day and night chrome (a signature is seen as it'll sit on a
  page).
- **Undo** is a list of steps (add / change / remove an item), not whole states; "Edited"
  compares the last step's id with the one saved.
- **Saving**: read-only files say so and open Save As… (no separate sheet). Save As keeps the
  document open at its new path (the workers keep their copies) instead of reopening it.
- **Saving what was asked for, from what's shown** (after the M1 verification):
  - A save records the undo step it starts from and, when it's done, marks exactly that step
    saved: an edit or an undo made while it's written stays "Edited", and quitting asks.
  - The document is kept open read-only from the moment it's opened (`save::Source`, its
    device, inode, size and time noted). Before a save Folio looks at the name: the same file →
    it's read as before; **gone** (moved, renamed, deleted) → "“x.pdf” was moved or deleted"
    and Save As…; **replaced** by another app's save → Save Anyway / Cancel / Save As…, and
    either way the save reads the version shown, copied from the handle to a private file in
    the temporary folder (`0600`, removed when the save ends; portable to the worker process,
    which opens by name, on every platform); **written in place** (the handle itself changed,
    so the version shown is gone) → the same question, saying the edits go onto the file as it
    is now. Messages name the document's file, not the one being written, when it's the
    document that can't be read.
  - Save As to a name without an extension adds ".pdf"; GPUI's chooser takes no file types, so
    it can't add the extension itself or ask about the file that then names: if that file is
    there, Folio asks "“report.pdf” already exists" Replace / Cancel.
  - The rename keeps what it would lose (`save::commit`): on macOS the extended attributes
    (`fcopyfile` with `COPYFILE_XATTR`, not `COPYFILE_STAT`, which would copy the old
    modification time and hide the change from backups, sync and Folio's own check), the
    creation date (`fsetattrlist`, `ATTR_CMN_CRTIME`), the BSD flags (not immutable or
    append-only) and, last, the ACL (`COPYFILE_ACL`: it may forbid what comes after it); on
    Linux the `user.` attributes; everywhere the owner and group where `chown` allows (EPERM
    ignored) and the mode. All of it goes onto the new file *opened*, never by name: by name
    `copyfile` made the new file when it was missing, and the rename then put an empty file
    over the original. The new file must also be the length the worker wrote and checked
    (`Saved::bytes`, never 0) and still be under its name, or nothing is renamed. If the rename
    fails, the ACL is taken off the new file again (its owner always may) so it can be removed.
    A file with other names (hard links) or another user's file asks first (Save Anyway /
    Cancel / Save As…): the rename would leave the other names on the old version, or make the
    file the reader's.
  - A file whose ACL forbids deleting it (`chmod +a "everyone deny delete"`) can't be replaced
    either: a rename over it is a delete, on macOS. It's found before saving (`access` with
    `_DELETE_OK`): "“x.pdf” is protected from being replaced, so Folio can't save over it." and
    Save As…. If it's protected after that check, the rename's EACCES says the same.
  - What a save that never finished left (`.x.pdf.folio-save-<pid>-<n>.pdf` beside it, or a
    private copy) is removed when the document is opened or saved: only those names, only when
    the Folio that made it is no longer running and it's ten minutes old.
- **Quitting**: ⌘Q, File ▸ Quit and the close button reach Folio and ask. On macOS the Dock's
  Quit, logging out, restarting and shutting down send `terminate:`, which GPUI lets through
  (no `applicationShouldTerminate:`; `applicationWillTerminate:` can't refuse). Folio adds
  `applicationShouldTerminate:` to GPUI's delegate class before the app runs (`quit.rs`):
  with edits or a save under way it answers Cancel (a logout is then stopped, and macOS says
  so) and asks in the window; once answered Folio quits itself and is let through. Not
  guardable: Force Quit, SIGKILL, and on Linux a session that ends by SIGTERM or by closing
  the display connection (GPUI has no hook).
- **Signature pictures** follow their EXIF orientation (a phone photo held sideways).
- **Not in M1**: dragging an edit to another page; editing other apps' annotations; a flatten
  option; keeping a hard link's other names or a foreign owner across a save (asked about
  instead); a text box's words selectable in Folio's own text selection.
- **To check on a Mac**: drawing a signature with the trackpad (press-drag) and a mouse; the
  Dancing Script and Inter outlines against Preview's rendering of the saved file; the Save
  As… and Choose Picture… choosers (NSSavePanel / NSOpenPanel); ⌘Q, the red close button, the
  Dock's Quit and a logout asking about unsaved edits (the macOS code is type-checked for
  aarch64-apple-darwin but has never run); Finder tags, comments, the hidden extension, the
  creation date and an ACL kept after a save.
