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

<p align="center">
  <a href="docs/screenshots/ui-sample-apps-dark.png"><img src="docs/screenshots/ui-sample-apps-dark.png" alt="Apps page, dark theme" width="900"></a>
</p>

<table>
  <tr>
    <td width="33%"><a href="docs/screenshots/ui-sample-apps-light.png"><img src="docs/screenshots/ui-sample-apps-light.png" alt="Apps, light theme"></a></td>
    <td width="33%"><a href="docs/screenshots/ui-sample-machine-dark.png"><img src="docs/screenshots/ui-sample-machine-dark.png" alt="Machine, dark theme"></a></td>
    <td width="33%"><a href="docs/screenshots/ui-sample-machine-light.png"><img src="docs/screenshots/ui-sample-machine-light.png" alt="Machine, light theme"></a></td>
  </tr>
  <tr>
    <td width="33%"><a href="docs/screenshots/ui-sample-devices-dark.png"><img src="docs/screenshots/ui-sample-devices-dark.png" alt="Devices, dark theme"></a></td>
    <td width="33%"><a href="docs/screenshots/ui-sample-devices-light.png"><img src="docs/screenshots/ui-sample-devices-light.png" alt="Devices, light theme"></a></td>
    <td width="33%"><a href="docs/screenshots/ui-sample-settings-dark.png"><img src="docs/screenshots/ui-sample-settings-dark.png" alt="Settings, dark theme"></a></td>
  </tr>
  <tr>
    <td width="33%"><a href="docs/screenshots/ui-sample-settings-light.png"><img src="docs/screenshots/ui-sample-settings-light.png" alt="Settings, light theme"></a></td>
    <td width="33%"><a href="docs/screenshots/ui-sample-setup-dark.png"><img src="docs/screenshots/ui-sample-setup-dark.png" alt="Setup, dark theme"></a></td>
    <td width="33%"><a href="docs/screenshots/ui-sample-setup-light.png"><img src="docs/screenshots/ui-sample-setup-light.png" alt="Setup, light theme"></a></td>
  </tr>
</table>

*The UI sample the app was built to match. Click a picture to see it full
size.*

> **Status: early development, no release yet.** The app window opens with
> its pages (Apps, Machine, Devices, Settings, Setup, Logs) and follows your
> desktop's light or dark theme and accent colour. The Setup page checks your
> computer and walks you through installing Windows in a Podman or Docker
> container, and can set up more than one machine (a picker at the top
> chooses the one the pages work with);
> the Machine page starts, stops and pauses it, shows how it is doing and
> opens its desktop; Logs shows what happened; Devices shares a folder, passes
> smart cards through and (as an experimental feature) hands USB devices to
> Windows; Settings changes the CPU and memory, starts the machine when you
> sign in, sets display scaling, monitors and your own FreeRDP options, and
> shows and edits your `winapps.conf` (creating it when there is none); Apps lists the programs in Windows' Start menu and its
> Store apps, lets you add your own, and opens each in its own window (Settings
> sets how large those windows are); Settings also removes the machine,
> shows the version and looks for a newer one. The small program inside
> Windows is updated by the app. The packages for other distros are not
> tested yet. The install steps were
> proven with a real Windows 11 download in a test container; the wizard in
> the running app has not been tried yet.

## What it will do

