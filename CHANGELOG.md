# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Add new entries
under **[Unreleased]** as work lands; move them into a versioned section when a
release is cut.

## [Unreleased]

### Added

- The app window: a top bar with the Apps, Machine, Devices, Settings, Setup
  and Logs pages (empty for now) and a status that reads "Not set up". It
  follows the desktop's light or dark theme and its accent colour (KDE Plasma,
  GNOME 47 and later, and other desktops through the desktop portal), and
  remembers its size.
- Settings → Appearance: choose System, Light or Dark, with a search box over
  all settings.
- Packages for Debian and Ubuntu (`.deb`), Fedora and openSUSE (`.rpm`) and
  any distro (AppImage), each tested in a clean container of those distros.
