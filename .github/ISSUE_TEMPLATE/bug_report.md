---
name: Bug report
about: Something in the app does not work as expected
title: '[Bug] '
labels: bug
assignees: ''
---

## What happened

<!-- A clear description of what went wrong. -->

## What you expected

## Steps to reproduce

1. Open WinApps-Manager
2. Go to / click `...`
3. See error

## Output

<!-- The app's log: open Logs in the app, pick the entry and click Copy, then
     paste it here. Remove anything sensitive (passwords, your user name,
     home folder paths). -->

```
(paste output here)
```

## Environment

| Field | Value |
|-------|-------|
| WinApps-Manager version | <!-- shown on the About page, e.g. "0.1.0" --> |
| Installed from | <!-- .deb, .rpm, AppImage, or a source checkout --> |
| Distro & version | <!-- e.g. Fedora 45, Ubuntu 24.04, Arch 2026-10 --> |
| Desktop | <!-- e.g. KDE Plasma 6, GNOME 49 --> |
| Session | <!-- Wayland or X11 --> |
| Podman or Docker version | <!-- `podman --version` or `docker --version`, whichever runs Windows --> |
| FreeRDP version | <!-- `xfreerdp --version` --> |
| Windows version in the machine | <!-- e.g. Windows 11 Pro, or "not installed yet" --> |
| Part of the app | <!-- e.g. Setup, Apps, Machine, USB devices, Settings, Logs --> |

## Does the same happen outside the app?

<!-- If you can, start the same app by hand with FreeRDP, or start the
     container with `podman` or `docker`. Did it work there? This tells us
     whether the problem is in the app or in Podman / Docker / FreeRDP /
     Windows. -->

- [ ] Same problem without the app
- [ ] Works without the app, fails only in the app
- [ ] Not tried

## Additional context

<!-- Screenshots or anything else that might help. -->
