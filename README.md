# Jantar

Lightweight graphical shell for Wayland, written in Rust.

Planned components:

- **jantar-shell** – wallpaper, bottom panel and start menu (layer-shell client, running on labwc),
- **jantar-settings** – settings application (iced),
- **jantar-term** – terminal with tabs, transparency and a drop-down (quake) mode toggled with F12,
- **jantar-wm** – own compositor based on Smithay (later).

Goals: smooth and fast on low-end hardware, highly configurable through a single
`~/.config/jantar/jantar.toml` file, extensible with plugins.

Status: early development, workspace skeleton only.

## Building

Requires Rust (version pinned in `rust-toolchain.toml`) and `libwayland-dev`, `libxkbcommon-dev`, `pkg-config`.

```
cargo build --release
```

## Configuration and control

The shell reads `~/.config/jantar/jantar.toml` (see `crates/jantar-config/jantar.example.toml`) and applies
changes as soon as the file is saved. Check a file without starting the shell:

```
jantar-shell --check-config [PATH]
```

A running shell accepts commands on `$XDG_RUNTIME_DIR/jantar.$WAYLAND_DISPLAY.sock`:

```
jantar-shell msg reload      # re-read jantar.toml now
jantar-shell msg quit
jantar-shell msg version
jantar-shell msg edit-panel  # panel edit mode (not implemented yet)
```

The reply is `ok` or `error: ...`; the exit code is 0 only for `ok`.

## License

Jantar is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either version 3
of the License, or (at your option) any later version. See [LICENSE](LICENSE).
