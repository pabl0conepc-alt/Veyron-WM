# Nonix

A performance-first, Arch-based Linux distribution powered by Rust.

## What is Nonix?

Nonix is a rolling-release Linux distribution built on [Artix Linux](https://artixlinux.org/) with **dinit** as init system and the **linux-zen** kernel. It ships the **Veryon Desktop Environment**, a Wayland-only compositor and desktop shell written entirely in Rust using [Smithay](https://smithay.github.io/).

Designed for gamers and ricers who want maximum performance with deep customization.

## Features

- **Veryon DE** — Rust-native scrollable tiling Wayland compositor with infinite desktops
- **dinit init** — fast, dependency-based init system (no systemd)
- **linux-zen kernel** — optimized for desktop and gaming workloads
- **Zero bloat** — clean install, you choose every package
- **Gaming-ready** — driver manager, GameMode, MangoHud pre-configurable
- **Snapshot backups** — btrfs snapshots or rsync-based, with auto rotation
- **Everything Rust** — compositor, DE tools, installer, package manager TUI, driver manager

## Components

| Component | Description |
|---|---|
| `veryon` | Wayland compositor (Smithay-based) |
| `veryon-core` | Window management core (layout, focus, workspaces) |
| `veryon-ipc` | IPC protocol (Unix socket, JSON) |
| `veryon-settings` | Settings editor GUI |
| `veryon-greeter` | Login screen (greetd) |
| `veryon-network` | Wi-Fi and Bluetooth manager |
| `veryon-polkit` | Polkit authentication agent |
| `nonix-store` | Package manager TUI (pacman + AUR) |
| `nonix-welcome` | First-boot welcome and setup wizard |
| `nonix-backup` | Snapshot manager (btrfs/rsync) |
| `nonix-drivers` | Hardware driver manager (GPU, Wi-Fi, Bluetooth) |
| `nonixinstall` | System installer (guided + manual) |

## Installation

Download the latest ISO from [Releases](https://github.com/pabl0conepc-alt/Nonix/releases).

Boot from USB. The installer (`nonixinstall`) starts automatically and offers:
- **Guided mode** — step-by-step with software selection
- **Manual mode** — drops to a shell for advanced users

## Building from source

```bash
# Clone
git clone https://github.com/pabl0conepc-alt/Nonix.git
cd Nonix

# Build all components
cargo build --release

# Build only the compositor
cargo build --release -p veryon
```

## Tech Stack

- **Base:** Artix Linux (Arch-based, no systemd)
- **Init:** dinit
- **Kernel:** linux-zen
- **Display protocol:** Wayland only
- **Display manager:** greetd + tuigreet
- **Shell:** zsh with autosuggestions + syntax highlighting
- **Language:** Rust (compositor, DE, all tools)

## License

[GPL-3.0-or-later](LICENSE)
