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
cd kiln/apps/folio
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
5. Select some text, press ⌘↩, and ask.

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
script/app --bundle-only   # installs nothing; prints where the bundle is
```

The bundle holds the binary in `Contents/MacOS` and pdfium in `Contents/Frameworks`, where Folio
looks for it. The script runs `fetch-pdfium` first if needed.

It installs to /Applications, or ~/Applications when /Applications isn't writable, quitting the
copy it replaces once the new build is ready.

Installed there, the app finds newer builds by itself (Kiln's [updates.md](../../../docs/updates.md)).
Anywhere else, and under `cargo run`, it doesn't.

### Signing, so you can keep rebuilding it

macOS ties Folio's Keychain items (the API key, the ChatGPT sign-in) to the identity that signed
the app. Sign every build with the same identity and "Always Allow" holds across rebuilds. An
ad-hoc build is a new app to the Keychain each time, so macOS asks again.

`script/app` signs through Kiln's shared `script/macos-sign`, which uses the first of these it
finds and prints which:

1. `KILN_SIGN_IDENTITY`: a certificate's name or hash (`-` forces ad hoc).
2. An **Apple Development** identity in your keychain (free with an Apple Account, made in
   Xcode → Settings → Accounts → Manage Certificates; Markify's
   [macos-signing.md](../../markify/docs/macos-signing.md) has the steps).
3. **Devah Local Code Signing**, a self-signed identity in its own keychain. No Apple Account
   needed. It's the same one Markify's builds use, so if you made it there, it's already here.
4. Ad hoc.

Do this once, from the Kiln root:

1. Run `script/local-code-signing`, unless you have an Apple Development identity. It does
   nothing if the identity already exists.
2. Run `apps/folio/script/app`. It should print `==> sign (Devah Local Code Signing)` or
   `==> sign (Apple Development)`.
3. The first time Folio reads its Keychain items, macOS asks. Choose **Always Allow**. A build
   signed ad hoc before this point asks once more, since it was a different app to the Keychain.

After that, `git pull && script/app` rebuilds, quits the running Folio, installs the new one and
opens it, and nothing asks again. `codesign -d -r- /Applications/Folio.app` shows the designated
requirement, which should stay the same from build to build.

A locally built app isn't quarantined, so Gatekeeper doesn't block it. Sharing Folio.app with
other Macs would need a Developer ID and notarisation, which Folio doesn't do yet.

To make Folio your PDF viewer, select any PDF in Finder, press ⌘I, choose Folio under
**Open with**, then **Change All…**.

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
- A Window menu (Minimize ⌘M, Zoom), as every Mac app has. It lists the open documents, on every
  platform, with ⌃Tab and ⌘⇧[ / ⌘⇧] to go between them.

## Not done yet on macOS

- **Print:** not available on any platform yet (DECISIONS.md, M5).

## Checked from Linux, not yet on a Mac

These were checked with `cargo check --target aarch64-apple-darwin`:
- `folio-engine` (the shared memory, the worker and the pool) compiles with no warnings;
- the Keychain store compiles;
- the `mac-arm64` and `mac-x64` pdfium archives match their checksums and hold
  `lib/libpdfium.dylib`.

Folio's own updates have only run on Linux.

The rest needs the Mac's own toolchain and can't be compiled from Linux:
- ring, aws-lc and SQLite compile C for the target;
- GPUI's macOS crate stitches its Metal shaders in a build script.

Those macOS code paths were reviewed by reading. The first `cargo build` on the Mac is the real
check: if it fails, the error will say where.
