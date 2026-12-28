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

`tools/vm-test.sh` tests a release on a clean Debian 13 virtual machine (QEMU with KVM): it installs
Jantar the way the website says, logs in through SDDM, checks the session, locks the screen and unlocks it
with the password. `tools/vm-test.sh base` builds the machine once; then `tools/vm-test.sh test nightly`
before merging a release, `tools/vm-test.sh test stable` after it. Results in `target/vm-test/`.
`--arch` or `--fedora` as the first argument (`tools/vm-test.sh --fedora base`, then `--fedora test
nightly`) does the same on Arch Linux or the newest Fedora, with SELinux on.

## Releases

- **Stable:** a tag `vX.Y.Z` on `main`, equal to the version in `Cargo.toml`, builds the packages
  (`.github/workflows/release.yml`). The release notes come from the version's section in
  `site/changelog.html` (`tools/release-notes.py`), so write that section before tagging: without it the
  release is not published.
- **Nightly:** `nightly.yml` builds `dev` at 23:37 UTC when it has changed.
- `repo.yml` then publishes both channels to the signed apt and rpm repositories.
