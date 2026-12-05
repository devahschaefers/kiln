# Rendering screenshots on lemonstuff

`script/shot-remote` renders a Markify screen on **lemonstuff** (the Ubuntu box on the
tailnet) and copies the PNG back to the Mac. It runs the real app, the same way as the
`MARKIFY_SHOT` dev hook (fixture library, no network, no account, no sound). The difference
is that it runs on a headless Linux X server.

```bash
git push                      # lemonstuff builds what origin has, not your working tree
script/shot-remote night/2026-12-05 album:0 /tmp/album-linux.png
script/shot-remote night/2026-12-05 home /tmp/home-linux.png MARKIFY_SOMETHING=1
```

Arguments: `<git-ref> <screen> <local-out.png> [VAR=value…]`. The ref can be a branch, a tag or
a commit that's on origin. `<screen>` is a `MARKIFY_OPEN` value (see `crates/markify/src/dev.rs`).
The extra `VAR=value` pairs go to the app's environment. `MARKIFY_FIXTURE=1` is always set,
and `MARKIFY_AUDIO` is refused.

## When to use it

- **The Mac can't render.** For example, the lid is closed, the display is asleep, or the
  login window is up, so `MARKIFY_SHOT` comes back black or the window never draws.
- **As a second check.** If the layout looks right on both macOS and Linux, it isn't tied
  to one platform's font metrics or window behaviour. This matters once the app runs on Linux.
- **Many shots in parallel.** Other agents can keep the Mac busy while lemonstuff renders.
  Renders on lemonstuff queue up (one at a time), so firing several is fine. They just wait.

Don't use it as the final word on how something looks on the owner's Mac: see the
differences below. The Mac's own `MARKIFY_SHOT` stays the reference when it works.

## Timing

- First build of a new ref: about 1 to 3 minutes if only Markify's crates changed. A
  `Cargo.lock` change that touches GPUI can take 10 minutes or more. The cache is shared, so
  this cost is paid once.
- An unchanged ref: about 5 to 10 seconds per shot (fetch, no-op build, launch, settle, grab).
- If another render is running, yours waits for it (up to 30 minutes, then exit code 7).

## Known differences from macOS rendering

| | Mac (`MARKIFY_SHOT`) | lemonstuff (Linux) |
|---|---|---|
| Font | Helvetica Neue | **Nimbus Sans** (URW's metric-compatible Helvetica clone), renamed to "Helvetica Neue" so GPUI picks it. Glyph shapes differ slightly (R, G, a, 1). Line breaks and widths are close but not identical. There is **no Medium or Light weight**: 500 renders as Regular or Bold, and 300 as Regular. |
| Text rendering | Core Text, grayscale AA, Apple hinting | cosmic-text/swash, grayscale AA, no hinting. Text looks a bit lighter and blurrier at small sizes. |
| Emoji / CJK | Apple Color Emoji, PingFang | Noto fallbacks, if installed |
| Vibrancy, blur, translucency | macOS window materials | None. The X server has no compositor, so transparent or blurred window backgrounds render opaque or black. |
| Window chrome | Transparent title bar with traffic lights | No title bar or traffic lights (Xvfb has no window manager). The traffic-light inset still shows as empty space. |
| Scale | 2x (Retina) | 2x (`GPUI_X11_SCALE_FACTOR=2`), so PNGs have the same pixel size as the Mac's |
| GPU | Metal | Vulkan through Mesa **lavapipe** (CPU rasterizer). Shaders are the same WGSL as GPUI's Linux path, so this tests the Linux renderer, not Metal. |
| Capture | `window.render_to_image()` | Grab of the window from the X server (`xwd`), taken when two frames in a row match. GPUI's Linux windows don't implement `render_to_image` yet. |
| Platform code | `cfg(target_os = "macos")` paths | Those paths aren't built. Anything macOS-only (menus, Now Playing, media keys) is missing or stubbed. |

## How it works (lemonstuff side)

`script/linux-render/render.sh <git-ref> <screen> <out.png> [VAR=value…]`:

1. Takes the lock `~/.local/share/markify-render/state/lock` (`flock`), so callers queue up.
2. Fetches origin and checks out the ref (detached) in the dedicated worktree
   `~/Dev/.worktrees/Markify/render`. Nobody works in that worktree; it is reset on every call.
3. Builds `cargo build -p markify --features screenshots` (dev profile) into
   `~/.local/share/markify-render/target`, so builds are incremental between calls.
4. Starts a private Xvfb on `:99` (3840x2400x24) if one isn't running, and leaves it up.
5. Runs the app with `DISPLAY=:99`, `GPUI_X11_SCALE_FACTOR=2`, lavapipe as the only Vulkan
   driver, a private `FONTCONFIG_FILE`, `MARKIFY_FIXTURE=1` and `MARKIFY_OPEN=<screen>`.
6. Grabs the largest mapped window once two frames in a row match (after 1.5 s, for at most
   20 s), checks that the image isn't one flat colour, writes the PNG and kills the app.

Everything lives on the NVMe drive. On lemonstuff `~/.cache` and `~/.worktrees` are symlinks
to the spinning disk, so they aren't used.

| Path on lemonstuff | What |
|---|---|
| `~/.local/share/markify-render/bin/` | Installed copy of `script/linux-render/` (what `shot-remote` calls) |
| `~/.local/share/markify-render/target/` | Cargo target dir (cached builds) |
| `~/.local/share/markify-render/logs/` | `build.log`, `last-run.log` (app output), `xvfb.log` |
| `~/.local/share/markify-render/fonts/` | Generated "Helvetica Neue" (Nimbus Sans) faces |
| `~/Dev/.worktrees/Markify/render` | Render worktree (detached HEAD, reset every call) |

Knobs, as environment variables for `render.sh`:

- `RENDER_VK`: `lavapipe` (default), `nvidia` or `system`.
- `RENDER_MODE`: `auto` (default), `xgrab` or `app`. `auto` tries `MARKIFY_SHOT` once per
  gpui-pre version and remembers when it isn't supported.
- `RENDER_SCALE` (default 2), `RENDER_DISPLAY` (default `:99`), `RENDER_SCREEN`.
- `RENDER_RUN_TIMEOUT` (90 s), `RENDER_BUILD_TIMEOUT` (40 min), `RENDER_LOCK_TIMEOUT` (30 min).
- `RENDER_SETTLE_MS` (1500), `RENDER_STABLE_TIMEOUT` (20 s).

Exit codes: 2 usage, 3 git (ref not on origin), 4 build, 5 display or Vulkan, 6 app or grab,
7 lock timeout.

### Maintenance

```bash
# On lemonstuff, after changing script/linux-render/ (shot-remote calls the installed copy)
script/linux-render/render.sh --install
script/linux-render/render.sh --selftest /tmp/probe.png   # checks Xvfb + Vulkan + fonts without Markify
script/linux-render/render.sh --stop                      # stop the private Xvfb
```