The goal is everything [WinBoat](https://github.com/TibixDev/winboat) can do,
with its own look:

- Install Windows (10, 11 or Server 2019, 2022 or 2025, your own ISO, or a different language) in a
  Podman or Docker container (you pick which in Settings, before Windows is set up), choosing
  the CPU cores, RAM, disk size and user name.
- Keep more than one Windows machine side by side (another edition, another
  ISO), each with its own disk, resources and password, and pick which one the
  pages work with.
- Start, stop, restart, pause and remove a Windows machine, and start it
  with your computer.
- Show every Windows app (including Store apps), launch them as normal Linux
  windows, add your own, and sort, filter and search them.
- Show the machine's CPU, memory and disk use.
- Share a Linux folder with Windows, pass USB devices and smart cards through,
  scale the display, use several monitors, and add your own FreeRDP options.
- Keep `winapps.conf` in step so the command-line WinApps keeps working (it
  reads one machine, so Settings points it at the machine you pick). Every
  setting of that file can be changed in Settings, the file is created when
  there is none, and the app follows what the file says (the FreeRDP
  arguments and the app scaling are the same settings for both).
- Look for a newer version of itself on GitHub and install it (the files are
  checked against the release's signature first), and keep the small program
  inside Windows up to date.

## Requirements

Linux with KVM enabled, Podman or Docker, and FreeRDP 3 with sound support. To keep the
Windows password in your desktop's keyring (KWallet or GNOME Keyring) instead
of in files that only you can read (`winapps.conf`, and a file of this app),
install `secret-tool` (Fedora: `libsecret`;
Debian/Ubuntu: `libsecret-tools`). Used
day to day on KDE Plasma on Fedora. The packages install and start on Ubuntu
24.04, Fedora, openSUSE Tumbleweed and Arch (tested in containers, without a
real desktop); other desktops (GNOME, XFCE and the rest) are meant to work.

| Distro | Podman | Docker | FreeRDP 3 | Keyring tool |
|---|---|---|---|---|
| Fedora | `podman` | `moby-engine` | `freerdp` | `libsecret` |
| Debian / Ubuntu 24.04 and newer | `podman` | `docker.io` | `freerdp3-x11` | `libsecret-tools` |
| Arch | `podman` | `docker` | `freerdp` | `libsecret` |
| openSUSE | `podman` | `docker` | `freerdp` | `secret-tool` |

Only one of Podman and Docker is needed. The Setup page offers the ones it
finds and the choice is kept with the machine. Podman runs as your own user.
Docker needs its service running (`sudo systemctl enable --now docker`) and
your user in the `docker` group (`sudo usermod -aG docker $USER`, then log out
and back in).

Ubuntu 22.04 has no FreeRDP 3 package; use the Flatpak `com.freerdp.FreeRDP`.

## Tech

[Tauri](https://tauri.app): a native app window that draws a TypeScript/HTML/CSS
interface with the system's built-in web renderer (WebKitGTK on Linux). It is
not a browser tab and runs no local web server. A small Rust shell does the
work on your computer.

## Development

Needs Node.js 22+, npm, Rust (cargo) and Tauri's system libraries. The small
program that runs inside Windows (`guest-service/`, written in Go) is built
by `npm run build:guest` and bundled into the app: it needs Go 1.23+, or
Podman or Docker (the script then builds it in a Go container).

| Distro | Install |
|---|---|
| Fedora | `sudo dnf install rust cargo webkit2gtk4.1-devel gtk3-devel libsoup3-devel librsvg2-devel openssl-devel gcc pkgconf-pkg-config` |
| Debian / Ubuntu | `sudo apt install curl libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev libssl-dev build-essential pkg-config` |
| Arch | `sudo pacman -S rust webkit2gtk-4.1 gtk3 libsoup3 librsvg openssl base-devel` |
| openSUSE | `sudo zypper install rust cargo webkitgtk3-devel gtk3-devel libsoup-devel librsvg-devel libopenssl-devel gcc pkgconf-pkg-config` |

On Debian/Ubuntu, install Rust with [rustup](https://rustup.rs) and Node.js
22 from [nodejs.org](https://nodejs.org) instead of apt; the packaged versions
are often too old. Building the packages (`npx tauri build`) also needs
`file`.

Then:

```
npm install
npm run tauri dev
```

`npm test` runs the window's tests (Vitest, in a simulated page).

The app icons in `src-tauri/icons/` are made from `icon.svg` there with
`rsvg-convert` (Fedora: `librsvg2-tools`, Debian/Ubuntu: `librsvg2-bin`):

```
cd src-tauri/icons
for n in 32 128; do rsvg-convert -w $n -h $n icon.svg -o ${n}x${n}.png; done
rsvg-convert -w 512 -h 512 icon.svg -o icon.png
```

## Packaging

Each release has three files, plus `SHA256SUMS` and its minisign signature
`SHA256SUMS.minisig`:

| File | For |
|---|---|
| `winapps-manager_<version>_amd64.deb` | Debian, Ubuntu and derivatives |
| `winapps-manager-<version>-1.x86_64.rpm` | Fedora, openSUSE |
| `winapps-manager_<version>_amd64.AppImage` | Any distro, including Arch |

To check a download, put it next to `SHA256SUMS`, `SHA256SUMS.minisig` and
this repo's [`src-tauri/minisign.pub`](src-tauri/minisign.pub), then:

```
minisign -Vm SHA256SUMS -p minisign.pub
sha256sum -c --ignore-missing SHA256SUMS
```

The `.deb` and `.rpm` pull in WebKitGTK and GTK through the package manager.
The AppImage carries WebKitGTK itself but, like any AppImage, uses the
desktop's own GTK, fonts and graphics libraries. There is no Flatpak: its
sandbox would block Podman, Docker, KVM and USB devices.

When the version in `src-tauri/tauri.conf.json` changes on `main`, the Release
workflow builds all three on Ubuntu 22.04, tests each in clean Ubuntu,
Fedora, openSUSE and Arch containers, and attaches them to a **draft** GitHub
release for that version. Publishing the draft creates the tag, so the files
are already there. Running the workflow by hand on `dev` (Actions → Release →
Run workflow) publishes a **beta** pre-release at once, tagged
`v<version>-beta.<n>`, counting up from 1 for each version, its notes listing
what `CHANGELOG.md` has under `[Unreleased]`. Betas are never "latest"; the
app offers them only when Settings → About → **Include beta versions** is on. Version
`0.0.0`, used until the first release, is never released.

To build and smoke-test locally (needs podman or docker for the tests):

```
npx tauri build
scripts/smoke_test.sh ubuntu src-tauri/target/release/bundle/deb
scripts/smoke_test.sh fedora src-tauri/target/release/bundle/rpm
scripts/smoke_test.sh opensuse src-tauri/target/release/bundle/rpm
scripts/smoke_test.sh arch src-tauri/target/release/bundle/appimage
```

The smoke test installs the `.deb` or `.rpm` with the distro's own package
manager (on Arch it unpacks the AppImage), checks the program, desktop entry
and icon are in place, then starts the app as a normal user on a virtual
display and fails if it exits.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Security problems are reported
privately; see [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE)
