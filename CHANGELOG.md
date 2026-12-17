# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Add new entries
under **[Unreleased]** as work lands; move them into a versioned section when a
release is cut.

## [Unreleased]

## [0.1.0] - 2026-12-16

**First stable release: set up a Windows machine, open its apps in their own
windows on Linux, and manage it from one app.**

Coming from a beta: no settings change. With "Include beta versions" on or off,
Settings → About → "Check for updates" offers this release, which counts as
newer than every beta of 0.1.0.

### Changed

- The list of setting groups and the search box on the Settings page stay in
  view while the settings scroll, so another group can be picked without
  scrolling back to the top. Fixes #16.
- The FreeRDP arguments (Settings → Remote Desktop) and Application scaling
  (Settings → Display) are now `RDP_FLAGS` and `RDP_SCALE` in `winapps.conf`:
  the app used its own copy before, so the command-line WinApps and this app
  could disagree. What an earlier version had saved is moved into the file the
  first time this version starts (an argument with a space in it cannot be
  written there and is listed in Logs). The arguments in the file now also
  reach the windows this app opens (for example `/microphone` and `+home-drive`
  when the file has them in `RDP_FLAGS`). An argument can no longer contain a
  space, because WinApps splits the setting at spaces. Fixes #10.

### Fixed

- Apps no longer open as nothing (no window, no error) when a new Windows
  machine uses a port an earlier one had. Remote Desktop kept the earlier
  machine's certificate, found a different one and waited for an answer that
  cannot be given from an app. The certificate saved for a machine's own
  address and port is now deleted when the machine is removed and when Windows
  is started from the app; opening an app never touches it. Fixes #19.
- Apps open again when `RDP_FLAGS` in `winapps.conf` has `+span` (the usual
  line for two screens). Remote Desktop refuses `+span` together with an app
  window ("RemoteApplicationMode and SpanMonitors are incompatible", exit status
  136), so it is now left out of app windows and kept for the whole Windows
  desktop. Fixes #18.
- Stopping Windows no longer shows "Stopped with an error" and "Windows stopped
  with code 143": that code is how Docker and Podman report a normal stop. The
  machine now shows "Stopped"; other exit codes (a crash, or a forced kill after
  the stop time ran out) still show the error. Fixes #14.
- "Recently used" and the Most used sort on the Apps page showed apps opened on
  machines that were deleted (or before the app was reinstalled): the open counts
  were kept for all machines in one file that nothing cleared. Each machine now
  keeps its own counts in its own folder, a new machine starts with none, and
  removing a machine removes its counts. The counts an earlier beta saved are not
  carried over. Fixes #13.
- The update button installed nothing when the new version was a newer beta of
  the same version (or its stable release): the packages carry the same package
  version, so the package manager answered "already installed" and the app
  reported success. The app now tells dnf, apt and zypper to reinstall the file
  in that case. Fixes #8.

- Apps opened as an empty window that could not be moved or closed (Command
  Prompt, Notepad, Microsoft Edge, Remote Desktop) on a computer with more than
  one screen, when the app was started from a screen other than the top-left
  one. The desktop opens a new window on the screen where the mouse is, and
  FreeRDP draws app windows only on screens that belong to the Windows desktop,
  so the app now gives Windows all screens (a `/monitors` line in Settings still
  wins). Command Prompt, PowerShell and WSL also open in the classic console
  window instead of Windows Terminal. Fixes #4.

### Added

