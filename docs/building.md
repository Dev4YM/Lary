# Building and testing

Lary builds on Windows, macOS and Linux from the same code. Each system
has the same set of scripts: PowerShell (`.ps1`) on Windows, Bash (`.sh`)
on macOS and Linux.

## Requirements

All systems: Rust 1.85 or newer (`rustup` recommended) and Git.

| System | Also needs |
|---|---|
| Windows 10 / 11 | The MSVC build tools ("Desktop development with C++") with the C++ CMake tools, which bring CMake and Ninja (the browser engine's bindings are built with them; `scripts/ninja.ps1` finds Visual Studio's Ninja). WebView2 is part of Windows. |
| macOS 11+ | The Xcode command line tools: `xcode-select --install`. |
| Linux | A C toolchain, `pkg-config` and the WebKitGTK 4.1 / GTK 3 development packages (below). |

Linux packages:

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev
```

```bash
sudo dnf install gcc pkgconf-pkg-config webkit2gtk4.1-devel gtk3-devel libsoup3-devel libappindicator-gtk3-devel librsvg2-devel libxdo-devel openssl-devel
```

```bash
sudo pacman -S base-devel webkit2gtk-4.1 gtk3 libsoup3 libappindicator-gtk3 librsvg xdotool openssl
```

Optional everywhere: Python 3.10+ with Pillow and NumPy for the demo and
screenshot tools, the GitHub CLI (`gh`) for releases, Docker for portable
Linux builds.

`scripts/setup.ps1` (Windows) or `scripts/setup.sh` (macOS, Linux) checks
all of this and says what's missing.

## Everyday commands

| | Windows | macOS / Linux |
|---|---|---|
| Run the app (debug) | `./scripts/dev.ps1` | `./scripts/dev.sh` |
| … with a throwaway data folder | `./scripts/dev.ps1 -Sandbox` | `./scripts/dev.sh --sandbox` |
| Build, test and lint | `./scripts/check.ps1` | `./scripts/check.sh` |
| Release build into `dist/` | `./scripts/build.ps1` | `./scripts/build.sh` |

Or with Cargo directly, on any system:

```bash
cargo run -p lary-app
cargo test --workspace
cargo build --release -p lary-app
```

On Windows the scripts put Visual Studio's Ninja on `PATH` themselves; before
running Cargo directly in a shell without Ninja, dot-source
`. ./scripts/ninja.ps1` once.

## Packages

`build.ps1` and `build.sh` produce what a release carries, with its SHA-256:

| System | Output |
|---|---|
| Windows | `dist/Lary-<version>-windows-x64.exe` |
| macOS | `dist/Lary-<version>-macos-<arch>.zip` holding Lary.app (signed ad hoc, not notarized) |
| Linux | `dist/Lary-<version>-linux-<arch>.tar.gz`: the program, `lary.desktop`, the icon and `install.sh` |

On an Apple silicon Mac, `./scripts/build.sh --target x86_64-apple-darwin`
builds the Intel app too (after `rustup target add x86_64-apple-darwin`).
On Linux, `./scripts/build.sh --docker` builds inside Ubuntu 22.04
(`scripts/linux/Dockerfile`), so the program runs on every distribution at
least that new; Windows and macOS can use the same image to check the Linux
build.

## Working on the app without your own data

`LARY_HOME` points Lary at another data folder, so a development copy
never touches your real sessions and settings. `./scripts/dev.ps1 -Sandbox`
(or `./scripts/dev.sh --sandbox`) creates a fresh one for each run.

For a realistic window (projects, a dozen chats across agents, live runs)
build the demo home:

```bash
python scripts/demo/make_demo.py
```

It makes four sample git repositories and a Lary home whose Claude Code
is `scripts/demo/demo_agent.py`, a stand-in that plays scripted turns over
Claude Code's protocol, so chats run live with no account. The script
prints the environment to start Lary with. Everything in it is invented.

## Screenshots

The README's hero image comes from the demo home, in two halves: the light
theme's new agent screen above a curved line and the dark theme in a chat
below it.

1. `python scripts/demo/make_demo.py --home-bg <picture>`, then start Lary
   with the printed environment (the picture goes behind the new agent
   screen, drawn with the dither effect).
2. Send a prompt mentioning "idempotent" in **Make Stripe webhooks
   idempotent** and one mentioning "server components" in **Move dashboard
   charts to server components**; the demo agent streams a turn for each.
3. Capture the window at 1920 × 1200 (2× scale) twice: in the dark theme
   on **Make Stripe webhooks idempotent** (`dark.png`), and in the light
   theme on **New Agent** with a prompt typed (`light.png`).
4. `python scripts/demo/compose_hero.py dark.png docs/assets/hero.jpg --over light.png`
   joins them along the curve and sets the window on the backdrop.

## Tests

- `cargo test --workspace` runs the unit tests and the importer tests
  against sanitized fixtures (`crates/agents/tests/fixtures` and inline
  samples in the importers).
- Some tests talk to real installed agents or the network; they're marked
  `#[ignore]` and run with `cargo test -- --ignored`.

