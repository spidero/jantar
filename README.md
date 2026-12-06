# Jantar

Lightweight graphical shell for Wayland, written in Rust.

![Jantar desktop: icons, panel with pinned programs and the wallpaper menu](docs/screenshots/desktop.png)

![Jantar application menu: search, categories and installed programs](docs/screenshots/menu.png)

![Jantar calendar: a click on the panel clock shows the month](docs/screenshots/calendar.png)

![Jantar settings: choosing a wallpaper](docs/screenshots/settings.png)

![Jantar panel in edit mode: outlines, a remove button, add / settings / done](docs/screenshots/panel-edit.png)

![Jantar settings: the light color scheme on the Appearance page](docs/screenshots/appearance.png)

![Jantar notifications in the top right corner, the system tray with an application menu, the volume](docs/screenshots/tray-notifications.png)

![jantar-term: a translucent window with three tabs, the active one showing a git log](docs/screenshots/terminal.png)

![jantar-term's drop-down terminal (F12) over the desktop and a terminal window, with two tabs](docs/screenshots/terminal-quake.png)

![Jantar settings: the Terminal page (start with the session, size, font, opacity, colors, drop-down terminal)](docs/screenshots/settings-terminal.png)

Components:

- **jantar-shell** – wallpaper, bottom panel and start menu (layer-shell client, running on labwc),
- **jantar-settings** – settings application (iced),
- **jantar-term** – terminal with tabs, transparency and a drop-down (quake) mode toggled with F12,
- **jantar-wm** – own compositor based on Smithay (planned).

Goals: smooth and fast on low-end hardware, highly configurable through a single
`~/.config/jantar/jantar.toml` file, extensible with plugins.

Status: early development. Working: wallpaper (single image or slideshow), desktop icons, the panel with the
application menu (search, categories), pinned programs, the window list, the network state, the volume (wheel, click to mute), the system tray (StatusNotifierItem), notifications, and the clock with
a calendar, the panel's edit mode (drag widgets, thickness, screen edge), icon magnification and Lua plugins, color
schemes (Jantar, light, dark, high contrast; an accent color of one's own or taken from the wallpaper), the settings
application (wallpaper, displays, panel, clock format, appearance, terminal), and jantar-term (tabs, windows,
the drop-down terminal, color schemes from the desktop's to green / amber phosphor and an 8-bit home computer).

## Performance

Memory and CPU use of a whole session at idle, compared with other desktops. All of them ran in the same
virtual machine (Ubuntu 26.04, 2 cores, 4 GB RAM, 1280x800, no GPU: software rendering) and were started the
same way, from the console without a login manager. The values were measured after 90 s of idle; nothing else
was running.

| Desktop | Memory used | Session PSS | Processes | Idle CPU |
|---|---|---|---|---|
| console only (baseline) | 404 MB | 9 MB | 3 | 0.06% |
| **Jantar 0.2** (labwc, pixman renderer) | 432 MB | 53 MB | 9 | 0.02% |
| Fluxbox 1.3.7 (Xorg) | 440 MB | 122 MB | 6 | 0.09% |
| **Jantar 0.2** (labwc, GLES on llvmpipe) | 472 MB | 155 MB | 9 | 0.01% |
| Xfce 4.20 | 587 MB | 261 MB | 30 | 0.03% |
| MATE 1.26 (core) | 581 MB | 275 MB | 32 | 0.11% |
| LXQt (core, xfwm4) | 606 MB | 305 MB | 40 | 0.03% |
| KDE Plasma 6 (Wayland) | 1079 MB | 832 MB | 38 | 0.03% |

- **Jantar's session:** wallpaper, desktop icons, the panel and jantar-term (started minimized). jantar-shell
  takes about 9 MB and jantar-term about 7 MB (PSS); the rest is the compositor.
- **Fluxbox:** a window manager with its toolbar only.
- **Memory used:** MemTotal − MemAvailable.
- **Session PSS:** the sum over the session's processes, including Xorg.
- **Measured on:** 2026-12-06. The other desktops' figures date from the same morning.

## Building

Requires Rust (version pinned in `rust-toolchain.toml`) and `libwayland-dev`, `libxkbcommon-dev`, `pkg-config`.

```
cargo build --release
```

## Installing

Packages for Ubuntu 24.04+, Debian 13, current Fedora (x86_64 and arm64) and Armbian on arm64 boards
(the Ubuntu 24.04 or Debian 13 based images) come from signed repositories at
<https://spidero.github.io/jantar/>; they pull in the [labwc](https://labwc.github.io/) compositor.
Two channels: **stable** (releases) and **nightly** (built every night from `dev`; a stable release of the
same version replaces it). For nightly builds use `jantar-nightly` instead of `jantar-stable` below.

Ubuntu, Debian, Armbian:

```
sudo curl -fsSLo /usr/share/keyrings/jantar.gpg https://spidero.github.io/jantar/jantar.gpg
sudo curl -fsSLo /etc/apt/sources.list.d/jantar.sources https://spidero.github.io/jantar/apt/jantar-stable.sources
sudo apt update && sudo apt install jantar
```

Fedora:

```
sudo dnf config-manager addrepo --from-repofile=https://spidero.github.io/jantar/rpm/jantar-stable.repo
sudo dnf install jantar
```

Signing key fingerprint: `B8EB CD89 ABA7 8756 EE92  1A42 74B3 CA3D 8516 218A` (also in `dist/pkg/jantar.asc`).
If Jantar was installed with `tools/install.sh` before, run `tools/install.sh --uninstall` first: the copy
in `/usr/local` would be started instead of the packaged one. The `.deb` and `.rpm` files are attached to the [GitHub releases](https://github.com/spidero/jantar/releases) too.

From source (needs labwc installed):

```
tools/install.sh              # builds, then asks for sudo to copy files to /usr/local
tools/install.sh --uninstall
tools/package.sh              # or build .deb and .rpm (needs dpkg-deb and rpmbuild) into target/packages
```

Releases: a tag `vX.Y.Z` on `main` equal to the version in `Cargo.toml` builds the stable packages
(`.github/workflows/release.yml`); `nightly.yml` builds `dev` at 02:00 UTC when it has changed; `repo.yml`
then publishes both channels.

Log out and choose **Jantar** in the session menu of GDM, SDDM or another display manager. The **Jantar** button
on the panel opens the application menu (type to search, right button on a program to pin it to the panel);
Super+Space still opens labwc's menu, Super+Return opens a terminal window and F12 the drop-down terminal. The other
labwc keys stay the same (Alt+Tab, Alt+F4, Super+arrows). The shell log is in
`~/.local/state/jantar/jantar-shell.log`; after a crash the shell is restarted (up to 5 times in a row).

Per-user files, all optional:

| File | Purpose |
|---|---|
| `~/.config/jantar/session.env` | `KEY=VALUE` lines for the session, e.g. `XKB_DEFAULT_LAYOUT=pl` |
| `~/.config/jantar/autostart` | shell script run at login, e.g. `wlr-randr --output eDP-1 --scale 1.25` |
| `~/.config/jantar/labwc/` | your own labwc configuration (start from a copy of `/usr/share/jantar/labwc`, or `/usr/local/...` after `tools/install.sh`) |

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
jantar-shell msg edit-panel  # panel edit mode on/off
jantar-shell msg wallpaper-next  # slideshow: next image now (also wallpaper-prev)
```

The reply is `ok` or `error: ...`; the exit code is 0 only for `ok`.

### Terminal

jantar-term starts with the session as a minimized window (`[term] autostart`), so new windows and the
drop-down terminal open at once; all windows and tabs share that one process (about 16 MB of memory for
a window, 22 MB with three tabs and a second window; no CPU use while idle).

| Keys | |
|---|---|
| F12 | drop-down terminal: show / hide (`jantar-term --toggle`) |
| Ctrl+Shift+T / W / N | new tab (in the current tab's directory) / close tab / new window |
| Ctrl+PageUp / PageDown, Ctrl+Tab | previous / next tab; with Shift+PageUp/PageDown: move the tab |
| Ctrl+Shift+C / V, Shift+Insert | copy / paste; selecting copies, the middle button pastes |
| Shift+PageUp / PageDown / Home / End | scroll the history |
| Ctrl+plus / minus / 0 | font size |

Tabs can be dragged, closed with the middle button, and the wheel over the tab bar goes through them.
`jantar-term -e COMMAND` runs a command instead of the shell, `--tab` opens a tab in the focused window,
`--standalone` a process of its own. Settings: `[term]` and `[term.quake]` in `jantar.toml`, or the Terminal
page of the settings; changes apply at once.

Panel widgets can be added as Lua plugins, or made from a command's output with no code.
Jantar comes with `cpu` and `battery`. See [docs/plugins.md](docs/plugins.md).

## License

Jantar is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either version 3
of the License, or (at your option) any later version. See [LICENSE](LICENSE).
