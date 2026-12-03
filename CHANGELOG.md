# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Add new entries
under **[Unreleased]** as work lands; move them into a versioned section when a
release is cut.

## [Unreleased]

### Added

- Setup page: checks that this computer can run Windows (Podman, hardware
  virtualization, the network device, FreeRDP 3 with sound, memory, processor,
  and 32 GB of free disk space), and says what to do about each one that fails.
- Machine page and power button: the status shows whether the Windows machine
  is running, paused, stopped or stopped with an error, and you can start,
  stop, restart, pause and resume it. The machine is a rootless Podman
  container that listens on 127.0.0.1 only; the app never touches a container
  it did not create.
- Settings → WinApps: shows what `~/.config/winapps/winapps.conf` holds (never
  the password) and, once a machine exists, updates its user, address, port and
  back end after showing exactly which lines change. Everything else in the
  file, including your comments, stays as it is, and a copy of the original is
  kept next to it.
- The app window: a top bar with the Apps, Machine, Devices, Settings, Setup
  and Logs pages (empty for now) and a status that reads "Not set up". It
  follows the desktop's light or dark theme and its accent colour (KDE Plasma,
  GNOME 47 and later, and other desktops through the desktop portal), and
  remembers its size.
- Settings → Appearance: choose System, Light or Dark, with a search box over
  all settings.
- Packages for Debian and Ubuntu (`.deb`), Fedora and openSUSE (`.rpm`) and
  any distro (AppImage), each tested in a clean container of those distros.
