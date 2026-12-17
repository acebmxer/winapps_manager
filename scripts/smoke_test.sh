#!/usr/bin/env bash
# Installs a built bundle in a clean distro container and checks the app starts.
#
#   scripts/smoke_test.sh <ubuntu|fedora|opensuse|arch> <bundle-dir>
#
# <bundle-dir> holds the release files (one .deb, .rpm and .AppImage). Ubuntu
# installs the .deb, Fedora and openSUSE the .rpm, Arch runs the AppImage.
# Each run: install with the distro's own package manager, check the program,
# desktop entry and icon are in place, then start the app as a normal user on
# a virtual X display and fail if it exits within LAUNCH_SECONDS.
# Uses podman, or docker when podman is not installed.
set -euo pipefail

usage() { echo "Usage: $0 <ubuntu|fedora|opensuse|arch> <bundle-dir>" >&2; exit 2; }
[[ $# -eq 2 ]] || usage
distro=$1
bundles=$(cd "$2" && pwd) || { echo "No such directory: $2" >&2; exit 2; }
launch_seconds=${LAUNCH_SECONDS:-15}
[[ "$launch_seconds" =~ ^[1-9][0-9]*$ ]] || { echo "LAUNCH_SECONDS must be a whole number of seconds" >&2; exit 2; }

engine=$(command -v podman || command -v docker || true)
[[ -n "$engine" ]] || { echo "Needs podman or docker" >&2; exit 2; }

find_one() {
    # shellcheck disable=SC2206 # $1 is a glob pattern
    local found=("$bundles"/$1)
    [[ ${#found[@]} -eq 1 && -f "${found[0]}" ]] \
        || { echo "Expected exactly one $1 in $bundles" >&2; exit 1; }
    basename "${found[0]}"
}

case "$distro" in
    ubuntu)
        image=docker.io/library/ubuntu:24.04
        pkg=$(find_one '*.deb')
        install="export DEBIAN_FRONTEND=noninteractive; apt-get update -qq \
            && apt-get install -y -qq \"/b/$pkg\" xvfb >/dev/null"
        ;;
    fedora)
        image=registry.fedoraproject.org/fedora:latest
        pkg=$(find_one '*.rpm')
        install="dnf install -y -q \"/b/$pkg\" xorg-x11-server-Xvfb"
        ;;
    opensuse)
        image=registry.opensuse.org/opensuse/tumbleweed:latest
        pkg=$(find_one '*.rpm')
        install="zypper --non-interactive --quiet install --allow-unsigned-rpm \
            \"/b/$pkg\" xorg-x11-server-Xvfb shadow findutils"
        ;;
    arch)
        image=docker.io/library/archlinux:latest
        pkg=$(find_one '*.AppImage')
        install="pacman -Syu --noconfirm --needed -q xorg-server-xvfb gtk3 mesa >/dev/null"
        ;;
    *) usage ;;
esac

# Runs inside the container as root. $1 = package file name, $2 = launch seconds.
read -r -d '' check <<'EOF' || true
set -euo pipefail
pkg=$1 launch_seconds=$2

if [[ "$pkg" == *.AppImage ]]; then
    install -m 0755 "/b/$pkg" /opt/app.AppImage
    app=/opt/app.AppImage
    # No FUSE in a container; the AppImage runtime unpacks itself instead.
    export APPIMAGE_EXTRACT_AND_RUN=1
    root=$(cd /tmp && /opt/app.AppImage --appimage-extract >/dev/null && echo /tmp/squashfs-root)
    bin="$root/usr/bin/winapps-manager"
    desktop=$(ls "$root"/*.desktop)
    icon="$root/usr/share/icons/hicolor/128x128/apps/winapps-manager.png"
else
    app=winapps-manager
    bin=/usr/bin/winapps-manager
    desktop="/usr/share/applications/WinApps-Manager.desktop"
    icon=/usr/share/icons/hicolor/128x128/apps/winapps-manager.png
fi

[[ -x "$bin" ]] || { echo "FAIL: $bin missing"; exit 1; }
grep -qx 'Exec=winapps-manager' "$desktop" || { echo "FAIL: bad Exec line in $desktop"; exit 1; }
grep -qx 'Icon=winapps-manager' "$desktop" || { echo "FAIL: bad Icon line in $desktop"; exit 1; }
[[ -s "$icon" ]] || { echo "FAIL: icon $icon missing"; exit 1; }
guest=$(find "${root:-/usr}" -name guest-service.exe 2>/dev/null | head -1)
[[ -n "$guest" && -s "$guest" ]] || { echo "FAIL: guest-service.exe (the program for inside Windows) is not in the package"; exit 1; }
echo "ok: program, desktop entry $(basename "$desktop"), icon and guest service in place"

id tester >/dev/null 2>&1 || useradd -m tester
Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
sleep 2
log=/tmp/app.log
su tester -c "cd ~ && DISPLAY=:99 APPIMAGE_EXTRACT_AND_RUN=1 $app" >"$log" 2>&1 &
pid=$!
for _ in $(seq "$launch_seconds"); do
    if ! kill -0 "$pid" 2>/dev/null; then
        wait "$pid" && rc=0 || rc=$?
        echo "FAIL: app exited after start (status $rc). Output:"
        cat "$log"
        exit 1
    fi
    sleep 1
done
echo "ok: app still running after ${launch_seconds}s"
[[ -s "$log" ]] && { echo "--- app output ---"; cat "$log"; }
exit 0
EOF

echo "== $distro: $pkg on $image"
"$engine" run --rm --security-opt label=disable \
    -v "$bundles":/b:ro \
    -e SMOKE_CHECK="$check" \
    "$image" bash -c "$install && bash -c \"\$SMOKE_CHECK\" check \"$pkg\" $launch_seconds" \
    </dev/null 2>&1 | sed 's/^/  /'
