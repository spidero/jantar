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

## Installing as a login session

Jantar runs on top of the [labwc](https://labwc.github.io/) compositor (`sudo apt install labwc`).

```
tools/install.sh              # builds, then asks for sudo to copy files to /usr/local
tools/install.sh --uninstall
```

Log out and choose **Jantar** in the session menu of GDM, SDDM or another display manager. Until the Jantar
launcher exists, Super+Space opens a temporary application menu and Super+Return opens a terminal. The other
labwc keys stay the same (Alt+Tab, Alt+F4, Super+arrows). The shell log is in
`~/.local/state/jantar/jantar-shell.log`; after a crash the shell is restarted (up to 5 times in a row).

Per-user files, all optional:

| File | Purpose |
|---|---|
| `~/.config/jantar/session.env` | `KEY=VALUE` lines for the session, e.g. `XKB_DEFAULT_LAYOUT=pl` |
| `~/.config/jantar/autostart` | shell script run at login, e.g. `wlr-randr --output eDP-1 --scale 1.25` |
| `~/.config/jantar/labwc/` | your own labwc configuration (start from a copy of `/usr/local/share/jantar/labwc`) |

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
jantar-shell msg wallpaper-next  # slideshow: next image now (also wallpaper-prev)
```

The reply is `ok` or `error: ...`; the exit code is 0 only for `ok`.

## License

Jantar is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either version 3
of the License, or (at your option) any later version. See [LICENSE](LICENSE).
