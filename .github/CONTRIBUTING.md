# Contributing to Jantar

Thank you for helping. Bug reports, translations, documentation, Lua plugins and code are all welcome. By
taking part you agree to follow the [code of conduct](CODE_OF_CONDUCT.md).

Jantar aims at three things at once: **performance, usability and beauty**. A change should keep all
three; when they pull in different directions, say so in the issue or pull request.

## Reporting bugs and requesting features

Use the [issue forms](https://github.com/spidero/jantar/issues/new/choose). For a bug, include the Jantar
version (`jantar-shell --version`), how it is installed (apt/dnf package, nightly, `tools/install.sh`), the
distribution and labwc version, and the steps to reproduce. The shell log is in
`~/.local/state/jantar/jantar-shell.log`.

Questions ("how do I…") and early ideas go to [Discussions](https://github.com/spidero/jantar/discussions).

**Security issues must not be reported in public issues**: see the [security policy](SECURITY.md).

## Development setup

See [docs/development.md](../docs/development.md). In short:

```sh
sudo apt install labwc libwayland-dev libxkbcommon-dev libpam0g-dev pkg-config grim
git clone https://github.com/spidero/jantar.git
cd jantar
git switch dev
cargo build --release
tools/run-nested.sh --release        # labwc in a window with the shell inside
```

Work happens on the `dev` branch; `main` holds the releases.

## Before opening a pull request

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
tools/scenarios/<name>.sh            # the scenarios your change touches (headless labwc)
```

CI runs formatting, clippy, the tests, a release build and a license check (`cargo deny`).

## Code conventions

- Rust, edition and toolchain as in `rust-toolchain.toml`; comments in English.
- The shell draws itself (smithay-client-toolkit, tiny-skia, cosmic-text); the settings use iced. Keep new
  dependencies to a minimum and say why one is needed.
- Draw only when something changed; no polling. Measure memory and idle CPU for visible changes
  (`tools/run-nested.sh --measure`).
- Every setting lives in `~/.config/jantar/jantar.toml`, has a default and is validated in `jantar-config`;
  update `crates/jantar-config/jantar.example.toml` with it.
- No `unwrap()` on anything that comes from the compositor, files or other programs.
- Interface texts in Polish and English (the `tr.rs` tables).

## Commits and pull requests

- Pull requests go to `dev`; one topic per pull request, describe what and why.
- Commit messages in English, the first line saying what changed.
- New behavior needs a test or a scenario where it can be tested headless; visible changes a screenshot.

By contributing you agree that your contributions are licensed under the GPL-3.0-or-later license of the
project.