## Benchmarks

Lary counts its own work when `LARY_PERF` is set: every ten seconds it
prints, and writes to `perf.txt` in its data folder, its memory and what
it spent its time on (drawing each part of the window, taking agents'
events, saving), with how many times, the total and the longest. A new
piece of work is counted with `let _m = crate::perf::mark("…");`.

[`scripts/bench`](../scripts/bench) measures the heavy case: two of your
biggest chats running at once, side by side, with the side panel open.

- `scripts\bench\run.ps1` builds a throwaway home (your settings without
  your accounts, copies of your two biggest chats on a fake agent that
  streams text, tool calls and six subagents with no model and no network),
  starts the Lary you built on it, drives it, and prints how long a chat
  took to open, each switch between the chats, the window's stalls, Lary's
  processor, memory and bytes written to disk, and its own counters.
  `-Secs` and `-FakeSeconds` set how long it's driven and how long the
  agents work; `-Chats` names other chats.
- `node --experimental-websocket scripts/bench/measure.mjs <label> <seconds> [file.css]`
  then measures the window as it runs: how busy its main thread is and on
  what (style, layout, paint, layers, script), how many frames it prepares
  and the engine draws a second, stalls. It reads the engine's own trace
  and puts nothing in the page: a frame counter of its own (a
  `requestAnimationFrame` loop) would make the page prepare a frame at
  every refresh of the screen, and that is the very cost to look for.
  With a stylesheet it's added for the measurement only, the quickest way
  to see what something costs (turn one animation off, compare).

Memory is given as what a process holds in RAM for itself (its private
working set, Task Manager's "Memory"), with what it has committed beside
it: the window's graphics process commits several times what it keeps in
RAM. `LARY_ENGINE_PLAIN=1` starts the window's engine without the switch
that has it collect its garbage sooner (see `app/src/lean.rs`), to compare.

At rest the window should prepare no frames at all: an animation of
anything but a transform or opacity (a moving gradient, a `left`), or a
script that asks for a frame every frame, keeps its main thread at work
for as long as it runs, whatever else is going on. `measure.mjs` with
nothing running shows it at once ("frames prepared").

Measure a long turn early and late (a cost that grows with the turn shows
there), and with both chats running: one idle chat hides most of it. The
benchmark is for Windows: the window is driven and measured over
WebView2's DevTools protocol (`LARY_DEVTOOLS_PORT`). `LARY_PERF` works
everywhere.

## The browser engine (Windows)

The `cef` crate downloads the Chromium Embedded Framework's SDK for the
build; set `CEF_PATH` to a folder to keep that download between clean
builds. The engine's runtime isn't built in: a build looks for it in
`%LOCALAPPDATA%\Lary\engine\<version>` and downloads it from the
`engine-<version>` release when it isn't there. Set `LARY_CEF_DIR` to
an unpacked runtime (the SDK's own folder works) to use that instead.

## Debugging the UI

Set `LARY_DEVTOOLS_PORT` (for example `9333`) to open the WebView's
DevTools protocol on that port; any Chrome DevTools client can attach to
inspect the DOM, run JavaScript or take screenshots.

`LARY_TAB_SLEEP_SECS` (for example `20`) has browser tabs go to sleep
after that many seconds without being shown or used, in place of 15
minutes, to try it without the wait (`app/src/browser_host.rs`, "sleeping
tabs").
