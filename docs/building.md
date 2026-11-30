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