- Setup → Windows offers Windows Server 2025, 2022 and 2019 next to Windows 10
  and 11. A machine made from one is named after it (for example "Windows Server
  2022") and installs like any other edition. Fixes #15.
- Settings → WinApps edits every setting of `winapps.conf` (domain, virtual
  machine name, desktop scaling, removable media folder, FreeRDP command, log,
  pausing when idle, the timeouts and high-definition app windows), creates the
  file when there is none, and shows what is in an existing one, so nobody has
  to open the file. An empty value takes the line out of the file, so WinApps
  uses its own default; the first change to an existing file still keeps a
  copy of the original as `winapps.conf.wam-backup`. Comments and lines the app
  does not know stay as they are. Fixes #10.
- Settings → Remote Desktop: FreeRDP arguments for the whole desktop only
  (`RDP_FLAGS_WINDOWS`) and for apps only (`RDP_FLAGS_NON_WINDOWS`).
- More than one Windows machine. The Setup page sets up another machine next
  to the ones that exist (another edition, language or ISO file), each with its
  own name, install folder, disk, ports, CPU cores, memory, container program
  and password. A picker in the top bar (shown from two machines on) chooses the
  machine the Machine, Apps, Devices, Settings and Logs pages work with, and the
  choice is remembered. Starting, stopping, changing and removing one leaves the
  others untouched. The first machine keeps its container name
  `winapps-manager`; the others are called `winapps-manager-<id>`. Each machine
  keeps its password in the desktop keyring under its own entry (a computer with
  no keyring keeps it in a private file of the machine in the app's folder). The
  list of apps and the open counts are per machine; favourites and custom apps
  are shared. `winapps.conf`, which the command-line WinApps reads for one machine,
  follows the first machine and is pointed at another one from Settings →
  WinApps. "Start with my session" starts the machine picked at the top. A
  machine made by an earlier beta is moved into its own folder the first time
  the app starts. Fixes #7.
- A machine that is installing is in the picker from the start, with its own
  install on the Machine page (progress, "Watch Windows in the browser",
  cancel). Several machines can install at the same time without touching each
  other or the machines that are ready. Fixes #12.
- Settings → Machine: choose Podman or Docker to run the Windows machine. The
  Setup page shows which program will be used and links to this setting instead
  of asking. Only the programs found on this computer are offered, and the
  choice is kept with the machine: creating, starting, stopping, pausing, removing, the logs, USB
  devices and deleting the Windows disk all go through that program, and
  `WAFLAVOR` in `winapps.conf` follows it (`podman` or `docker`). The check
  for Docker says when the service is not running or the user is not in the
  `docker` group. A machine made before this stays a Podman machine. Fixes #6 and #9.
- Settings → Maintenance: remove the Windows machine. The machine's
  name is typed to confirm, and the Windows disk is deleted too only when its
  box is ticked (it is kept otherwise). Favourites, custom apps, `winapps.conf`
  and the folder shared with Windows are never touched.
- Settings → About: the version, the licence, a link to the project page and
  the notice that this app is not affiliated with Microsoft. "Check for
  updates" (and a check when the app starts, which "Look for updates when the
  app starts" turns off) finds a newer release on GitHub; "Download and
  install" fetches the file for how this copy was installed, checks its
  signature and checksum, and then replaces the AppImage or installs the
  `.deb` or `.rpm` (the desktop asks for the password). Nothing is installed
  unless the signature and checksum match. "Include beta versions" (off by
  default) also offers the test builds published from the dev branch,
  such as `0.1.0-beta.2`; a beta shows its own number in the version line, and
  turning the switch off goes back to final releases only. Fixes #5.
- The WinApps service inside Windows is kept the same as the one this app
  carries. When the machine comes up with a different one, the app sends it
  the new program and waits up to 45 seconds for it to answer. A service from
  before this existed cannot take it; then a box shows the one step to do in
  Windows (the files are put in the shared folder for it), and the Machine
  page offers "Update…" again.
- Starting the app a second time brings the open window forward instead of
  opening another.
- Devices page: share a folder on this computer with Windows (it shows up
  there as `\\host.lan\Data`), turn smart card passthrough on, and, as an
  experimental feature, hand USB devices to Windows. A device given to
  Windows is remembered and goes back to it each time the machine starts and
  the device is plugged in, and it follows the device being unplugged and
  plugged back in. A device this computer does not yet allow opening says so,
  and shows the one command that fixes it. USB devices need
  "Experimental features" (Settings → Advanced) and make the machine again
  once, so Windows restarts.
- Settings → Machine: change the CPU cores and memory of the Windows machine
  (it is made again and restarts; Windows itself is kept), and start the
  machine at desktop sign-in (no window opens).
- Settings → Display: display scaling (100, 140 or 180%) and multiple
  monitors (one, several, or one window across all) for the whole Windows
  desktop.
- Settings → Remote Desktop (shown with "Show advanced settings"): custom
  FreeRDP arguments, one per line, added to the ones the app sends or
  replacing the one with the same name; and a switch for asking Windows
  whether a Remote Desktop session is connected.
- Settings → Appearance: "Disable animations".
- Custom apps: "Add an app" on the Apps page opens any program in Windows by
  its path, with optional arguments and an icon (a picture from this computer,
  or the program's own icon read from Windows). Right-click a custom app to
  edit or remove it, and any app to "Make a custom app from this", which is
  how a Start menu program gets other arguments. Custom apps are kept on this
  computer, sit in the same list and filters as the others, and can be
  starred and counted like them.
- Settings → Display → Application scaling: how large app windows are drawn,
  from 100% to 500%, for desktop programs and Store apps alike.
- Apps page: the programs in Windows' Start menu and the apps from the
  Microsoft Store (Calculator, Photos and the like), with their icons, each
  opening in its own window on the desktop. Search while typing (Enter opens
  the highlighted app, the arrow keys move between apps), favourites pinned with
  the star or the right-click menu, the apps opened last, and sorting by
  how often an app is opened or by name; the apps show as a grid or a
  list. The list is read from Windows when the machine first runs and with
  Refresh, and is kept, so it shows while Windows is off. Opening an app
  while Windows is not running says so and offers to start it.
- Windows is set up so apps can open: it no longer signs in by itself at its
  own screen. With that on, opening an app made Windows ask "Another user is
  signed in. Do you want to sign in anyway?", which nothing could answer, and
  the app never opened. The Machine page's browser view now shows the sign-in
  page (use the Windows password), and every app opens in the one Remote
  Desktop session they share. Opening a second app moves the first app's
  windows over to the new Remote Desktop window, so they flicker for a moment.
- Machine page: while Windows runs it shows which Windows it is, whether the
  WinApps service in it answers, whether someone is signed in over Remote
  Desktop, and the processor, memory and disk use now and as charts for the
  last ten minutes, with a list of what happened (started, paused, service
  answered, session connected). The top bar shows the processor and memory
  use too. Two buttons open the whole Windows desktop in a Remote Desktop
  window and the machine's screen in the browser.
- The Windows clock is set to this computer's time after a paused
  machine is resumed and when the computer wakes from sleep, so Windows no longer keeps
  the old time.
- Logs page: this app's own log and the Windows machine's container log, each
  with Refresh and Copy.
- Setup wizard: Check this computer, Where to install, Windows (Windows 11 or
  10 in Pro, Enterprise or LTSC, 38 languages, or a custom ISO file), Account,
  Resources (cores, memory, disk), Folder sharing, and Install, with a summary
  of the machine beside every step. The install shows each step and what
  Windows prints, can be left and come back to, and can be cancelled. The
  chosen ISO file is used for the install only and removed from the
  container afterwards.
- On Btrfs (the Fedora default) the Windows disk folder is set to copy-on-write
  free, which the Windows image asks for, so Windows setup does not stall on
  it.
- A small service inside Windows tells the app how the machine is doing. It
  answers only requests that carry a secret chosen at install, and it is
  what the install waits for before calling Windows ready. Windows is also set
  up so apps can open in their own windows.
- The Windows password is kept in the desktop's keyring (KWallet, GNOME
  Keyring) when `secret-tool` is installed, and `winapps.conf` then gets a
  command that fetches it, so no password sits in a file. Without a keyring the
  password goes in `winapps.conf` (readable by the current user only), and the Setup page
  says so.
- Setup page: checks that this computer can run Windows (Podman or Docker, hardware
  virtualization, the network device, FreeRDP 3 with sound, memory, processor,
  and 32 GB of free disk space), and says what to do about each one that fails
  (with the install command for Fedora, Debian/Ubuntu, Arch and openSUSE).
- Machine page and power button: the status shows whether the Windows machine
  is running, paused, stopped or stopped with an error, and it can be started,
  stopped, restarted, paused and resumed. The machine is a container (Podman,
  rootless, or Docker) that listens on 127.0.0.1 only; the app never touches a container
  it did not create.
- Settings → WinApps: shows what `~/.config/winapps/winapps.conf` holds (never
  the password) and, once a machine exists, updates its user, address, port and
  back end after showing exactly which lines change. Everything else in the
  file, including its comments, stays as it is, and a copy of the original is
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
