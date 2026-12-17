# Contributing to WinApps-Manager

Thank you for taking the time to contribute!

## Issues

Use the issue templates: **Bug report** or **Feature request**. Security
problems go through the Security tab instead; see [SECURITY.md](SECURITY.md).

## Development setup

The app is a Tauri 2 window (Rust) with a TypeScript interface. The README's
[Development](README.md#development) section lists what to install. Then:

```
npm install
npm run tauri dev
```

## Before opening a pull request

The same checks CI runs:

```
(cd guest-service && test -z "$(gofmt -l .)" && go vet ./... && GOOS=windows go vet ./... && go test ./...)
npm run build:guest
npm run build
npm test
shellcheck scripts/*.sh
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked
```

CI also builds the AppImage, `.deb` and `.rpm` on every push and installs
each in clean Ubuntu, Fedora, openSUSE and Arch containers
(`scripts/smoke_test.sh <distro> <folder with the packages>`), and runs
GitHub's CodeQL code scan. Both run in CI; you do not need to run them.

Every user-facing change gets an entry in `CHANGELOG.md` under
`## [Unreleased]` (`### Added` / `### Changed` / `### Fixed`, newest first).
CI, templates and other repo plumbing get none.

## Commit messages

[Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`,
`docs:`, `test:`, `refactor:`, `chore:`.

## Submitting a pull request

All work lands on the `dev` branch first. `main` only receives release pull
requests from `dev`, which the maintainer opens, so please never target `main`.

1. Fork the repository and create a branch from `dev`.
2. Make your changes and run the checks above.
3. Open a pull request against `dev` (choose `dev` as the base branch on
   GitHub), filling in the PR template. A pull request opened against `main`
   will be retargeted to `dev` before it is merged.

For larger changes it is worth opening an issue first to discuss the approach.
