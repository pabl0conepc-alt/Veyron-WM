<div align="center">

# VEYRON WM

**A light, good-looking tiling Wayland compositor written in Rust.**

Scrollable columns like niri, master-stack and dwindle like Hyprland,
Material You colours generated from one seed, GPU rounded corners and shadows,
and a JSON control socket for bars and scripts. It runs well on a 4 GiB netbook.

[![CI](https://github.com/pabl0conepc-alt/Veyron-WM/actions/workflows/ci.yml/badge.svg)](https://github.com/pabl0conepc-alt/Veyron-WM/actions/workflows/ci.yml)
![Rust](https://img.shields.io/badge/rust-1.97%2B-orange)
[![License](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

</div>

| `material`, master-stack | `glass`, dwindle |
|---|---|
| ![Material design](docs/screenshots/material.png) | ![Glass design](docs/screenshots/glass.png) |
| **`neon`, scrolling columns** | **light mode** |
| ![Neon design](docs/screenshots/neon.png) | ![Light theme](docs/screenshots/light.png) |

<sub>Real screenshots: Veyron running nested in KDE Plasma on an Intel HD
Graphics 3000 netbook, with `foot` terminals. Every style and colour above was
switched at runtime with `veyronctl theme …`.</sub>

## Highlights

- **Layouts:** pointer-driven tiling like Hyprland (the default), a
  Fibonacci spiral, endless scrolling columns, master-stack, dwindle, grid,
  center-tile, deck, monocle, an infinite canvas, a dynamic canvas (every
  window small on a loose ring) and `auto` (chosen from the window count), per
  workspace; floating windows, fullscreen, scratchpad, snap
  zones, picture-in-picture and window groups.
- **Looks:** five designs (`material`, `glass`, `flat`, `neon`, `minimal`) drawn
  on the GPU with rounded corners, rounded borders and soft shadows; server-side
  decorations, so apps do not draw their own title bars.
- **Material You:** one seed colour or preset generates the whole scheme, which
  colours window borders and is exported for waybar, GTK and eww. Dark/light,
  nine variants and contrast are switchable live.
- **Workspaces:** on-demand, named, persistent and special workspaces on a 2D
  grid, with an overview and per-monitor workspaces in the core.
- **Easy to configure:** one strict TOML file, reloaded automatically when you
  save it; `veyron --check-config` explains mistakes.
- **Scriptable:** `veyronctl` for every action, `veyronctl watch --waybar` and
  `veyronctl subscribe` push changes to bars instantly, session save/restore, app launcher and profiles.

## Quick start

```sh
curl -fsSL https://raw.githubusercontent.com/pabl0conepc-alt/Veyron-WM/main/install.sh | sh
```

```text
  ██╗   ██╗███████╗██╗   ██╗██████╗  ██████╗ ███╗   ██╗
  ██║   ██║██╔════╝╚██╗ ██╔╝██╔══██╗██╔═══██╗████╗  ██║
  ██║   ██║█████╗   ╚████╔╝ ██████╔╝██║   ██║██╔██╗ ██║
  ╚██╗ ██╔╝██╔══╝    ╚██╔╝  ██╔══██╗██║   ██║██║╚██╗██║
   ╚████╔╝ ███████╗   ██║   ██║  ██║╚██████╔╝██║ ╚████║
    ╚═══╝  ╚══════╝   ╚═╝   ╚═╝  ╚═╝ ╚═════╝ ╚═╝  ╚═══╝

  ╭─ What will happen
  │ Method      download the ready binary
  │ File        veyron-wm-linux-x86_64.tar.gz
  │ Into        ~/.local/bin
  │ Packages    2 (asks for your password)
  │ Config      create ~/.config/veyron/veyron.toml
  ╰─

  ❯ Install now
    Show every detail
    Build from source instead
    Cancel
```

The installer detects the system, shows the plan and changes nothing until you
choose *Install now* (it speaks English and Portuguese, following your locale):

| System | What it installs |
|---|---|
| NixOS (x86_64) | the flake, in your Nix profile |
| Debian 12+, Ubuntu 22.04+, Fedora, Arch, openSUSE Tumbleweed and their derivatives | the release binary (x86_64 or aarch64), verified with SHA-256, plus missing system libraries |
| Those systems with an older glibc, another CPU, or before the first release | a source build, with Rust from rustup when needed |
| Alpine and other musl systems | not supported yet |

Binaries go to `~/.local/bin`. An existing configuration is never overwritten.
Run the same command again to update. Options go after `sh -s --`:

```sh
curl -fsSL https://raw.githubusercontent.com/pabl0conepc-alt/Veyron-WM/main/install.sh | sh -s -- --dry-run
```

| Option | Does |
|---|---|
| `--yes` | do not ask (for scripts) |
| `--dry-run` | show the plan and change nothing |
| `--from-source` | build instead of downloading |
| `--release v0.3.0` | install that release |
| `--ref <branch>` | build a branch, tag or commit |
| `--prefix <dir>` | install to `<dir>/bin` |
| `--no-deps` | leave system packages alone |
| `--lite` | install the [lite edition](#lite-edition) |
| `--uninstall` | remove Veyron, keep the configuration |

From a clone, `./install.sh` builds that checkout.

### Lite edition

A smaller build for old or weak machines: the same window manager, but only
what it takes to run as a session. It is the same code built with every
optional feature off, published next to the full archive in each release
(`veyron-wm-lite-linux-<cpu>.tar.gz`).

```sh
curl -fsSL https://raw.githubusercontent.com/pabl0conepc-alt/Veyron-WM/main/install.sh | sh -s -- --lite
```

| | Full | Lite |
|---|---|---|
| Standalone session (DRM/KMS, libinput, libseat, hotplug) | yes | yes |
| Layouts, workspaces, floating, rules, bindings, profiles, config reload | yes | yes |
| Layer shell (bars, launchers), clipboard, session lock, idle, dmabuf | yes | yes |
| Nested window inside another desktop (`--nested`) | yes | no |
| Headless mode (`--headless`) | yes | no |
| Infinite canvas, zoom and pan, pointer tiling, every layout | yes | yes |
| Resizing windows with the mouse and keyboard (floating and tiled) | yes | yes |
| Notifications (top-left cards) and the `notify` action | yes | yes |
| App launcher on a tap of `super` | the sphere's own (or `behavior.launcher`) | fuzzel, wofi, rofi, bemenu |
| Pointer lock and confinement for games | yes | yes |
| Control socket and `veyronctl` (also overview, session recall) | yes | no |
| Settings app (`veyron-settings`, `super+s`) | shipped | not shipped; works if installed, `super+r` applies; otherwise `super+s` says it is missing |
| X11 apps (xwayland-satellite) | yes | no |
| Screenshots and screen sharing (wlr-screencopy), taskbars (foreign-toplevel) | yes | no |
| Animations | yes | no, every change is instant (notifications still slide and fade) |
| Material You schemes and colour files for bars/GTK | yes | fixed Material palette; `seed` only sets the accent |
| Rounded corners and shadows (GLSL) | yes | square solid borders |
| The sphere (desktop shell: swaying sphere, top pieces, second menu, power panel) | yes | no, the menu keeps the dot |
| Hot corners, smart workspace placement | yes | no |
| Configuration reload | on save (file polled every 2 s) and `super+r` | `super+r` only, so an idle session never wakes the CPU |
| `RUST_LOG` | full EnvFilter syntax, colours | plain `target=level` list, no colours |

`veyron --version` prints `(lite)` for this edition. The configuration file is
the same: settings for a missing feature are accepted and ignored.

Minimum requirements of the lite edition:

| | Minimum |
|---|---|
| CPU | any x86_64 (baseline instruction set, no AVX) or aarch64; one core is enough, the compositor idles at 0% |
| RAM | about 55 MB for the compositor, of which ~8 MB is Veyron and the rest the Mesa GPU driver; 512 MB for a usable session with a terminal, 1 GB or more with a web browser |
| GPU | a kernel modesetting (KMS) driver with GBM, EGL and OpenGL ES 2.0 through Mesa (Intel HD Graphics 2000/3000 or newer, AMD, Nouveau) |
| System | Linux with glibc 2.35+, logind or seatd |
| Disk | 3 MB (one binary) |
| Building from source | ~1.2 GB of RAM at peak with `-j2`, about 2 GB of disk |

Measured on an Intel Core i3-2370M with 4 GB of RAM; see
[PERFORMANCE.md](PERFORMANCE.md). Build it yourself with:

```sh
cargo build --profile release-lite -p veyron --no-default-features
# target/release-lite/veyron
```

Then, from inside your current desktop:

```sh
veyron
```

| Do this | Press |
|---|---|
| Open a terminal (`$TERMINAL`, foot, kitty, …) | `super+return` |
| Close a window | `super+q` |
| Move focus / move the window | `super+arrows` / `super+shift+arrows` |
| Next layout | `super+shift+l` |
| Switch workspace / send the window there | `super+1..5` / `super+shift+1..5` |
| Alt-tab | `alt+tab` |
| Float a window, then drag it | `super+space`, `super+left drag` |
| Resize a window | `super+right drag`, or `super+shift+left drag` on a touchpad (the edges nearest to where you grab move); tiled windows push the border they share with their neighbours |
| Resize from the keyboard | `super+alt+arrows` |
| Infinite canvas on/off | `super+alt+i` |
| Next design / dark-light / next colour | `super+alt+t` / `super+t` / `super+shift+t` (the window borders change colour; a notification says so) |
| Quit | `super+shift+e` |

All chords are listed under [Running](#running) and can be changed in the
configuration.

### Make it yours

```toml
# ~/.config/veyron/veyron.toml (saved changes apply immediately)
[theme]
seed = "ocean"        # or any #rrggbb
mode = "dark"
design = "glass"

[layout]
gap = 10
mode = "master-stack"
```

For a matching bar, copy [`contrib/waybar`](contrib/waybar) to
`~/.config/waybar/`: it shows Veyron's workspaces and layout through
`veyronctl watch --waybar` and recolours itself whenever the theme changes.

## Status

The window-management core and the headless protocol path are tested in CI,
and the nested GLES renderer, rounded corners, shadows and server-side
decorations have been checked on screen in a KDE Plasma session on Intel HD
Graphics 3000. Veyron runs as a standalone session (DRM/KMS, libinput,
libseat) from a display manager or a TTY, or nested inside an existing
session. The standalone backend drives one display; see the known gaps below.

See [the phase roadmap](ROADMAP.md) for verified behavior and remaining work.

What works:

- Rust workspace with three crates and no `unsafe` code.
- Scrollable tiling engine: columns, stacking, focus, viewport scrolling,
  column resizing, floating layer, fullscreen, on-demand workspaces.
- Additional tiling layouts: `master-stack`, `dwindle`, `grid`,
  `center-tile`, `deck`, `monocle`, `floating`, `orbit` and `auto` (dynamic
  tiling that resolves from the window count), selectable per workspace; see
  [Layouts](#layouts).
- Smart gaps, per-application window rules (float, opacity, blur, animation,
  scratchpad, named workspace, layout), scratchpad layer and per-app floating
  geometry memory.
- Snap zones (`snap left`, `snap center-third`, `snap maximize`, ...) and
  picture-in-picture docking (`pip top-right`), both on the focused window.
- Window groups: `group` adds the focused window to the previous window's group
  and keeps members adjacent, `group next`/`group prev` cycle inside it.
- Smart focus: `focus previous` returns to the last focused window.
- Multi-output policy: outputs are registered and unplugged at runtime
  (`Wm::add_output` / `remove_output`), each with its own workspaces and
  viewport; `output <direction>` moves focus to the monitor in that direction,
  `move-output <direction>` sends the focused window there and
  `workspace-output <direction>` takes the whole active workspace along.
  `Wm::snapshots()` returns one frame description per output.
- Veyron Profiles: named presets that patch only the layout and motion fields
  they set, applied at startup with `default_profile` and at runtime with
  `profile <name>`; `profile next` / `profile prev` cycle them in configuration
  order (bound to `super+p` by default). A profile that would leave the
  configuration invalid is refused instead of partially applied.
- Veyron Recall: `Wm::capture_session` / `restore_session` serialise the session
  (workspaces, windows with their announced app id and title, floating geometry)
  to TOML. `veyronctl session save FILE` captures it over IPC, and
  `veyronctl session restore FILE` restores policy state; it does not launch
  applications.
- Window identity: the app id and title a client announces on its first commit
  reach the core, so rules, opacity, Recall and `veyronctl state` use the real
  metadata instead of empty strings.
- Animation foundation: a `spring` and eased `RectAnimator` that integrate a
  `dt` supplied by the caller, plus duration and reduced-motion policy. The
  nested scene graph now interpolates window positions and schedules frames
  until transitions finish; motion is off by default. XDG client sizes still
  configure at their target, and no visual nested-session check has been
  recorded yet.
- Per-window motion policy: `[[rules]] animation = false` snaps one
  application's transitions, and switching workspaces slides the new one in
  from the direction the user travelled.
- Persistent workspaces: `[[workspaces]]` creates named workspaces with an
  optional grid position and layout at startup; `workspace special` toggles a
  scratch workspace and returns to the workspace it was opened from.
- Application launcher: `veyronctl launch <NAME>` resolves an installed XDG
  desktop entry by name or id, refuses entries that need a terminal, and starts
  the rest directly without a shell.
- Workspace overview: `Wm::overview` lays every workspace on the sparse grid and
  scales each workspace's windows into its tile; `veyronctl overview [--json]`
  exposes it for bars, scripts and a future overview surface.
- Layer-shell: `zwlr_layer_shell_v1` clients (waybar, notification daemons,
  wallpapers, OSDs, launchers) are mapped on the output and get frame
  callbacks and pointer input; their exclusive zones keep tiled and floating
  windows clear of them (fullscreen still covers the whole output), and a
  launcher asking for exclusive keyboard interactivity holds the keyboard
  while it is open.
- Smart workspace: with `behavior.smart_workspace`, every window the core places
  teaches it where that app lives, and its next window opens on the same output
  and workspace without switching the user away. Rules still win.
- Veyron Canvas: `canvas <dx> <dy>` moves every floating window of the workspace
  together, stopping each one at the output edge.
- Deterministic, unit-tested state machine (122 core tests plus integration
  tests) with no GPU or display server required.
- TOML configuration with strict validation and a documented default keymap.
- Versioned line-delimited JSON control protocol on a Unix socket
  (`veyronctl`) with request/response, size limits and stale-socket handling,
  plus `veyronctl subscribe`: a pushed event stream (`workspace`, `focus`,
  `windows`, `layout`, `theme` changes with the new state) for bars and shells.
- Pointer: `super` + left drag moves floating windows; `super` + right drag
  (or `super` + `shift` + left drag, for touchpads) resizes any window:
  floating ones freely, tiled ones by moving the border they share with their
  neighbours (split tree, scrolling column width, master ratio). Client title
  bars and borders can move/resize them too (`xdg_toplevel.move/resize`),
  and F11 / video-player fullscreen requests are honoured.
- Standalone session (`--drm`, the default without a host session): GBM
  swapchain on DRM/KMS with frames paced by vblank, hardware cursor plane,
  libinput keyboards, mice and touchpads (`[input]`), seat access through
  logind or seatd, `ctrl+alt+F1…F12` VT switching with session pause/resume,
  and display hotplug onto the next connected connector.
- Nested (winit) Wayland compositor: `xdg-shell` toplevels, SHM buffers,
  keyboard, pointer, wheel, `wl_output`, popups tracked, tiled layout rendered
  through Smithay's scene graph.
- Protocols for a daily desktop: `linux-dmabuf` v4 with feedback (GPU clients
  render on the GPU instead of falling back to software), clipboard and
  primary selection, `xdg_popup` grabs for menus, `ext-session-lock`
  (swaylock), `ext-idle-notify` and `idle-inhibit` (swayidle, video players),
  `wp_viewporter`.
- Headless runtime (`--headless`) that needs no display, GPU or DRM device, and
  end-to-end tests that drive it with a real `wayland-client` connection and
  assert on Veyron's own state: toplevel mapping, configure size against the
  tiling layout, focus and activation, workspace scrolling, and unmap on
  destroy.

Known gaps, deliberately out of this milestone (see `docs/ARCHITECTURE.md`):

- The standalone session drives one display on one GPU: the internal panel
  when connected, else the first connected monitor. A second monitor is not
  used yet (the core already models several outputs), there is no output
  scaling, and after a hotplug the output keeps its first name. It has not yet
  been run on the target hardware from a TTY.
- Only window positions animate: there are no closing transitions, and client
  sizes still jump to their target. Animated cursors show their first frame.
- X11 applications run through `xwayland-satellite` when it is installed
  (`behavior.xwayland`, on by default; not in the lite edition).
- `wlr-screencopy` serves screenshots (`grim`) and, through
  `xdg-desktop-portal-wlr`, screen sharing; frames are shared-memory only (no
  dmabuf). Input methods are not implemented.
  Layer-shell keyboard focus and exclusive zones are tested headlessly but not
  yet checked with real bars and launchers.
- Blur is not drawn. On Intel HD Graphics the faint edge of shadows shows a
  slight dotted dithering pattern in the nested window; the `flat` design
  avoids it.

## Building

Requirements: Rust 1.97+ (required by `material-colors`), a C toolchain,
`pkg-config`, the EGL/Mesa development packages and, for the standalone
session, libinput, libudev, libgbm, libseat and libdrm. The nested backend
needs a running Wayland or X11 session.

```sh
cargo build --release          # builds veyron and veyronctl
cargo test                     # core, IPC and headless protocol suites
cargo build --profile release-lite -p veyron --no-default-features   # lite edition
```

Cargo features of the `veyron` crate, all on by default: `nested`, `headless`,
`ipc`, `fancy-decorations`, `material-you`, `animations` (plus `overview` and
`session`, which `ipc` turns on).

### Releasing

`.github/workflows/installer.yml` builds the downloads on every pull request
and installs them on clean distributions. Pushing a tag that matches the
version in `Cargo.toml` (for example `v0.3.0`) publishes them as a GitHub
release once those jobs pass; until then the installer builds from source.

### Nix

The repository includes a locked Nix flake for `x86_64-linux`. Build it from a
checkout with:

```sh
nix build .#default
./result/bin/veyron --help
nix profile install .#default
```

The package build is also checked by GitHub Actions. The first CI build for this
flake is pending; nested runtime support still needs validation on the target.

### Arch Linux

`packaging/arch/PKGBUILD` builds a `veyron-wm-git` package from the default
branch on GitHub. It runs the full test suite in `check()` and installs
`veyron`, `veyronctl`, the README and a Wayland session file:

```sh
sudo pacman -S --needed base-devel git
cd packaging/arch
makepkg -si
```

To build with plain cargo instead, install the toolchain and the libraries the
compositor loads at runtime (`libwayland-client`, `libxkbcommon` and `libEGL`
are opened with `dlopen`), plus a Mesa driver for the nested renderer:

```sh
sudo pacman -S --needed base-devel rust pkgconf wayland libxkbcommon libglvnd libffi mesa \
    libinput systemd-libs seatd libdrm
cargo build --release --workspace --locked
XDG_RUNTIME_DIR="$(mktemp -d)" cargo test --workspace --locked
```

Arch's `rust` package is recent enough for the 1.97 minimum. CI builds the
PKGBUILD with `makepkg` in an `archlinux:latest` container on every push.

The package installs `/usr/share/wayland-sessions/veyron.desktop`, so display
managers (SDDM, GDM, greetd) list a Veyron session. See
[Standalone session](#standalone-session).

### Debian and Ubuntu

A `.deb` is built with [`cargo-deb`](https://github.com/kornelski/cargo-deb)
from the metadata in `crates/veyron/Cargo.toml`. Distribution `rustc` packages
are older than the 1.97 minimum, so install the toolchain with
[rustup](https://rustup.rs):

```sh
sudo apt install build-essential pkg-config git curl \
  libwayland-dev libxkbcommon-dev libegl-dev libffi-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
cargo install cargo-deb --locked
cargo deb -p veyron --locked
sudo apt install ./target/debian/veyron-wm_*.deb
```

The package installs `veyron`, `veyronctl`, the README and the Wayland session
file, and depends on `libwayland-client0`, `libxkbcommon0`, `libegl1` and
`libffi8` explicitly, because those libraries are opened with `dlopen` and
`dpkg-shlibdeps` cannot see them. The same session-file caveat as on Arch
applies: start Veyron from inside your existing desktop.

CI (`.github/workflows/debian.yml`) runs the test suite, builds the package in
`debian:trixie` and `ubuntu:24.04` containers, installs it with `apt` in a
clean container of the same release and smoke-tests the headless compositor
through `veyronctl`.

## Running

### Standalone session

Pick **Veyron** in your display manager, or log in on a text console
(`ctrl+alt+F3`) and run:

```sh
veyron            # no WAYLAND_DISPLAY/DISPLAY here, so this is --drm
```

Veyron takes the seat through logind (or seatd, if it runs), opens the primary
GPU and drives the laptop panel, or the first connected monitor. Children get
`WAYLAND_DISPLAY`, `XDG_SESSION_TYPE=wayland` and `XDG_CURRENT_DESKTOP=Veyron`,
which is also exported to D-Bus activated services. `ctrl+alt+F1…F12` switches
virtual terminals; `super+shift+e` quits.

The keyboard follows the system layout (`localectl set-x11-keymap br abnt2`)
unless `[input]` sets one:

```toml
# ~/.config/veyron/veyron.toml
[input]
keyboard_layout = "br"
keyboard_variant = "abnt2"
```

### Settings app

`veyron-settings` (`super+s`, or "Veyron Settings" in the launcher) edits
`veyron.toml` from a window, every setting of it: ready-made themes (Liquid
Glass, Breeze, Adwaita, Nord, Catppuccin, Dracula, Material You; one click
writes the colours, window style, sphere and volume look), appearance and theme (with
a live look at the scheme and the window style), windows, layout, motion,
behaviour, keyboard and mouse, the bars and the sphere with its menu, the
dashboard and its widgets, volume, wallpaper folders, shortcuts, hot
corners, workspaces, window rules, profiles and startup commands. The search
at the top finds any setting on any page. Every shortcut shows what it does in words, and the
filter finds it by that too ("open terminal"); the **Shortcuts** row of the
sphere's power panel opens this page with the cursor in the filter
(`veyron-settings --page shortcuts --search`). A shortcut is recorded by clicking
it and pressing the keys (a chord Veyron already uses never reaches the app:
type it instead); a chord taken by another shortcut is refused. Lists of
entries (rules, profiles, workspaces, menu items, widgets) add, edit,
reorder and remove entries field by field. Tiled beside another window, the
sidebar keeps only its icons. It speaks Portuguese or English from your
locale, wears Veyron's own Material You colours and embeds Inter (OFL).

Every change is checked with the compositor's own parser and saved at once,
keeping your comments; Veyron applies it in a moment (`super+r` in the lite
edition). The ↺ button next to a setting removes it from the file, so the
default applies again. `veyron-settings --config <path>` edits another file.

It ships with the full edition (release archive, Arch and Debian packages);
from a checkout, `cargo run --release -p veyron-settings`.

### Screen sharing and taskbars

Screen sharing (OBS, Discord, browsers) and portal screenshots go through
`xdg-desktop-portal-wlr` (`pacman -S xdg-desktop-portal-wlr`): the packages
and `install.sh` add the portal configuration that routes a Veyron session to
it, capturing the screen without asking which output (Veyron drives one) at
up to 30 fps. `grim` works directly.

waybar's `wlr/taskbar` and docks such as nwg-dock list the open windows;
clicking one focuses it, switching to its workspace. Both need the full
edition.

### Notifications

Veyron says what changed in small cards at the top-left corner of the screen:
"O sistema mudou de cor" / "The system changed colour" after `super+t`,
`super+shift+t` or `super+ctrl+t` (often only the focused window's border
shows it), the window style after `super+alt+t`, the layout after
`super+shift+l` or `super+alt+0..8`, the infinite canvas turned on (with its
controls) or off, the profile, a configuration that was applied or rejected
(with the parser's message, so a typo never fails silently), and a key that
starts a program that is not installed. The text follows your locale
(Portuguese or English).

Each card has an × to close it. After a few seconds it rises while it fades
away and the cards below move up; while the pointer rests on a card it
stays. Both editions draw them with a small built-in font, without a
notification daemon; desktop apps' notifications (`notify-send`) still go to
mako, dunst or swaync if you run one.

```toml
[behavior]
notifications = true         # false: only the `notify` action shows cards
notification_timeout = 4     # seconds (1-60); +2 s for cards with a description
```

A broken configuration file no longer keeps the session from starting:
Veyron starts with the defaults and shows the error.

### Utilities

Small things the full edition does on its own, with no extra program:

| Keys | Action | What it does |
|---|---|---|
| `super+/` | `keys` | Every shortcut of your `[bindings]`, grouped and described in your language. Type to search; Escape clears the search, then closes. |
| `super+v` | `clipboard` | The last 50 texts copied in any app. Type to search, Enter or a click copies (ctrl+v pastes it), Delete forgets one, shift+Delete all. |
| `super+n` | `quiet toggle` | Do not disturb: notifications wait in the centre until it ends. `quiet 30m`, `quiet 2h`, `quiet on`, `quiet off`. |
| | `night-light toggle` | Warmer colours. `on` and `off` override the schedule until `night-light auto`. |
| | `welcome` | The welcome screen shown on the first login: pick a rice with one click and see the shortcuts for day one. |

The clipboard history is kept in memory only, never written to disk, and is
gone when Veyron exits. Copies a password manager marks as secret (KeePassXC
and others set `x-kde-passwordManagerHint`) are not kept. A text picked from
the history is served by Veyron itself, so it can still be pasted after the
app that copied it has closed.

The night light changes the screen's gamma table: it costs the GPU nothing,
turns gradually (a second or two) and gives the console its colours back
when Veyron exits. It works in a standalone session (started from a TTY),
not nested inside another desktop.

```toml
[night_light]
enabled = true          # follow the schedule below
temperature = 4500      # kelvin: 6500 is neutral, 4500 gentle, 3000 strong
start = "20:00"
end = "06:30"           # earlier than start: the next morning
```

The screen's mode (resolution and refresh rate) is set on the Display page
of `veyron-settings`, which asks to keep a new mode and goes back by itself
after 15 seconds without an answer. `veyronctl outputs` lists the modes and
`veyronctl output-mode 1920x1080@60` switches until the configuration changes.
Output tools that speak `wlr-output-management` (`wlr-randr`, `wdisplays`,
`kanshi`) work too. Veyron drives one screen at scale 1; standalone sessions
only.

```toml
[output]
mode = "auto"           # or "1920x1080" (fastest refresh) or "1920x1080@59.94"
```

The welcome screen comes once, on the first login in a real session; a
file in `~/.local/state/veyron/welcomed` remembers it. `veyronctl welcome`
opens it again.

### Launching apps

Tap `super` on its own (press and release it without typing, clicking or
scrolling meanwhile) to open the app launcher. The full edition unrolls its
own out of the sphere (see below) unless `behavior.launcher` names one. The
lite edition opens a small launcher in the middle of the screen:
the system's apps with a search field. Tap again to close it. It is fuzzel in
Veyron's theme colours when installed (`pacman -S fuzzel`), otherwise wofi,
rofi or bemenu.

```toml
[behavior]
super_tap = "launcher"            # any action; "" turns the tap off
launcher = "wofi --show drun"     # your own launcher; "" picks one
```

### The menu

A small dot sits in the top-left corner. Click it (or run the `menu` action)
and the menu grows out of it into three bars along the top of the screen:

- left: the system (host, kernel, uptime) and the latest notifications;
- centre: the dashboard (clock and date, processor, memory, battery, load),
  refreshed every two seconds while open;
- right: power: lock, suspend, restart, shut down and leave Veyron.
  Restarting, shutting down and leaving ask for a second click.

The dot is elastic: hold it and drag, and it stretches towards the pointer up
to a limit; let go and it springs back with a little jelly bounce. Open bars
float gently. A click anywhere else folds the menu back into the dot.

```toml
[menu]
mode = "compact"   # the dot (default); "normal" keeps the bars open; "off"
float = true       # the open bars drift up and down a little
```

It is drawn by the compositor itself, so it works the same in the lite
edition. Notifications start below the dot.

#### The sphere (full edition)

The full edition replaces the dot with a bigger sphere that sways and
breathes gently in the top-left corner (it holds still while a window is in
fullscreen). The lite edition keeps the dot described above.

- **The sphere's look** (`[menu.orb] style`): `siri` (Veyron's mark: a
  dark glass orb with ribbons of coloured light inside, the default),
  `liquid` (a glossy drop in three colours of the theme), `pearl` (glass),
  `flat` (a Material You disc with a soft halo) or `classic`.
- **Compact** (`mode = "compact"`): only the sphere; the pieces below come
  down from the top edge on demand (see hiding).
- **Expanded** (`mode = "normal"`, or the `menu` action to switch): three
  pieces hang from the top edge, fused to it with concave corners: the
  sphere's own on the left, the date in the centre and the clock on the
  right. Hover the centre and the dashboard comes down; move away and it
  folds back. Its first row has the time, rings for processor, memory and
  battery, and the system with the latest notifications; the second the
  music playing (any MPRIS player, read with `busctl`; previous, play/pause
  and next buttons), the month with today marked and the weather (wttr.in
  through `curl`, fetched at most every 30 minutes and only while the
  dashboard opens). Each card can be turned off in `[menu.orb]`
  (`clock_card`, `meters_card`, `system_card`, `media_card`,
  `calendar_card`, `weather_card`). Hover the clock and the power panel
  unrolls from it: shut down, restart, hibernate, lock and Shortcuts.
  Restarting, shutting down and hibernating ask for a second click.
- **Hiding** (`[menu] autohide = true`, the default): expanded, the pieces
  slide up out of the way while a window touches them; compact, they are
  hidden all the time. Push the pointer against the top edge over one of
  them and they come down; 0.4 s after the pointer leaves them (and any
  panel they opened) they go again. Windows keep the whole screen.
- **Click the sphere** (or tap `super+shift`: press both and release them
  without typing anything else) for the second menu. It grows out of the
  sphere and holds the entries you list; none are preset.
- Hold the sphere still for half a second for the edit mode; drag it and it
  stretches, then springs back.
- **Tap `super`** (with no `behavior.launcher` of your own), or rest the
  pointer on the sphere's corner in the expanded state, and the app launcher
  unrolls out of the sphere like a magic lamp: a tall panel down the left
  side with the installed apps, one per row: the icon (from your icon theme,
  PNG or SVG; the initial when an app has none) and the name beside it. A
  highlight glides behind the row under the pointer and its icon grows a
  little. The wheel scrolls the list. Click an app: its icon recoils, the panel rolls
  back into the sphere and the app starts. A click elsewhere, or another
  tap, closes it.

```toml
[menu.orb]
radius = 16      # 8–40 pixels
sway = true      # the sphere sways and breathes

[[menu.orb.items]]          # the second menu, in order
label = "Terminal"
action = "terminal"         # any action, as in [bindings]

[behavior]
super_shift_tap = "orb-menu"   # any action; "" turns the tap off
```

The lite edition reads these keys and ignores them, so one file serves both.

#### Editing the menu

Click **Edit menu** (bottom left while the menu is open), hold the dot for
half a second, or run the `menu-edit` action. In the edit mode:

- drag a bar by its edge to move it: it docks to the screen's edges and
  centre and to other bars (aligned, or beside them with a gap);
- drop a bar on another one and the two swap places;
- drag the bottom-right corner to resize a bar; `×` removes it (its widgets
  go back to the tray);
- drag a widget to another bar, into empty space for a bar of its own, or
  onto the toolbar to put it away; widgets in the tray (`+ Name`) are dragged
  into bars the same way;
- **New bar** adds an empty bar, **Reset** goes back to the default three,
  **Done** (or clicking the dot) leaves the edit mode.

The layout is saved to `~/.local/state/veyron/menu-layout.toml`. Widgets of
your own show the first lines a command prints, refreshed while the menu is
open:

```toml
[[menu.widgets]]
name = "Disco"
command = "df -h / | tail -1 | awk '{print $3 \" de \" $2}'"
every = 10   # seconds between runs (default 30)
```

#### The glass shell (full edition)

`[shell] style = "glass"` swaps the sphere and its bars for a desktop shell
of frosted glass: a menu bar along the top, a dock along the bottom, a
control centre and an app grid. The **Liquid Glass** theme in the settings
app turns it on. It is drawn from scratch: no third-party artwork, icons,
fonts or names.

- **Menu bar.** On the left: the shell's mark (system menu: settings,
  shortcuts, wallpaper, reload, lock, suspend, hibernate, reboot, power off,
  log out; the last ones ask for a second click), the focused app (full
  screen, maximize, float, centre, picture in picture, pin, close), View
  (launcher, terminal, zoom, special workspace, scratchpad), Layout (every
  layout, the current one ticked), Spaces (each workspace) and Profiles.
  Each item shows its key binding. On the right: battery, the control
  centre's button and the clock. Windows keep clear of the bar.
- **Dock.** Pinned apps, then running ones (a dot under each), then the
  apps tile. Icons grow under the pointer, and the name shows above the
  hovered one. A click starts an app, or brings its windows forward one by
  one. It hides in full screen, and while a window is maximized (the green
  button): the window takes its place and the dock comes up at the bottom
  edge. `dock_autohide` hides it that way all the time.
- **Control centre.** Wi-Fi (`nmcli`), Bluetooth (`rfkill`, when there is
  an adapter), do not disturb (holds back notifications), dark mode,
  brightness (through logind, no root needed), volume (the `[osd]` backend),
  what is playing (MPRIS) and buttons for the next layout, the wallpaper
  picker, locking and settings.
- **App grid.** Super, or the dock's apps tile, opens every installed app
  over the blurred wallpaper. Typing filters by name (accents and case
  ignored); the arrows and Enter pick one; the wheel or the dots turn the
  page; Escape clears the search, then closes.
- **Title bars.** Each window gets a bar with its title and three buttons
  on the left: close, minimize, maximize (the symbols show under the
  pointer). Dragging the bar moves a floating window; a double click
  maximizes. A minimized window leaves the screen and comes back from its
  dock icon. A right click on a dock icon offers a new window, keeping or
  removing it from the dock, and quitting; in the app grid, a right click
  adds any app to the dock.
- **Glass.** Every panel shows a blurred, slightly more saturated copy of
  the wallpaper through its tint. The copy is made once per wallpaper, on
  the wallpaper's worker thread; nothing is blurred per frame.

```toml
[shell]
style = "glass"        # "veyron" (the sphere, default) or "glass"
dock = ["firefox", "kitty", "org.kde.dolphin", "veyron-settings"]
dock_size = 46         # 32–96 pixels
magnify = true         # icons grow under the pointer
dock_autohide = false
titlebars = true       # close, minimize and maximize over each window
```

A launcher of your own (`[behavior] launcher`) still wins over the app grid.
The lite edition reads these keys and ignores them.

### Desktop widgets

Cards on the desktop, between the wallpaper and the windows, in any shell
(full edition). Each `[[desktop.widgets]]` entry is one card:

```toml
[[desktop.widgets]]
kind = "clock"         # clock, analog-clock, calendar, system, battery,
x = 48                 # weather, media, note or command
y = 64                 # negative x/y count from the right/bottom edge

[[desktop.widgets]]
kind = "system"        # processor and memory with two minutes of history
x = -40
y = -40
style = "solid"        # glass (frosted wallpaper, the default), solid or none

[[desktop.widgets]]
kind = "note"
text = "Ligar pro João\nComprar pão"

[[desktop.widgets]]
kind = "command"
text = "uptime"        # its first 8 lines of output
every = 60             # seconds between runs
```

Drag a card with the left button wherever no window covers it; where you
let go is written back to its `x` and `y`, keeping a card counted from the
right or bottom counted from there. The music card's buttons work, and the
weather comes from wttr.in. A card is drawn again only when what it shows
changes (the clock once a minute, the system every two seconds). The
settings app lists them on its **Desktop widgets** page (`veyron-settings
--page desktop`).

### Wallpaper

Veyron draws the wallpaper itself (PNG, JPEG or WebP), scaled to cover the
screen. The picker (the `wallpaper-picker` action) is a deck of tall,
slanted cards across the screen, after
[hyprquickpaper](https://github.com/iamsurjog/hyprquickpaper), over a
darkened screen: at the bottom, or in the middle with the glass shell (its
dock stays clear). It opens on the picture in use; the wheel or a drag
scrolls it. Click a card, or walk the deck with the arrows (or `h`/`l`), and
the new picture sweeps in as a wave from the top-right corner to the
bottom-left one; Enter, space or Escape put the deck away. The choice is
written to `[wallpaper] image` in the config file, keeping everything else
in it. The **+** card at the end opens a file chooser (`kdialog`, or
`zenity`) and copies the pictures you pick into the first folder, so they
join the deck.

```toml
[wallpaper]
image = "~/Imagens/Wallpapers/mar.jpg"
# folders the picker lists; empty means ~/Imagens/Wallpapers,
# ~/Pictures/Wallpapers, ~/.local/share/wallpapers, /usr/share/backgrounds
# and /usr/share/wallpapers (KDE packages count once)
folders = []
```

#### Video and animated wallpapers

```toml
[wallpaper]
video = "~/Vídeos/chuva.mp4"   # looped, no sound; wins over shader and image
shader = "aurora"              # aurora, flow, waves, or a .frag file
fps = 30                       # 1–60: the most, a slower video keeps its own
pause_on_battery = true
```

The video is decoded and scaled to cover the screen by `ffmpeg` in its own
process: on the GPU through VA-API when the codec allows (H.264 on older
Intel graphics), on the processor otherwise. Frames come as NV12 (1.5 bytes
a pixel) and a shader turns them into colour (BT.709). A 1080p H.264 video
at 24 fps on 1366×768 takes about a quarter of one core of an i3-2370M
(Intel HD 3000), `ffmpeg` and Veyron together. A worker thread reads one
frame per tick; a video that is not read waits on its pipe, so a paused one
costs nothing:
it holds still behind the lock screen, under a fullscreen or maximized
window, and on battery. The shaders run on the GPU in the theme's colours
(kept dark in either mode). A shader of your own is GLSL ES 1.00 with the
uniforms `time`, `resolution`, `deep`, `base` and `accent` (vec3) and
`pixel()` for the pixel from the top-left corner. `veyronctl wallpaper
<video>` plays a video for the session. The picker (`super+w`) lists the
videos in your wallpaper folders next to the pictures, each card showing a
frame from the video and a ▶ (made once by `ffmpeg` and cached); a click
plays it and writes `video` to the config, keeping `image` as the fallback.
Its **+** card takes videos too (mp4, webm, mkv, mov, m4v) and copies them
into the first folder. Picking a picture clears `video` and `shader`. The
glass panels frost the video's first frame.

The settings app has a **Wallpaper** page (`veyron-settings --page
wallpaper`) for the picture and the folders the picker reads.
`veyronctl wallpaper <file>` (or a binding to `wallpaper <file>`) changes it
for the session. Pictures are decoded on worker threads; thumbnails are cached
in `~/.cache/veyron/thumbs`. A `swaybg` or other layer-shell wallpaper still
draws above Veyron's. The lite edition has no wallpaper support and keeps the
plain `appearance.background` colour.

### Volume

The media keys (`XF86AudioRaiseVolume`, `XF86AudioLowerVolume`,
`XF86AudioMute`) run the `volume up`, `volume down` and `volume mute`
actions: Veyron changes the default output through PipeWire (`wpctl`) or
PulseAudio (`pactl`) and shows the level. Holding a key repeats at the
keyboard's rate. Above 100 % the bar grows out of its place and turns red,
up to `max`.

```toml
[osd]
style = "compact"   # a bar hanging from the top edge; "expanded": a square low on the screen
backend = "auto"    # "pipewire", "pulseaudio"; auto picks wpctl, then pactl
step = 5            # percent per press (1-25)
max = 150           # ceiling in percent (100-500)
timeout = 1.5       # seconds on screen after the last change
```

A `[bindings]` table of your own replaces the defaults: add the three keys to
it to keep them.

### Arranging windows

Each workspace is either tiled automatically or an infinite canvas:

| Press | Arrangement |
|---|---|
| `super+alt+i` | infinite canvas on/off |
| `super+alt+0` | pointer tiling (default): a new window splits the window under the pointer, on the pointer's side, like Hyprland |
| `super+alt+1` | Fibonacci spiral |
| `super+alt+2` | dwindle |
| `super+alt+3` | master-stack |
| `super+alt+4` | center-tile |
| `super+alt+5` | grid |
| `super+alt+6` | deck |
| `super+alt+7` | monocle |
| `super+alt+8` | scrolling columns (niri) |
| `super+alt+9` | dynamic canvas: every window small on a loose ring |

On the infinite canvas windows float wherever you put them, beyond the edges
of the screen; a notification confirms it is on and lists its controls. A new window opens centred on the pointer; if a window is
already there, it opens right beside it instead of on top. Turning the canvas
on keeps the current arrangement; turning it off tiles everything again with
the layout used before and resets the view.

On the dynamic canvas (`layout orbit`) every window of the workspace is drawn
small, in a slightly irregular ring around the middle of the screen. Windows
never jump: every change is animated, even with `[motion]` off (only
`reduce_motion` stops it).

| Do this | To |
|---|---|
| click a small window | bring it up to fill the screen; clicks reach it from then on |
| click the margin around the window that fills the screen | send it back to the ring |
| `super+a` | bring the focused window up, or send it back |
| drag a small window with the right button | move it; dropped on another window, the two trade places |
| the wheel over a small window | make it bigger or smaller; the others shrink and move out to make room |
| `super+shift+a` | turn the ring slowly around the middle, or stop it |

Every window keeps the size of the screen and is only drawn scaled, so
bringing one up is smooth and the application never has to redraw at a new
size. A turning ring steps 30 times a second to stay light on the CPU.

The Fn key cannot be bound: laptops handle it in the keyboard firmware and
never send it to the system, so no compositor sees it.

On the infinite canvas the view is a camera you move with the mouse, as on
driftwm. Tiled workspaces always show the plain view: zooming does nothing
there, and leaving the canvas resets the camera.

| Do this | To |
|---|---|
| `super+wheel`, or the wheel over the empty background | zoom in and out at the pointer (the spot under it stays put) |
| drag the empty background with the left button | pan the view |
| two fingers on a touchpad over the background | pan the view |
| pinch with three fingers | zoom at the pointer |
| `super+shift+equal` / `super+shift+minus` | zoom in / out at the pointer |
| `super+0` | back to the plain view |

Zooming out shows the whole row of columns. Panels and the pointer keep
their size, clicks and typing still reach the window under the pointer, and
while the view is moved windows get plain square borders. `zoom
in|out|reset` works from bindings and `veyronctl`.

Touchpad gestures (on by default, `behavior.touchpad_gestures`): a
three-finger swipe moves between columns (sideways) or workspaces (up and
down), a four-finger swipe walks the workspace grid in any direction, and the
view follows your fingers. Two-finger pinches and scrolling reach the app
under the pointer, so browsers and image viewers zoom as usual.

Lock and idle work with the usual tools, for example
`startup = ["waybar", "swayidle -w timeout 300 swaylock before-sleep swaylock"]`.

### Nested

`veyron --nested` (the default inside a running desktop) opens a window in
your current session and serves a new Wayland socket to its children.

```sh
# 1. start the compositor
target/release/veyron

# Veyron prints the socket it created; in another terminal:
export WAYLAND_DISPLAY=wayland-1     # use the name printed by veyron
target/release/veyronctl state

# 2. launch a client (any toolkit works)
foot                                  # or any Wayland app
```

Veyron sets `WAYLAND_DISPLAY` for processes it spawns through actions, so
`super+return` starts the terminal from your configuration inside the nested
session.

### Headless

`--headless` runs the same `Display`, protocol handlers and window manager
without a window, GPU or DRM device. It is meant for tests, CI and debugging:
clients connect to a normal Wayland socket and everything except rendering
works.

```sh
target/release/veyron --headless --output-size 1920x1080 \
    --wayland-display veyron-headless
# from another terminal, with XDG_RUNTIME_DIR set the same way:
WAYLAND_DISPLAY=veyron-headless foot
target/release/veyronctl quit
```

`--output-size` sets the logical output size the layout is computed for
(default `1920x1080`). `veyronctl quit` shuts it down cleanly and removes its
control and Wayland sockets.

Default keybindings (all configurable):

| Chord | Action |
| --- | --- |
| `super+return` | open a terminal (`$TERMINAL`, then foot, kitty, alacritty, …) |
| `super+q` | close the focused window |
| `super+left/right/up/down` | focus column / row |
| `super+shift+left/right/up/down` | move window into a column / swap rows |
| `super+minus` / `super+equal` | shrink / grow the focused column |
| `super+alt+arrow` | resize the focused window by 32 logical pixels (a tiled one takes the space from its neighbour) |
| `super+alt+shift+arrow` | move the focused floating window by 32 logical pixels |
| `super+c` | center the focused column |
| `super+f` | toggle fullscreen |
| `super+space` | toggle floating |
| `super+shift+l` | cycle layout (scroll → master-stack → dwindle → auto → grid → center-tile → deck → monocle → floating) |
| `super+p` | apply the next profile (cycles through `[[profiles]]`) |
| `super+shift+s` | send the focused window to / recall it from the scratchpad |
| `super+1` … `super+5` | switch workspace |
| `super+bracketright` / `super+bracketleft` | next / previous workspace |
| `super+ctrl+arrow` | navigate the sparse 2D workspace grid |
| `super+ctrl+shift+arrow` | move the focused window to a neighboring workspace |
| `super+comma` / `super+period` | focus the monitor to the left / right |
| `super+shift+comma` / `super+shift+period` | move the focused window to the left / right monitor |
| `super+ctrl+comma` / `super+ctrl+period` | move the active workspace to the left / right monitor |
| `super+m` | maximize / restore the focused window |
| `super+o` | pin the focused window to every workspace |
| `super+ctrl+wheel_down` / `super+ctrl+wheel_up` | next / previous workspace |
| `super+wheel` | zoom at the pointer (infinite canvas) |
| `super+r` | reload the configuration |
| `super+shift+e` | quit |

## Configuration

`$XDG_CONFIG_HOME/veyron/veyron.toml` (or `~/.config/veyron/veyron.toml`).
Veyron starts with built-in defaults when the file does not exist; a file that
exists but is invalid is reported and refused rather than silently ignored.

```sh
target/release/veyron --print-config > ~/.config/veyron/veyron.toml
```

```toml
# Commands started once at launch (root key, before any table):
startup = ["waybar"]

# Profile applied at startup; must exist in [[profiles]] below.
default_profile = "coding"

[layout]
gap = 8                      # pixels between columns and stacked windows
outer_margin = 12            # margin around the tiled area
default_column_ratio = 0.5   # new column width, fraction of the viewport
min_column_ratio = 0.2
max_column_ratio = 1.0
mode = "scroll"              # scroll | master-stack | dwindle | grid |
                             # center-tile | deck | monocle | floating | auto
smart_gaps = false           # 0 gap for one window, tighter when dense
master_ratio = 0.6           # master width in master-stack, deck, center-tile
center_focused_column = "never"  # scroll: never | always | on-overflow

[appearance]
background = "#101014"

# Material You scheme: window borders, and colour files for bars and widgets.
[theme]
seed = "ocean"               # #rrggbb or a preset: material, ocean, forest,
                             # ember, amber, teal, rose, slate
mode = "dark"                # dark | light
variant = "tonal-spot"       # vibrant, expressive, fidelity, content, neutral,
                             # monochrome, rainbow, fruit-salad
contrast = 0.0               # -1.0 (reduced) .. 1.0 (high)
design = "material"          # material, glass, flat, neon, minimal
# Optional overrides of the design's values:
border_width = 2             # 0 disables borders
corner_radius = 12           # 0 keeps square corners
shadow_size = 18             # 0 disables the drop shadow
shadow_opacity = 0.35
inactive_opacity = 1.0       # dim unfocused windows (0.1 .. 1.0)
dim_inactive = 0.0           # darken unfocused windows (0.0 .. 0.9)
# border_active = "#ffb4abff"  # override primary / outline_variant
use_surface_background = true
export = true                # write ~/.local/state/veyron/theme/*

[motion]                     # layout transitions; off by default
enabled = false              # animate retiles and workspace switches
duration_ms = 180
reduce_motion = false        # snap instantly for reduced-motion preferences

[behavior]
remember_geometry = true     # restore floating geometry per app id
smart_workspace = false      # new windows open where their app already lives
focus_follows_mouse = false  # focus the window under the pointer

# Keyboard for every backend; pointer and touchpad in a standalone session.
[input]
keyboard_layout = ""          # "br", "us,br"; empty: XKB_DEFAULT_*, else localectl
keyboard_variant = ""         # "abnt2"
keyboard_model = ""
keyboard_options = ""         # "grp:alt_shift_toggle,caps:escape"
repeat_delay = 200            # ms before a held key repeats
repeat_rate = 25              # repeats per second
tap_to_click = true
natural_scroll = false
disable_while_typing = true
pointer_speed = 0.0           # -1.0 … 1.0
flat_acceleration = false

# Per-application rules, evaluated in order; later fields win.
[[rules]]
app_id = "org.mozilla.firefox"
title = "Picture-in-Picture"
floating = true

[[rules]]
app_id = "mpv"
floating = true
opacity = 0.95
blur = true
animation = false            # do not animate this application

[[rules]]
app_id = "signal"
workspace = "chat"
layout = "dwindle"

# Workspaces that exist when the compositor starts, on the primary output.
# `x`/`y` pin a place on the sparse grid; without them the workspace is appended
# after the existing ones. `workspace special` toggles a scratch workspace.
[[workspaces]]
name = "code"
layout = "dwindle"

[[workspaces]]
name = "chat"
x = 3
y = 0

# Named presets: only the fields listed here are overridden, everything else
# keeps its current value. `profile <name>` applies one at runtime.
[[profiles]]
name = "coding"
[profiles.layout]
gap = 4
mode = "master-stack"
smart_gaps = true
[profiles.motion]
enabled = true
duration_ms = 120

[[profiles]]
name = "cinema"
[profiles.layout]
gap = 24
outer_margin = 32
mode = "scroll"

[bindings]
"super+return" = "spawn foot"
"super+left" = "focus left"
"super+shift+left" = "move left"
"super+f" = "toggle-fullscreen"
```

Rules accept `app_id` and/or `title` globs (`*`, `?`) and may set `floating`,
`opacity` (`0.0..=1.0`), `blur`, `scratchpad`, `workspace` and `layout`. A rule
without a match key is rejected rather than applied to every window.

Profiles accept `name` (required, no whitespace) and `[profiles.layout]` /
`[profiles.motion]` patches. Applying a profile reflows
every workspace on every output, so a margin change is visible immediately;
`mode` also selects that layout for all workspaces. `profile next` / `profile
prev` apply the next or previous entry in configuration order, so `next` and
`prev` are reserved profile names. Duplicate names, an unknown `default_profile`
and patches that violate the layout ratios are configuration errors.

Binding values use the same action grammar as the control protocol, so anything
`veyronctl` can do can be bound to a key. Besides focus/move/workspace actions
there are `snap <zone>` (halves, quadrants, thirds, `center`, `maximize`),
`pip [corner]`, `group`, `group next|prev`, `focus previous` and the monitor
`output <direction>`, `move-output <direction>` and
`workspace-output <direction>` actions. If a `[bindings]` table is present it
replaces the default keymap entirely; omit it to keep the defaults.

Window-management extras borrowed from other compositors:

| Action | Default chord | Does |
|---|---|---|
| `focus-cycle next\|prev` | `alt+tab`, `alt+shift+tab` | cycle through visible windows |
| `move-to-workspace <n>` | `super+shift+1..5` | send the window to workspace n and follow it |
| `center-floating` | `super+shift+c` | center the focused floating window |
| `gaps <±px>` | `super+ctrl+minus/equal` | change the inner gap live (0–64 px) |
| `opacity <±%>` | `super+alt+minus/equal` | change the focused window's opacity (min 10%) |
| `theme toggle` | `super+t` | switch dark/light |
| `theme next` | `super+shift+t` | next preset seed colour |
| `theme variant next` | `super+ctrl+t` | next Material scheme variant |
| `theme seed <#hex\|preset>` | | use a seed colour |
| `theme design next` | `super+alt+t` | next decoration style |
| `theme design <name>` | | `material`, `glass`, `flat`, `neon`, `minimal` |
| `maximize` | `super+m` | fill the usable area (bars stay visible), again to restore; the title bar button does the same |
| `pin` | `super+o` | float the window and keep it on every workspace (Hyprland `pin`, COSMIC sticky) |
| `mark <name>` / `focus-mark <name>` / `unmark [name]` | | name a window and jump back to it from anywhere (sway/i3 marks) |
| `workspace next\|prev` | `super+ctrl+wheel_down` / `super+ctrl+wheel_up` | wheel chords: `wheel_up`, `wheel_down`, `wheel_left`, `wheel_right` with any modifiers |
| `notify <title> [\| description]` | | show a notification card, e.g. `veyronctl notify "Backup done \| 3 files"` |

More behaviour from other compositors, all off by default:

```toml
[behavior]
focus_follows_mouse = true   # focus the window under the pointer
cursor_hide_after = 5        # hide an idle pointer after 5 seconds
remove_empty_workspaces = false  # on by default: empty workspaces at the end
                             # of the list (cells you walked through) go away

[theme]
dim_inactive = 0.25          # darken unfocused windows (Hyprland dim_inactive)

[hot_corners]                # GNOME-style corners, any action
top_left = "focus-cycle next"
bottom_right = "spawn foot"
```

The configuration can be split into several files. Paths are relative to the
including file (`~/` is your home); included files are read first and the
including file wins, while `[[rules]]` from every file are kept:

```
# ~/.config/veyron/veyron.toml
include = ["keys.toml", "rules.toml"]
include_optional = ["local.toml"]   # skipped when the file does not exist
```

### Layouts

Every workspace has its own layout. Set the default with `[layout] mode`, pin
one per workspace with `[[workspaces]] layout`, switch a workspace from a rule
with `layout = "..."`, or at runtime with `layout <name>` (alias
`set-layout <name>`) and `layout next` (alias `next-layout`, `super+shift+l`).

| Layout | Inspired by | Does |
|---|---|---|
| `scroll` | niri | endless strip of columns; the default |
| `master-stack` | dwm, Hyprland | master on the left (`master_ratio`), stack on the right |
| `dwindle` | Hyprland | recursive spiral splits |
| `grid` | dwm gaplessgrid | near-square grid; the last row is stretched to fill the width |
| `center-tile` | mango, dwm centeredmaster | master centred at `master_ratio`, stack alternating right/left; a lone window is centred |
| `deck` | dwm deck | master plus one visible stack window (the focused or last focused one) |
| `monocle` | dwm, mango | the focused window fills the area; the others are hidden |
| `floating` | COSMIC | nothing is tiled; windows keep their place and move/resize freely |
| `auto` | | `master-stack` for up to three windows, `dwindle` from four |

In `monocle` and `deck`, `focus left/right` cycles through every window
(wrapping around) and `focus-cycle` reaches the hidden ones too.

Switching a workspace to `floating` leaves each window where the tiling put it;
new windows open centred, or where their application was last placed when
`remember_geometry` is on. Switching back to a tiling layout tiles the same
windows again. `toggle-floating` on a floating workspace moves the window to
the floating layer, so it stays floating after the workspace tiles again.
Fullscreen works the same in every layout.

`center_focused_column` controls how `scroll` follows the focus, like niri:
`never` scrolls as little as needed, `always` keeps the focused column centred,
and `on-overflow` centres it only when it does not fit on screen next to the
previously focused column.

```toml
[layout]
mode = "center-tile"
master_ratio = 0.5
center_focused_column = "on-overflow"

[[workspaces]]
name = "float"
layout = "floating"

[[rules]]
app_id = "gimp"
layout = "floating"
```

### Designs

Window decorations are drawn on the GPU by two small GLSL ES 1.00 shaders:
one clips client content to rounded corners, the other paints the rounded
border ring and a soft drop shadow from a signed distance field. Colours always
come from the Material palette.

| Design | Corners | Border | Shadow | Notes |
|---|---|---|---|---|
| `material` | 12 px | 2 px `primary` | soft, offset down | Material 3 elevation |
| `glass` | 16 px | 1 px | wide, light | unfocused windows dimmed to 88% |
| `flat` | square | 1 px | none | cheapest; no shaders at all |
| `neon` | 8 px | 3 px | glow in the border colour | focused window glows |
| `minimal` | 6 px | none | faint | |

Switching a design at runtime drops the per-field overrides so the style shows
as designed. If the GPU driver rejects the shaders, Veyron logs a warning and
falls back to square solid borders.

Floating windows can also be dragged with `super` + left button; any window
is resized with `super` + right button (or `super` + `shift` + left button).
Keys are
matched by their unshifted symbol, so `super+shift+1` means the `1` key on any
layout.

### Theme without shell scripts

`[theme]` generates a Material You scheme from one seed colour with the same
Material Color Utilities algorithm Android and Caelestia-style shells use. The
compositor colours window borders with it (`primary` focused, `outline_variant`
unfocused) and, in a real session, writes it to `~/.local/state/veyron/theme/`
whenever it changes, at startup, on `reload` and on every `theme` action:

| File | For |
|---|---|
| `colors.css` | GTK named colours (`@define-color primary #…;`): waybar, swaync, GTK apps |
| `waybar.css` | a complete Material 3 waybar style using those colours |
| `colors.scss` | Sass variables (`$primary: #…;`) for eww widgets |
| `colors.json` | every role for scripts and other tools |
| `kitty.conf` | kitty's window colours (`include` it); the 16 terminal colours stay yours |
| `fuzzel.ini` | fuzzel's colours (`include=` it at the top of `fuzzel.ini`) |

For waybar, point `style.css` at the generated file and enable
`"reload_style_on_change": true` so bars recolour live:

```css
@import url("file:///home/YOU/.local/state/veyron/theme/waybar.css");
```

`veyronctl theme [--json]` prints the active scheme. Only files whose contents
changed are rewritten, atomically, so file watchers do not reload needlessly.

### Rices

A rice is a whole look in one go: colours, window style, shell, wallpaper
(picture, video or animated) and desktop widgets. Six come built in, each
with its own animated wallpaper:

| Rice | Look |
|---|---|
| `veyron-noir` | the sphere over a purple aurora, a big clock |
| `glass-dia` | the glass shell in daylight, calendar and weather |
| `fluent-noite` | the Fluent taskbar at night, waves, system monitor |
| `neon` | magenta glow on black, an analog clock |
| `gruvbox` | warm yellow on brown, square corners, a note |
| `rose-pine` | soft glass in iris and rose, the music widget |

```sh
veyronctl rice list              # * marks the one in use
veyronctl rice apply neon        # or: rice next, rice random
veyronctl rice undo              # the look from before; again to redo
veyronctl rice save "Minha praia"
veyronctl rice export minha-praia ~/Desktop   # minha-praia.tar.gz
veyronctl rice import ~/Downloads/noite.tar.gz
```

The settings app shows them on the Themes page as cards with their
wallpaper, next to the colour presets, with *Undo the last rice*. `rice
next`, `rice random` and `rice undo` are actions too, for key bindings.

Applying a rice only touches the look: `[appearance]`, `[theme]`,
`[motion]`, `[osd]`, `[shell]`, `[menu]`, `[wallpaper]`, `[desktop]` and
`layout.gap`. Key bindings, rules, input, startup commands, workspaces, the
dock's apps and the wallpaper folders stay yours, and so do the comments in
the file (but for those inside `[wallpaper]` and `[desktop]`, which a rice
replaces whole). The configuration from before is kept in
`~/.local/state/veyron/rices/undo.toml`.

Your own rices live in `~/.local/share/veyron/rices/<name>/`: a
`rice.toml` and its files. `rice save` writes one from the current look and
copies the wallpaper picture or video into the folder; `preview.png` there
becomes its card in the settings app. A `rice.toml` holds a `[rice]` table
and the sections it sets, as in `veyron.toml`; paths are relative to the
folder:

```text
[rice]
name = "Noite"
description = "Purple aurora and a big clock"
description_pt = "Aurora roxa e um relógio grande"

[theme]
seed = "#7c5cff"
mode = "dark"

[wallpaper]
image = "wallpaper.jpg"
```

A rice that would leave the configuration invalid is refused and nothing
is written. An imported archive must hold one folder with a `rice.toml`
and no links.

## Control protocol

`veyronctl` speaks a versioned, newline-delimited JSON protocol over a Unix
socket (`$XDG_RUNTIME_DIR/veyron.sock` by default, `--socket` or
`$VEYRON_SOCKET` to override):

```sh
veyronctl state --json
veyronctl focus left
veyronctl workspace 2
veyronctl workspace up
veyronctl move-workspace right
veyronctl output right
veyronctl move-output left
veyronctl workspace-output right
veyronctl resize width 32
veyronctl move-floating right 32
veyronctl layout master-stack
veyronctl layout monocle
veyronctl layout next
veyronctl overview --json
veyronctl profile coding
veyronctl scratchpad
veyronctl session save ~/.local/state/veyron/session.toml
veyronctl session restore ~/.local/state/veyron/session.toml
veyronctl launch firefox
veyronctl workspace special
veyronctl theme
veyronctl theme seed forest
veyronctl focus-cycle next
veyronctl move-to-workspace 3
veyronctl spawn "foot --class veyron"
veyronctl reload
veyronctl quit
```

Any other program can use the socket directly:

```json
{"request":"action","action":"focus left"}
{"response":"ok"}
```

Protocol version 3 includes the signed 2D workspace coordinate, the resolved
layout name, the effective gap and, per window, the announced app id, title,
rule opacity, geometry and state. `canvas <dx> <dy>` is an action like any
other, so it works as a keybinding and over IPC. Requests: `action`, `state`, `overview`,
`capture-session`, `restore-session`, `launch`, `reload`, `quit`, `ping`. Session TOML and all other messages
are capped at 64 KiB; the socket is
owner-only (`0600`), the server never deletes a non-socket file, and a crashed
compositor's stale socket is safely replaced.

## Repository layout

```
crates/veyron-core/   layout, tiling modes, motion, rules, workspaces, config,
                      actions (no Wayland)
crates/veyron-ipc/    control protocol, framing, client and server helpers
crates/veyron/        Smithay compositor binary + veyronctl
docs/ARCHITECTURE.md  architecture, invariants, current protocol boundaries
docs/decisions/       architecture decision records
```

## Design rules

1. Correctness and stability before features; a visual effect never risks the
   session.
2. The core is protocol-free and testable without a compositor.
3. No `unsafe` code (`#![forbid(unsafe_code)]` on every crate).
4. Configuration is validated before use; unknown keys are errors.
5. Every dependency must earn its place; the core needs only `serde` and `toml`.

## License

[MIT](LICENSE), Copyright (c) 2026 Pablo Arraes.
