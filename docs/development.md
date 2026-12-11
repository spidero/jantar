# Development

## Building

Requires Rust (version pinned in `rust-toolchain.toml`) and `libwayland-dev`, `libxkbcommon-dev`,
`libpam0g-dev`, `pkg-config`.

```
cargo build --release
```

## Installing from source

Needs labwc installed.

```
tools/install.sh              # builds, then asks for sudo to copy files to /usr/local
tools/install.sh --uninstall
tools/package.sh              # or build .deb and .rpm (needs dpkg-deb and rpmbuild) into target/packages
```

A copy in `/usr/local` is started instead of the packaged one: run `tools/install.sh --uninstall` before
installing the packages.

## Testing

`tools/run-nested.sh` starts labwc in a window (or headless) with the shell inside it. The scenarios in
`tools/scenarios/` drive it with a virtual pointer and keyboard (`jantar-testinput`) and write PASS / FAIL
lines and screenshots to `target/run-nested/`.

## Releases

- **Stable:** a tag `vX.Y.Z` on `main`, equal to the version in `Cargo.toml`, builds the packages
  (`.github/workflows/release.yml`).
- **Nightly:** `nightly.yml` builds `dev` at 23:37 UTC when it has changed.
- `repo.yml` then publishes both channels to the signed apt and rpm repositories.
