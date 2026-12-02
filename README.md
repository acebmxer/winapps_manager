# WinApps-Manager

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Version](https://img.shields.io/github/v/tag/acebmxer/winapps_manager?label=version&sort=semver&color=brightgreen)](https://github.com/acebmxer/winapps_manager/tags)
[![Last commit](https://img.shields.io/github/last-commit/acebmxer/winapps_manager)](https://github.com/acebmxer/winapps_manager/commits)
[![Issues](https://img.shields.io/github/issues/acebmxer/winapps_manager)](https://github.com/acebmxer/winapps_manager/issues)
[![Stars](https://img.shields.io/github/stars/acebmxer/winapps_manager)](https://github.com/acebmxer/winapps_manager/stargazers)
[![Forks](https://img.shields.io/github/forks/acebmxer/winapps_manager)](https://github.com/acebmxer/winapps_manager/forks)
[![Tauri](https://img.shields.io/badge/tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app)
[![Rust](https://img.shields.io/badge/rust-2021-DEA584?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![TypeScript](https://img.shields.io/badge/typescript-5-3178C6?logo=typescript&logoColor=white)](https://www.typescriptlang.org)
[![Platform: Linux](https://img.shields.io/badge/platform-linux-333333?logo=linux&logoColor=white)](#requirements)

A desktop app for running Windows applications on Linux. It sets up a Windows
machine, finds the apps installed in it, and opens them in their own windows
next to your Linux apps, without a terminal. It works with
[WinApps](https://github.com/winapps-org/winapps) setups: it reads and writes
the same `~/.config/winapps/winapps.conf`.

> **Status: planning.** There is no code yet, only the repository set-up. The
> plan and the list of WinBoat features it has to match are kept outside the
> repo while they are being agreed. Nothing below is built until this note
> says so.

## What it will do

The goal is everything [WinBoat](https://github.com/TibixDev/winboat) can do,
with its own look:

- Install Windows (10 or 11, your own ISO, or a different language) in a
  Podman container, choosing the CPU cores, RAM, disk size and user name.
- Start, stop, restart, pause and reset the Windows machine, and start it
  with your computer.
- Show every Windows app (including Store apps), launch them as normal Linux
  windows, add your own, and sort, filter and search them.
- Show the machine's CPU, memory and disk use.
- Share a Linux folder with Windows, pass USB devices and smart cards through,
  scale the display, use several monitors, and add your own FreeRDP options.
- Keep `winapps.conf` in step so the command-line WinApps keeps working.

## Requirements

Linux with KVM enabled, Podman, and FreeRDP 3 with sound support. Tested
desktops: KDE Plasma on Fedora. Other distros and desktops (GNOME, XFCE and
the rest) are meant to work and are packaged as AppImage, `.deb` and `.rpm`.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Security problems are reported
privately; see [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE)
