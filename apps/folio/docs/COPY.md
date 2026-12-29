# Copy

Every string Folio shows, and what the clean-up pass (December 2026) did to it. The rule: a
string stays only if the reader needs it at that moment. No hint lines, no explanations of
what is sent, no keyboard hints in sentences (shortcuts live in tooltips and menus). The only
words kept for a guideline are the ones OpenAI's Sign in with ChatGPT UI guidelines ask for
(DECISIONS.md, "Copy").

Before: e772f93 (what the owner ran on the Mac). After: this commit. Screens before and after:
`docs/shots/clean/before/`, `docs/shots/clean/after/`.

## Removed

| Where | Before |
|---|---|
| Ask composer | "GPT-6.2 Sol" label row with "What is sent" link and "Esc stops" |
| Ask composer | "⇧↩ new line" / "Shift+Enter: new line" |
| Ask composer | "Using ChatGPT plan · Manage usage" line under the input |
| Ask panel | First-time card: "When you ask, Folio sends OpenAI {what}, your selection with the text around it and its page numbers, and your question. Nothing is sent before you ask." and its "Hide" |
| Ask panel, empty | "Ask anything about the passage below: what it means, how it connects to the rest, what a term or formula is." |
| Ask panel, empty | "Select text on a page and ask about it, or ask about the whole document." |
| Ask panel, signed out | "Use your ChatGPT plan to ask" + "Sign in with ChatGPT and questions use the usage in your plan. Nothing about this document is sent until you ask." |
| Ask panel, signed out (lapsed) | "Sign in again to keep asking with your plan. Your API key is still set up; Folio won't use it unless you say so." |
| Settings header | "Ctrl+," / "⌘," keycap |
| Settings → Reading | "Pages, zooms and jumps change at once instead of easing." |
| Settings → Ask AI | Fold-out row "Ask AI" with its status ("ChatGPT plan", "API key", "Signed out", "Off") |
| Settings → Ask AI | "Ask OpenAI about what you read: select text, then ask. Folio sends nothing until you do." |
| Settings → Ask AI | "What is sent" and both of its paragraphs (plan and API key) |
| Settings → Ask AI | "Model" and the model list with its descriptions ("OpenAI's most capable model: the best answers, a little slower", …), and "Your ChatGPT account's models show here once Folio has asked for them; until then, questions use its first." (the composer's model switcher replaces it) |
| Settings → Ask AI | "OpenAI API key" label |
| Settings → Ask AI | "Make one at platform.openai.com/api-keys. Folio checks it with OpenAI, then keeps it in {the system keyring} and nowhere else." |
| Settings → Ask AI | "Questions are paid for by" with "Usage included in your plan or credits", "Signed out: Continue with ChatGPT above", "Billed to your OpenAI API account" |
| Settings → Ask AI | "Questions use your ChatGPT plan." (the account row says it) |
| Settings → Ask AI | Status lines repeating the card: "Connected.", "Signed in as {name}." |
| Settings → Ask AI | "Opening ChatGPT in your browser…" |
| Start screen | "Drag a file here, or choose one to read.", "Let go to open it.", the "Ctrl+O" keycap, the dashed card |
| Start screen | "RECENT" |
| Bookmarks panel | "No bookmarks yet. Press Ctrl+D to bookmark the page you're on." |
| Can't-open screen | The file's full path under the reason |

## Changed

| Where | Before | After |
|---|---|---|
| Ask composer | (send button) "Ask (Enter)" | tooltip "Ask  ↩" |
| Ask composer | (stop button) "Stop" | tooltip "Stop  Esc" |
| Ask composer | model name (a label) | model name with a chevron: opens the model menu |
| Ask panel, signed out | "Use an API key instead" | "Use an API key" |
| Ask panel, signed out (lapsed) | "You're signed out of ChatGPT" | "Signed out of ChatGPT" |
| Ask panel, signed out (lapsed) | "Ask with your API key instead" | "Ask with your API key" |
| Ask panel, signing in | "Finish signing in in your browser…" | "Waiting for your browser…" |
| Settings | section "Assistant" | "Ask AI" |
| Settings → Ask AI | "Use your ChatGPT plan" + "Ask about what you read with the usage included in your ChatGPT plan or credits. Folio has no subscription or charges of its own." | "Ask with your ChatGPT plan. Folio has no charges of its own." (required: DECISIONS.md) |
| Settings → Ask AI | "Continues as {email}." + "Use a different account" | "Not {email}?" |
| Settings → Ask AI | "Finish signing in in your browser. Folio is waiting for it to come back." | "Waiting for your browser…" |
| Settings → Ask AI | "Folio isn't allowed to use your ChatGPT plan: it was declined when you signed in, or this account can't share it." | "This account's plan isn't shared with Folio." |
| Settings → Ask AI | "Use an API key instead" / "API key" | "API key" |
| Settings → Ask AI | "Connected with an API key ending in …abcd, kept in the system keyring." | "…abcd" |
| Settings → Ask AI | "Disconnected. The key was removed from {keyring}." | "Key removed from {keyring}." |
| Settings → Ask AI | "Signed out. Folio's access to your ChatGPT plan was revoked." | "Signed out, and Folio's access was revoked." |
| Start screen | "Open a PDF" + "Choose a File…" | button "Open a PDF…" (tooltip "Open  Ctrl+O") |
| Can't-open screen | "The file isn't there any more. It may have been moved or renamed." | "The file was moved or deleted." |
| Can't-open screen | "It doesn't look like a PDF, or it's damaged beyond reading." | "It isn't a PDF, or it's damaged." |
| Can't-open screen | "It's protected with a password. Folio can't open protected PDFs yet." | "It's protected with a password." (since replaced by the password question: "“x.pdf” is protected with a password", and "That password didn't open it. Try again.") |
| Outline panel | "Reading the outline…" / "This document has no outline." | "Reading…" / "No outline" |
| Bookmarks panel | (see Removed) | "No bookmarks" |
| Ask notes | "The PDF is 55 MB, over OpenAI's 50 MB limit, so Folio sent the text of the pages around the selection instead." | "The PDF is 55 MB, over the 50 MB limit, so the text of the nearby pages went instead." |
| Ask notes | "The PDF couldn't be sent (…), so Folio sent the text of the pages around the selection instead." | "The PDF couldn't be sent (…), so the text of the nearby pages went instead." |
| Ask notes | "The whole PDF was more than the model reads at once, so Folio sent the text of the pages around the selection instead." | "The PDF is too long for the model, so the text of the nearby pages went instead." |
| Ask | "The selection's text isn't here yet. Try again in a moment, or select less." | "The selection's text isn't ready yet. Try again in a moment." |
| Copy | "Couldn't copy: some pages' text didn't come in time. Try again, or select less." | "Couldn't copy: the text isn't ready yet. Try again in a moment." |
| Copy Page as Image | "Nothing was copied: on Linux, copying an image needs wl-copy (Wayland) or xclip (X11), and neither is installed." | "Nothing was copied: install wl-copy or xclip to copy images." |
| Ask error, no key | "Add an OpenAI API key in Settings. Nothing is sent until you ask." | "Add an OpenAI API key in Settings." |
| Ask error, too large | "Even the text of the pages around the selection was too much. Try a shorter selection." | "Try a shorter selection." |
| Ask error, model | "This key can't use {m}. Choose another model in Settings." | "This key can't use {m}. Choose another model." |
| Ask error, too long | "The document and this thread are longer than the model takes. Start a new thread, or ask about a shorter passage." | "Start a new thread, or ask about a shorter passage." |
| Ask / sign-in error, signed out | "The sign-in has ended (signed out, disconnected in ChatGPT, or unused for 30 days). Your question is still here." | "The sign-in ended. Your question is still here." |
| Ask / sign-in error, plan off | "You signed in without allowing Folio to use your ChatGPT plan. Allow it in Settings, or use an API key." | "Allow it in Settings, or use an API key." (the title says the plan is off) |
| Ask error, plan limit | "Try again later, or use an API key instead. ChatGPT's usage settings show the limit, which may be your plan's or one set for Folio." | "Try again later, or use an API key." |
| Sign-in error, timed out | "Folio stopped waiting for the browser. Try again when you're ready." | "Folio stopped waiting for the browser." |
| Sign-in error, declined | "You chose not to let Folio use ChatGPT. You can sign in again at any time, or use an API key instead." | "You chose not to let Folio use ChatGPT." |
| Sign-in error, other account | "Folio was renewing another account's sign-in, so nothing was changed. Sign out first to switch accounts." | "Sign out first to switch accounts." |

## Kept (required)

| Where | Text | Why |
|---|---|---|
| Settings account row | "Manage Usage" | OpenAI's guidelines (DECISIONS.md, "Copy"); the line by the composer is gone at the owner's word |
| Welcome, once after the first sign-in | "You're using your ChatGPT plan" / "Eligible usage in this app uses your ChatGPT plan. Manage usage in your ChatGPT settings." / "Got It" | The guidelines' own words (round 4 dropped the Manage Usage link beside them) |
| Usage limit | "Manage Usage" as the first button | The guidelines |
| Settings, signed out | "Ask with your ChatGPT plan. Folio has no charges of its own." | The guidelines' Settings card |

## Kept

Menus (File, Edit, View, Go), toolbar tooltips with their shortcuts, the find bar ("Find in
document", "Match Case", "Whole Words", "No matches", "Reading… n%"), page labels ("Page n of
m", "of m"), the HUD (a developer view), the notices ("Bookmarked", "Copied", "Night mode", …),
and every error's title and reason (folio-core's `AskError`, the sign-in errors, the keyring's).
Each error is a short title and one line on what to do; the long ones are listed above.

## Added since (VERIFY-M5)

| Where | Text |
|---|---|
| Toolbar Open menu | "Open…" (⌘O / Ctrl+O), then the recent documents' names |
| Open, no file chooser | "No file chooser could open. Drop a PDF on the window instead." |
| Save a Copy, no file chooser | "No file chooser could open, so nothing was saved." |
| Ask error, refused with a fresh token | "ChatGPT refused this sign-in" / "Folio signed out and revoked its access." (or, unconfirmed: "Folio signed out, but ChatGPT didn't confirm the revocation. To be sure, disconnect Folio in ChatGPT's settings.") |
| Ask error, renewal refused without a known code | "ChatGPT's sign-in wouldn't renew the session (400). Try again later, or sign out and in again." |
| Ask error, refresh lock | "Folio couldn't take its sign-in lock (…), so it didn't renew the session." |

## Clean-up round 2 (VERIFY-CLEAN)

One form per action (sentence case, "…" only where a window or menu follows), and nothing that
repeats what is on screen.

| Where | Before | After |
|---|---|---|
| Ask composer, placeholder | "Ask about the selection…" (always) | "Ask about the selection…" with a passage, "Ask a follow-up…" under an answer, else "Ask…" |
| Ask pill tooltip | "Ask (Ctrl+Enter)" | "Ask  ⌘↩" / "Ask  Ctrl+Enter" (as the toolbar: name, two spaces, shortcut) |
| Ask notes | "The PDF is 55 MB, over the 50 MB limit, so the text of the nearby pages went instead." | "Sent the nearby pages' text: the PDF is over 50 MB." |
| Ask notes | "The PDF couldn't be sent (…), so the text of the nearby pages went instead." | "Sent the nearby pages' text: the PDF couldn't be sent (…)." |
| Ask notes | "The PDF is too long for the model, so the text of the nearby pages went instead." | "Sent the nearby pages' text: the PDF is too long for the model." |
| Ask error, signed out | "Sign in to ChatGPT again" / "The sign-in ended. Your question is still here." + "Continue with ChatGPT", "Ask with the API Key", "Try Again" | "Signed out of ChatGPT" (no detail, no buttons): the one set of actions is the panel's own "Continue with ChatGPT" / "Ask with your API key", and either one asks the question again once it works |
| Ask error, offline | "Check the connection. Your question is still here." | "Check the connection." |
| Ask error, rate limit | "OpenAI asked Folio to slow down. Try again in …" | "Try again in …" |
| Ask error, bad key | "It may have been revoked or mistyped. Check it in Settings." | "Check it in Settings." |
| Ask error buttons | "Manage Usage", "Use an API Key…", "Ask with the API Key" | "Manage usage", "Use an API key", "Ask with your API key" |
| Settings → Ask AI, plan not shared | "This account's plan isn't shared with Folio." + a red "Signed in, but Folio isn't allowed to use your ChatGPT plan, so questions can't use it yet." | the first line only |
| Settings → Ask AI, key connected | an "API key" disclosure around the key row | the key row, no disclosure (the disclosure shows only with no key) |
| Settings → Ask AI, keyring | "Waiting for the keyring… It may be asking for its password." | "Waiting for the keyring…" |
| Sign-in error, token refused (detail) | "The ID token didn't check out: …. Nothing was saved; try again." | "The ID token was refused (…). Nothing was saved." |
| Start-up, store unusable | "Folio can't remember documents this time: where you were and bookmarks won't be kept." | "Folio can't keep your place or bookmarks this time." |
| Ask answer, unreadable formula | the TeX as plain text, `$` signs and all | the TeX exactly as written, in a code span |


## Clean-up round 3 (VERIFY-CLEAN2)

One convention for every button, menu item and toolbar tooltip: **Title Case**, as macOS uses
(articles, coordinating conjunctions and prepositions of four letters or fewer stay lower case:
"Continue with ChatGPT", "Remove from Recents"). "…" only where a window, a sheet or the browser
follows. Labels, headings and sentences stay in sentence case ("Dim pages at night"). Round 2's
"sentence case" for buttons is replaced. OpenAI's required words are kept, only their case
changes. One name for the Ask action: "Ask", on the pill, in the text menu, in the menu bar and
in the toolbar tooltip.

| Where | Before | After |
|---|---|---|
| Ask error, plan limit; Settings account row; welcome | "Manage usage" | "Manage Usage" |
| Ask error, plan limit; Ask panel, signed out | "Use an API key" | "Use an API Key…" (it opens Settings) |
| Ask error, signed out; Ask panel, lapsed | "Ask with your API key" | "Ask with Your API Key" |
| Welcome | "Got it" | "Got It" |
| Text menu | "Ask about This…" / "Ask…" | "Ask" |
| Menu bar (Edit) | "Ask About Selection" | "Ask" |
| Ask header tooltip | "New thread" | "New Thread" |
| Ask passage chip tooltip | "Ask without this passage" | "Ask Without This Passage" |
| Toolbar tooltips | "Zoom out", "Zoom in", "Go to page", "Actual size", "Night mode", "Fit width", "Fit page", "Reading mode" | "Zoom Out", "Zoom In", "Go to Page", "Actual Size", "Night Mode", "Fit Width", "Fit Page", "Reading Mode" (as their menu items) |
| Bookmarks tooltip | "Remove bookmark" | "Remove Bookmark" |
| Start screen tooltip | "Remove from recents" | "Remove from Recents" |
| Settings → Ask AI, key connected | "…0000" | "API key …0000" (the number muted) |
| Ask error, rate limit | "Try again in 12 seconds." (fixed) and a pressable Try Again | the wait counted down live, Try Again pressable once it's over, then the line goes |
| Ask error, busy or rate limit with no wait given | "Try again in a moment." | (none: the Try Again button says it) |
| Ask error, nothing sent | "OpenAI sent nothing for 2 minutes. Try again." | "OpenAI sent nothing for 2 minutes." |
| Ask error, stopped sending | "… What came is kept; try again for the rest." | "… What came is kept." |
| Ask error, too slow overall | "… so Folio stopped it. Try again, or ask something narrower." | "… so Folio stopped it. Ask something narrower." |
| Ask answer, a stray `$$` | the rest of the answer in one code span | the `$$` as written, the rest as it was |
| Ask panel, not set up, with a selection | the connect card alone | the passage's quote above the connect card |

Screens before and after: `docs/shots/clean3/before/`, `docs/shots/clean3/after/`
(`script/shots clean3`).

## Clean-up round 4 (VERIFY-CLEAN3)

| Where | Before | After |
|---|---|---|
| Ask error, rate limit | "Try again in 12 seconds." above a greyed Try Again (the line went when the wait was over) | no line; the button says it: "Try Again in 0:12", counting down, then "Try Again" |
| Find bar options | "Match case", "Whole words" | "Match Case", "Whole Words" |
| Presentation's exit button, tooltip | "Leave presentation" | "Leave Presentation" |
| Menu bar (View) | Single Page, Two Pages, Two Pages with Cover (One Page Wide only in the toolbar's menu) | Single Page, One Page Wide, Two Pages, Two Pages with Cover |
| Welcome, once after the first sign-in | the guideline's sentence and a Manage Usage link | the sentence alone (it already says where usage is managed) |
| Ask panel, nothing to ask with yet | the connect card, the passage's quote inside it | the passage's quote at the top, the connect card centred below |
| Ask panel, ready, nothing asked | an empty thread | a faint sparkle, centred (no words) |
| Settings → Ask AI, a key connected (no account) | "Use your ChatGPT plan" and Continue with ChatGPT first | the key first; the plan below a hairline |
| Ask answer, prose between stray `$$`s, `\[1\]` | a formula or code | the text as written, its citations linked |
| Ask answer, a display never closed | the TeX, its stars eaten by Markdown | the TeX as written, in a code span |

Screens before and after: `docs/shots/clean4/before/`, `docs/shots/clean4/after/`
(`script/shots clean4`); the icon: `docs/shots/clean4/n3-icon-before-after.png`.

## Clean-up round 5 (VERIFY-CLEAN4)

| Where | Before | After |
|---|---|---|
| View menu, toolbar's layout menu | Single Page ⌘2, One Page Wide (no key), Two Pages ⌘3, Two Pages with Cover ⌘4 | Page by Page ⌘2, One Page ⌘3, Two Pages ⌘4, Two Pages with Cover ⌘5 |
| Notice on switching layout | "Single page" | "Page by page" |
| Bookmarks panel, a page with no heading | "Page 2" over "Page 2" | "Page 2", once |
| Ask panel, ready, nothing asked | a faint sparkle, centred | the passage's quote at the top, as before connecting |
| Ask, before the first question | the passage as a chip in the composer | the passage's quote, with × ("Ask Without This Passage"); the chip only for follow-ups |
| Ask error, rate limit | "Try Again in 0:12", its width changing each second | the same, at one width, tabular figures |
| Ask answer, copied | Markdown and `<folio-edge/>` markers; lists without numbers; table cells split by spaces | plain text; "1. " and "• " kept; cells split by tabs, rows by lines |
| Ask answer, `Attention(Q, K, V) = softmax(…)` and other worded formulas | raw TeX | typeset, words upright |
| Ask answer, `\[ x^2 \].` | the "." alone on a line | the "." in the display |
| Toolbar, no AI provider, Ask panel open | no Ask button | the Ask button, to close or bring it back |

Screens before and after: `docs/shots/clean5/before/`, `docs/shots/clean5/after/`
(`script/shots clean5`); the icon beside Flint's: `docs/shots/clean5/n3-icon-before-after-flint.png`.

## Clean-up round 6 (VERIFY-CLEAN5)

| Where | Before | After |
|---|---|---|
| View menu, toolbar's layout menu | One Page ⌘3, Two Pages ⌘4, Two Pages with Cover ⌘5 | Two Pages ⌘3, Two Pages with Cover ⌘4, One Page ⌘5 (last) |
| Notice on switching layout | "Two pages with a cover" | "Two pages with cover" |
| Ask, the passage's quote before the first question | × under the header's ×, alone on its row | × beside "p. 5", smaller |
| Ask answer, copied formula | its reading (`beginpmatrix a b c d endpmatrix`) | its TeX: `$…$` inline, a `$$` block for a display |
| Ask answer, copied link | its words | its words and ` (url)`; a citation stays "p. 5" |
| Ask answer, copied `<br>` | `<br>` | a line break |
| Ask, copied over two answers | run together | a blank line apart, with the question between if selected |
| Ask answer, `abc`, `nRT`, `R_{abcd}` | roman | italic, as TeX sets them |
| Ask answer, `Net Income = Revenue - Total Expenses` | raw `$$ … $$` | typeset, words upright, spaces kept |
| Ask answer, `From $$20 to $$30.` | a display "20 to" | the sentence, as written |
| Toolbar, no provider, Ask open, narrow window | "p…" | "paper.pdf" |

Screens before and after: `docs/shots/clean6/before/`, `docs/shots/clean6/after/`
(`script/shots clean6`).

## Marking up (M1)

| Where | Text |
|---|---|
| Toolbar | Markup button, tooltip "Markup  ⇧⌘A" / "Markup  Ctrl+Shift+A" |
| Tool strip tooltips | "Select", "Text", "Signature", "Undo  ⌘Z", "Redo  ⇧⌘Z" |
| Placing a signature | "Click where the signature goes" |
| Text box popover tooltips | "9 pt" … "24 pt", "Black", "Blue", "Red", "Green", "Grey", "Delete  ⌫" |
| Title | "— Edited" after the document's name while edits aren't saved |
| Signature picker | the saved signatures ("Remove Signature" on ×), "New Signature…" |
| New Signature sheet | "New Signature"; tabs "Draw", "Type", "Image"; "Sign here with the trackpad or mouse" (Mac) / "Sign here with the mouse"; "Clear"; "Your name"; "A photo or scan of your signature on white paper (PNG or JPEG)"; "Choose Picture…"; "Reading the picture…"; "Ink"; "Cancel", "Add Signature" |
| Picture errors | "That file isn't a PNG or JPEG picture Folio can read." / "Folio couldn't find a signature in that picture: it looks blank." |
| Markup unavailable | "This document's permissions don't allow changes." / "Turn the pages upright to mark them up." / "Markup is off while presenting." / "The document is still opening." |
| Unsaved edits | "Save your edits to “x.pdf”?" / "If you don't save, your edits will be lost." — "Don't Save", "Cancel", "Save" |
| Changed on disk | "“x.pdf” changed on disk" / "Another app changed the file since Folio opened it. Saving over it replaces those changes with this document and your edits." — "Save Anyway", "Cancel", "Save As…" |
| Saving | notice "Saved"; "“x.pdf” is read-only, so Folio can't save over it. Choose where to save a copy with your edits."; "Folio can't write in the folder “x.pdf” is in. Choose where to save a copy with your edits."; "“x.pdf” was moved or deleted. Save As… keeps your edits in a new file."; "The saved copy of “x.pdf” didn't read back correctly, so Folio kept the original as it was."; "Folio couldn't write “x.pdf” (…). Nothing was changed."; "“x.pdf” is digitally signed and damaged. Saving these edits would break its signature, so Folio saved nothing."; "No file chooser could open, so nothing was saved." |
| Menus | File ▸ "Save", "Save As…" (in place of "Save a Copy…"); Edit ▸ "Undo", "Redo", "Markup" |

## Updates

| Where | Text |
|---|---|
| Toolbar, once a newer build is downloaded and checked | "Update ready"; in a narrow window an arrow with that as its tooltip |
| Notice, once, after an update that failed | "The update didn't work, so Folio is back on the build it was." |
| Notice, once for a build, when this Mac can't sign it | "Folio has an update, but this Mac can't sign it." |
| Notice, when the restart can't be started | "Folio couldn't start the update, so nothing was changed." |
| Settings, last line, in a build with a number | "Folio 0.1.0, build 1234" |
