# Folio on a Mac

How to build and run Folio on macOS (Apple Silicon or Intel) from a fresh clone, and how to
make Folio.app. Everything below runs in Terminal. Nothing needs `sudo`, and no Apple developer
account is needed.

## 1. Tools (once)

```sh
xcode-select --install        # Apple's command line tools: the linker, clang, git
curl https://sh.rustup.rs -sSf | sh -s -- -y
source "$HOME/.cargo/env"
rustup update stable          # Folio needs a recent stable Rust (it was built with 1.99)
```

The full Xcode app isn't needed. The command line tools are enough: GPUI compiles its Metal
shaders when it starts, not at build time.

## 2. Get the code

Folio lives in the Kiln repository: `apps/folio`, plus the shared `crates/` it builds against.
Clone all of Kiln. Folio can't build alone.

```sh
git clone https://github.com/devahschaefers/kiln.git kiln
cd kiln
git checkout folio            # until Folio is merged into main
cd apps/folio
```

## 3. pdfium (once, and after a pdfium upgrade)

```sh
script/fetch-pdfium
```

This downloads the pinned pdfium build for your Mac (`mac-arm64` or `mac-x64`, from
bblanchon/pdfium-binaries chromium/8179) and checks its SHA-256. It installs the library at
`vendor/pdfium/lib/libpdfium.dylib`, which is gitignored. Both Mac checksums in the script were
checked against the released files. The script runs on the bash 3.2 that macOS ships.

## 4. Build and run

```sh
cargo build --release -p folio            # the first build takes a while
cargo run --release -p folio              # the start screen
cargo run --release -p folio -- ~/Documents/some.pdf
```

A development build finds pdfium in `vendor/pdfium` by itself. (`FOLIO_PDFIUM` points it at
another copy, but like every `FOLIO_…` variable it makes a development run; see below.)

**A normal launch is a real one.** With no `FOLIO_…` variables set, Folio:
- uses your real library database (`~/Library/Application Support/folio`);
- keeps secrets in the macOS Keychain (service "Folio": `openai-api-key`, `chatgpt-session`);
- talks to the real OpenAI only when you sign in or ask.

Any `FOLIO_…` variable makes it a development run, which keeps secrets in memory and reaches no
real service, unless you also set `FOLIO_LIVE=1`. So for the first live sign-in, run it plainly
as above.

Logs go to `~/Library/Logs/Folio/folio.log`. They never contain keys, tokens or codes.

## 5. Sign in with ChatGPT (the first live run)

1. Open Settings (⌘,), then **Ask AI**, then **Continue with ChatGPT**.
2. Your browser opens auth.openai.com. Sign in, and allow Folio, including use of your ChatGPT
   plan.
3. The tab says "You're signed in". Close it and go back to Folio.
   - Settings shows "Signed in as Name (email)".
   - Folio shows "You're using your ChatGPT plan" once.
4. macOS may ask whether Folio may use its Keychain item. Choose **Always Allow**.
5. Select some text, press ⌘↩, and ask. Under the question box it says "Using ChatGPT plan ·
   Manage usage".

Worth trying on the live account, since a stand-in served all of this until now:
- quit and reopen Folio: you're still signed in;
- leave it more than an hour, then ask: the token refreshes by itself;
- **Sign out**: Settings says the access was revoked;
- Continue with ChatGPT again: it should sign straight back in as you.

If something goes wrong, `~/Library/Logs/Folio/folio.log` has the endpoint, the HTTP status and
OpenAI's request id for each step, which is what OpenAI support would ask for.

## 6. Folio.app

```sh
script/app              # builds, bundles, signs and installs Folio.app, then opens it
script/app --no-open
script/app --to ~/Desktop
```

The bundle holds the binary in `Contents/MacOS` and pdfium in `Contents/Frameworks`, where Folio
looks for it. The script runs `fetch-pdfium` first if needed.

It installs to /Applications, or ~/Applications when /Applications isn't writable, quitting the
copy it replaces once the new build is ready.

It signs the bundle with your "Apple Development" certificate if your Keychain has one (or with
`FOLIO_SIGN_IDENTITY`), otherwise ad hoc. An ad-hoc build is a new app to the Keychain each time,
so after each rebuild macOS asks again about Folio's Keychain items. A development certificate
avoids that.

## What's different on macOS

- ⌘ shortcuts, the traffic-light window buttons, and Menlo as the monospace font.
- Pages render at 2× from the start (Retina).
- The render worker is a second copy of the Folio binary, sharing memory with the app through
  `shm_open`: the object is unlinked at once, so only the descriptors name it. When the app goes
  away, the worker sees its socket close and quits. Linux has a parent-death signal for this;
  macOS doesn't.
- Linux gives idle render memory back to the system by punching holes in it; macOS has no such
  call. So the worker's shared arena stays at its high-water mark (one page's bitmaps) while
  Folio runs.
- The single-instance socket lives in `~/Library/Application Support/folio`.
- Finder's Open With, a PDF dropped on the Dock icon, and `open -a Folio file.pdf` reach the
  running app as an "open documents" event, not as arguments; Folio opens those files as it
  opens one handed over by a second launch. Folio.app declares PDFs at rank Alternate, so it
  shows in Open With without taking over from Preview.
- A Window menu (Minimize ⌘M, Zoom), as every Mac app has.

## Not done yet on macOS

- **Print:** not available on any platform yet (DECISIONS.md, M5).
- **No app icon yet.**

## Checked from Linux, not yet on a Mac

These were checked with `cargo check --target aarch64-apple-darwin`:
- `folio-engine` (the shared memory, the worker and the pool) compiles with no warnings;
- the Keychain store compiles;
- the `mac-arm64` and `mac-x64` pdfium archives match their checksums and hold
  `lib/libpdfium.dylib`.

The rest needs the Mac's own toolchain and can't be compiled from Linux:
- ring, aws-lc and SQLite compile C for the target;
- GPUI's macOS crate stitches its Metal shaders in a build script.

Those macOS code paths were reviewed by reading. The first `cargo build` on the Mac is the real
check: if it fails, the error will say where.
