#!/usr/bin/env bash
# Builds the guest service (the small program that runs inside Windows) into
# guest-service/dist/guest-service.exe, where the app bundles it from.
#
#   scripts/build-guest.sh
#
# Uses Go when it is installed (1.23 or newer). Without it, builds in a Go
# container with podman or docker, so a Go install is not needed to build the app.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
src="$root/guest-service"
out="$src/dist"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/src-tauri/Cargo.toml" | head -1)
[[ -n "$version" ]] || { echo "Cannot read the version from src-tauri/Cargo.toml" >&2; exit 1; }
flags="-s -w -X main.version=$version"

mkdir -p "$out"

go_ok() {
    command -v go >/dev/null 2>&1 || return 1
    local have
    have=$(go env GOVERSION | sed -n 's/^go1\.\([0-9]*\).*/\1/p')
    [[ -n "$have" && "$have" -ge 23 ]]
}

if go_ok; then
    (cd "$src" && GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go build -trimpath -ldflags "$flags" -o dist/guest-service.exe .)
else
    engine=$(command -v podman || command -v docker || true)
    [[ -n "$engine" ]] || { echo "Needs Go 1.23 or newer, or podman or docker" >&2; exit 1; }
    "$engine" run --rm --security-opt label=disable \
        -v "$src":/src -w /src \
        -e GOOS=windows -e GOARCH=amd64 -e CGO_ENABLED=0 -e GOFLAGS=-buildvcs=false \
        docker.io/library/golang:1.23 \
        go build -trimpath -ldflags "$flags" -o dist/guest-service.exe .
fi

ls -l "$out/guest-service.exe"
