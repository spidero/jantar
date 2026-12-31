# Jantar

[![Release](https://img.shields.io/github/v/release/spidero/jantar?label=release&color=d08a1e)](https://github.com/spidero/jantar/releases/latest)
[![CI](https://github.com/spidero/jantar/actions/workflows/ci.yml/badge.svg?branch=dev)](https://github.com/spidero/jantar/actions/workflows/ci.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)
[![Sponsor](https://img.shields.io/github/sponsors/spidero?label=sponsor&logo=githubsponsors&color=ea4aaa)](https://github.com/sponsors/spidero)

A light, modern desktop for Linux on Wayland, written in Rust. It looks good from the first start, stays
quick on an old computer, and lets you change almost anything without getting in your way.

**[Website](https://spidero.github.io/jantar/)** ·
**[Install](https://spidero.github.io/jantar/install.html)** ·
**[Try it from a USB stick](#try-it-without-installing)** ·
**[What's new](https://spidero.github.io/jantar/changelog.html)** ·
**[Plugins](https://spidero.github.io/jantar/plugins.html)** ·
**[Support the project](#contributing-and-support)**

![Jantar desktop: icons, panel with pinned programs and the wallpaper menu](docs/screenshots/desktop.png)

- [Why Jantar](#why-jantar)
- [Screenshots](#screenshots)
- [Performance](#performance)
- [Installing](#installing)
- [Using Jantar](#using-jantar)
- [Configuration](#configuration)
- [Contributing and support](#contributing-and-support)
- [License](#license)

## Why Jantar

- **Modern and good-looking:** soft light colors or warm amber, a rounded panel with the amber logo above it,
  wallpapers that cross-fade. Pick an accent of your own or take it from the wallpaper.
- **Light and quick:** Jantar draws everything itself and rests at zero CPU while you are not using it. The
  whole session takes about 80 MB ([measured](#performance)); it stays quick on an old laptop or a small ARM board.
- **Easy from the first minute:** start typing to find a program, pin it to the panel, change a setting and
  see it at once. There is no Apply button and nothing to learn first.
- **Yours to shape:** move the panel to any edge, rearrange its widgets, add your own as small
  [plugins](docs/plugins.md). All settings live in one file: copy it and your desktop moves with you.

The basics are all there: a window list and tray, volume, network, Bluetooth and battery, notifications,
four virtual desktops, a terminal with tabs, screenshots, a screensaver and a screen lock.

Jantar runs on the [labwc](https://labwc.github.io/) compositor and is made of:

- **jantar-shell:** the wallpaper, desktop icons, the panel and its menus.
- **jantar-settings:** the settings application.
- **jantar-term:** a terminal with tabs, a drop-down mode and color schemes ([more](docs/terminal.md)).
- **jantar-lock:** the screen locker, and the login screen in the same look (with greetd). There is a theme for
  SDDM too.
- **amber:** a two-panel file manager in the spirit of Total Commander (package `jantar-amber`). It also runs on
  its own in another Wayland desktop (KDE Plasma, GNOME, Sway): install only `jantar-amber`.

It is under active development; a compositor of our own (**jantar-wm**, on Smithay) is planned.

<details>
<summary><b>Everything it does, in detail</b></summary>

- **Desktop:** a single wallpaper, a slideshow or a gradient drawn from colors of your choice (ready-made ones
  to start from, linear or from the middle), and each monitor can have its own (a picture, a slideshow or a gradient), desktop icons (Computer, Trash, the Desktop folder):
  select several with a rectangle and drag them together, drop files on the Trash or a folder, rename in
  place, "New folder" and "Move to the trash…" from the right-click menu (the trash always asks first),
  "Properties" with the file's type, size and date and the program that opens its type (changed there for good).
  Files drag both ways between the desktop and other programs (file managers, browsers, editors):
  on the same disk they move, from another disk they are copied.
- **Panel:** the application menu with categories and a search that also finds open windows and
  calculates (`12*7`, `100+23%`; Enter copies the result) and finds files in your home folder by name (no index, nothing
  runs in the background; Enter opens the file, the right button its folder; can be turned off), pinned programs, the window list, the system
  tray, volume (a slider popup on click, with the screen brightness on laptops; mute with the middle button; the volume and brightness keys show the level on screen), network (a click lists the Wi-Fi networks: connect, enter a password, disconnect, Wi-Fi on and off; and the VPN connections: on and off, connect automatically, remove, and a WireGuard file added with "Add from file…"), Bluetooth (a click searches and lists the devices: pair and connect, disconnect, forget; it shows only when the computer has Bluetooth), battery with power profiles, and a clock with a calendar.
- **Screenshots:** Print takes the whole screen. Shift+Print freezes every monitor and opens an editor on it,
  like Flameshot's: drag an area (it can start on one monitor and end on another; a click takes a monitor), drag its
  handles or the inside to change it, arrow keys nudge it. Mark it up: pencil, line, arrow, rectangle, box, ellipse,
  marker, text, numbered circles, and **pixelate** and **blur** to hide things (both are done on the saved picture,
  with fresh random noise for every mark; for passwords and other secrets the filled box is the safest). Enter saves
  and copies, Ctrl+C only copies, Ctrl+S only saves, Esc cancels; the buttons do the same. The picture goes to
  Pictures/Screenshots and the clipboard, and its notification opens it. On monitors of different scales the
  picture keeps the sharpest one. Settings → Keyboard shortcuts (or `[screenshot] editor`) choose what Shift+Print
  opens: this editor, only the area (saved and copied at once) or another program, such as `flameshot gui`.
- **Removable disks:** a notification when a USB stick or card is plugged in, with Open (mounts it and opens
  the file manager) and Eject (unmounts it and powers it off, then says it is safe to remove). The panel's disks
  widget writes an .iso or .img image to a stick to start a computer from (also "Write to USB stick…" in the file
  manager): a question before anything is overwritten, a progress bar, then the stick is read back and compared
  (can be skipped); images that would not start anything from a stick (Windows ISOs, for one) are refused.
- **Amber, the file manager:** two panels side by side with Total Commander's keys (F3 view, F4 edit, F5 copy,
  F6 move, Shift+F6 rename, F7 new folder, F8 to the Trash, F10 the menu; Ctrl+Q quits, asking first unless told not
  to), each of which can be changed (Help, Change shortcuts…), tabs, a **sidebar**
  (Ctrl+B) with the home folder and its usual folders, the Trash, plugged-in drives and favourites, and below
  them the type, size, permissions and owner of the file under the cursor (plugins add more: a song's tags, a
  PDF's pages, a photo's camera, a film's codecs), places and drives also in a menu (Alt+F1), favourite folders (Ctrl+D), finding
  files by name, text, size and date, also with regular expressions (Alt+F7), renaming many at once with find and
  replace (Ctrl+M), permissions (Alt+A), the clipboard shared with
  other programs and dragging both ways. Space marks a folder and counts its size, Ctrl+S filters the list
  as you type, Alt+T opens a terminal there, Shift+F4 makes an empty file, and Checksums… compares a download
  with its MD5, SHA-1, SHA-256 or SHA-512 sum. Copies keep tags and access lists.
  **Icons with thumbnails** instead of the list (Alt+I), kept where other programs look for them too, made only for
  what is on the screen and never for servers. **Two files compared** side by side, text line by line, anything else
  in hex; the viewer (F3) reads Windows and DOS encodings and shows hex, and text in it can be selected with the mouse and copied.
  **Quick view** (Ctrl+Shift+Q) shows the file under the cursor in place of the other panel, Ctrl+Shift+B lists **all files
  from the subfolders** together, Find duplicates puts files with the same content in groups (nothing is deleted for you), and
  large files are split and joined with a checksum, as Total Commander does. **Archives built in**: zip and tar open like folders (7z and RAR through
  the system's programs), files are taken out, added and deleted, and folders packed and unpacked. **Synchronize
  folders** compares the two panels and copies what you choose, never deleting anything. The path line can be
  typed in, with folders and recent places offered, and its folders are links. Columns are made wider or
  narrower by dragging the line before their heads, and Size or Modified can be hidden; the lines between the panels
  and next to the sidebar are dragged the same way. Open with… picks the
  program for a file. **Servers:** Connect to a server… (Ctrl+N; Commands, Alt+F1) shows an SFTP, SMB, FTP, FTPS or WebDAV server in the active panel as a
  folder, mounted by the system (sshfs, gvfs; the dialog says what is installed); passwords are not kept. An SFTP
  server can open in a window of its own, both panels on it, as if amber ran there (the server needs only SSH):
  copies within the server and deleting are done on the server itself (`cp`, `rm` over the same connection,
  no second login), so large files do not travel through your computer. Its
  settings are on the Amber page.
- **Clipboard history:** a panel widget keeps the last 10 copied texts and pictures (in memory only, never written to disk;
  password managers' copies are skipped); a click on one puts it on the clipboard again. Pictures: 5 and 20 MB at most by
  default, or none.
- **Editing the panel:** drag widgets around, change the thickness and the screen edge, round its corners,
  let it hide until the pointer reaches the screen edge, size the application menu's logo (it rises above the
  panel), magnify icons under the pointer. Widgets can also be [Lua plugins](docs/plugins.md).
- **Plugins and tiles:** plugins on the panel and as tiles on the desktop (a big number, a level bar, lines
  and a chart; a plugin may add many, such as sticky notes, through "Add a tile…" in the desktop menu); a signed catalog (memory, CPU temperature, sensors, wireless device batteries, weather, notes) and a Plugins
  page in the settings to install, update, configure and write your own.
- **Virtual desktops:** four by default, with names of your own; Ctrl+F1…F4 switch (Super+1… or none
  instead), Ctrl+Shift+F1… take the window along, the wheel over the wallpaper switches too (round and round, or stopping at the first and the last). A switcher
  on the panel marks the desktops with windows, and the window list shows the current desktop's windows.
- **Notifications** in the top right corner, and a bell on the panel with the list of recent ones and **Do not disturb**
  (urgent ones still show; the list is kept in memory only).
- **Look:** color schemes (light by default, Jantar amber, dark, high contrast); an accent color of your own or taken from the
  wallpaper. Window title bars, borders, labwc's menus and the window switcher take the same colors
  (or an installed labwc/Openbox theme), with rounded corners and shadows. Qt programs follow the scheme too (`[theme] qt`),
  those started after it changed. One mouse pointer theme and size
  (Breeze at 24 pixels by default) for the desktop and every program.
- **Remote desktop**: your screen over VNC, in a package of its own (`jantar-remote`) that nothing installs for
  you: [off until you turn it on](docs/plugins.md#remote-desktop-a-package-of-its-own), through SSH by default.
- **Settings:** wallpaper, displays, night light, panel, desktops, date and time (zone, time from the internet and a time server of your own, the panel clock), notifications, appearance, terminal, keyboard, mouse and touchpad, shortcuts, power, printers, default applications, autostart, sets of programs (Debian and Ubuntu), plugins, the file manager, the kiosk, accessibility and a copy of the whole desktop in one file.
- **Keyboard:** the layout and its variant, Num Lock on after login (the default), key repeat; every
  shortcut can be changed or turned off, and own shortcuts run commands.
- **Screensaver:** instead of a black screen, the wallpaper blurred and dimmed with the time and the date,
  optionally with softly drifting lights or an animation from the plugin catalog (falling sand, an ant
  colony, an aquarium, snow that settles on the clock...); a preview in the settings. The screens go off later.
- **Screen lock** with the session password (Super+L, the application menu).
- **Programs at login:** the system's autostart programs (network and Bluetooth applets, KWallet or
  GNOME Keyring unlocking, your own from `~/.config/autostart`) and a polkit agent, so programs can ask for
  the administrator password.
- **Accessibility**, on a page of its own in the settings: high contrast (GTK programs too), text up to twice
  as large, a larger pointer, a magnifier (Super+M, Super+= and Super+-; a square around the pointer or the whole screen).
  For people who do not see the screen, the desktop can say the window and desktop in use, the program chosen in the
  menu, the volume and notifications (Super+Alt+S; Super+Alt+W says the time, the window and the battery), and
  start the Orca screen reader. An on-screen keyboard comes up from a button on the panel (it needs `wvkbd`; it is not there on
  the lock screen). Speech needs `speech-dispatcher`; Orca does not read Jantar's own windows
  (settings, Amber, terminal) yet.
- **Night light:** warmer colours from sunset to sunrise (worked out for your time zone's main city, with no
  internet), between two times of your choice, or always, fading in and out; `jantar-shell msg night-light-toggle`
  for a key of your own.
- **Power:** the screens go off and the screen locks after a while without use (a playing video holds it
  back); the screen locks before the computer sleeps.
- **Languages:** English, Polish, German, Spanish, Lithuanian, Latvian, Estonian, Norwegian (Bokmål) and
  French, chosen from the system's language (`LANG`).
- **Safe launchers:** a `.desktop` file on the desktop that is not marked as executable asks first:
  it shows the command it would run and offers "Trust and run".

</details>

## Screenshots

<table>
<tr>
<td><img src="docs/screenshots/menu.png" alt="The application menu: search, categories, installed programs and the power buttons"></td>
<td><img src="docs/screenshots/panel-edit.png" alt="The panel in edit mode: add / settings / done buttons at its end"></td>
</tr>
<tr><td align="center">Application menu</td><td align="center">Panel edit mode</td></tr>
<tr>
<td><img src="docs/screenshots/desktop-select.png" alt="Two desktop folders selected with a rectangle"></td>
<td><img src="docs/screenshots/desktop-rename.png" alt="A desktop file renamed in place, under its icon"></td>
</tr>
<tr><td align="center">Desktop: selecting with a rectangle</td><td align="center">Desktop: renaming in place</td></tr>
<tr>
<td><img src="docs/screenshots/calendar.png" alt="A click on the panel clock shows the month"></td>
<td><img src="docs/screenshots/tray-notifications.png" alt="Two notifications in the top right corner"></td>
</tr>
<tr><td align="center">Calendar</td><td align="center">Notifications</td></tr>
<tr>
<td><img src="docs/screenshots/menu-search.png" alt="The application menu with a word typed: a program, an open window and files with that word in the name"></td>
<td><img src="docs/screenshots/amber-icons.png" alt="Amber, the file manager: pictures as icons with thumbnails in the left panel"></td>
</tr>
<tr><td align="center">Search in the menu: programs, open windows, files</td><td align="center">Amber: icons with thumbnails</td></tr>
<tr>
<td><img src="docs/screenshots/settings-gradient.png" alt="Settings: a gradient wallpaper, its colors, shape and direction"></td>
<td><img src="docs/screenshots/appearance.png" alt="Settings: color schemes and the accent color on the Appearance page"></td>
</tr>
<tr><td align="center">Settings: gradient wallpaper</td><td align="center">Settings: appearance</td></tr>
<tr>
<td><img src="docs/screenshots/settings-desktops.png" alt="Settings: the number of virtual desktops, their names and the keys that switch them"></td>
<td><img src="docs/screenshots/plugins.png" alt="The panel's right end: the desktop switcher, a command's output and the cpu plugin"></td>
</tr>
<tr><td align="center">Settings: virtual desktops</td><td align="center">Panel: desktops and plugins</td></tr>
<tr>
<td><img src="docs/screenshots/settings-terminal.png" alt="Settings: the terminal's size, font, opacity and color scheme"></td>
<td><img src="docs/screenshots/settings-autostart.png" alt="Settings: programs started at login, each with a switch"></td>
</tr>
<tr><td align="center">Settings: terminal</td><td align="center">Settings: autostart</td></tr>
<tr>
<td><img src="docs/screenshots/terminal-quake.png" alt="jantar-term as a drop-down terminal with three tabs"></td>
<td><img src="docs/screenshots/lock.png" alt="The screen lock: the blurred wallpaper, the time and the password field"></td>
</tr>
<tr><td align="center">Drop-down terminal (F12)</td><td align="center">Screen lock</td></tr>
<tr>
<td><img src="docs/screenshots/tiles.png" alt="Tiles on the desktop: weather, CPU load and temperature, memory and device batteries"></td>
<td><img src="docs/screenshots/settings-plugins.png" alt="Settings: installed plugins with their switches and settings, and the catalog"></td>
</tr>
<tr><td align="center">Desktop: plugin tiles</td><td align="center">Settings: plugins</td></tr>
<tr>
<td><img src="docs/screenshots/screensaver.png" alt="The screensaver: the blurred wallpaper with the clock, a calendar and the weather"></td>
<td><img src="docs/screenshots/screenshot-editor.png" alt="The screenshot editor: an area of the screen with an arrow, numbered circles and a marker, and the toolbar under it"></td>
</tr>
<tr><td align="center">Screensaver with panels</td><td align="center">Screenshot editor (Shift+Print)</td></tr>
<tr>
<td><img src="docs/screenshots/network.png" alt="The network popup: Wi-Fi networks, a connected WireGuard VPN and an OpenVPN connection"></td>
<td><img src="docs/screenshots/usb-image.png" alt="A Linux image being written to a USB stick: a notification with a progress bar"></td>
</tr>
<tr><td align="center">Network: Wi-Fi and VPN</td><td align="center">Writing an image to a USB stick</td></tr>
<tr>
<td><img src="docs/screenshots/settings-accessibility.png" alt="Settings: high contrast, the size of the text and the pointer, the magnifier"></td>
<td><img src="docs/screenshots/settings-kiosk.png" alt="Settings: the kiosk's web page, its browser and the switch that turns it on"></td>
</tr>
<tr><td align="center">Settings: accessibility</td><td align="center">Settings: kiosk</td></tr>
<tr>
<td><img src="docs/screenshots/screensaver-aquarium.png" alt="The screensaver with an animation: an aquarium behind the clock"></td>
<td><img src="docs/screenshots/terminal.png" alt="jantar-term as a window with two tabs"></td>
</tr>
<tr><td align="center">Screensaver with an animation from the plugin catalog</td><td align="center">Terminal with tabs</td></tr>
</table>

## Performance

Memory and CPU use of a whole session at idle, compared with other desktops.

| Desktop | Memory used | Session PSS | Processes | Idle CPU |
|---|---|---|---|---|
| console only (baseline) | 404 MB | 9 MB | 3 | 0.06% |
| **Jantar 0.17** (labwc, pixman renderer) | 453 MB | 78 MB | 15 | 0.01% |
| Fluxbox 1.3.7 (Xorg) | 440 MB | 122 MB | 6 | 0.09% |
| Xfce 4.20 | 587 MB | 261 MB | 30 | 0.03% |
| MATE 1.26 (core) | 581 MB | 275 MB | 32 | 0.11% |
| LXQt (core, xfwm4) | 606 MB | 305 MB | 40 | 0.03% |
| GNOME 50 (core, Wayland) | 1003 MB | 624 MB | 68 | 0.15% |
| KDE Plasma 6 (Wayland) | 1079 MB | 832 MB | 38 | 0.03% |

How it was measured (2026-12-06; GNOME on 2026-12-26, Jantar 0.17 on 2026-12-30):

- **Machine:** the same virtual machine for all (Ubuntu 26.04, 2 cores, 4 GB RAM, 1280x800, no GPU), each
  desktop started from the console without a login manager, measured after 90 s of idle.
- **Jantar's session** (the packages built before the 0.17 release): wallpaper, desktop icons, the panel and jantar-term
  (minimized). jantar-shell takes 13 MB, jantar-term 8 MB, the compositor (labwc) 24 MB and the polkit agent,
  which the other desktops run too, 14 MB. Without a GPU the session picks the pixman renderer by itself.
- **Fluxbox:** the window manager with its toolbar only.
- **GNOME:** the `gnome-core` package, its welcome window dismissed; gnome-shell takes 302 MB, the Software
  app it keeps in the background 71 MB.
- **Memory used** is MemTotal − MemAvailable. **Session PSS** is the sum over the session's processes,
  Xorg included.

## Installing

Packages for Ubuntu 24.04+, Debian 13, current Fedora (x86_64 and arm64), Armbian on arm64 boards and
Arch Linux (x86_64) come from signed repositories at <https://spidero.github.io/jantar/>; they pull in
labwc. Use **stable** for releases, or **nightly** (`nightly` instead of `stable` below) for builds of `dev`.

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

Arch Linux (or build the package yourself: `git clone https://github.com/spidero/jantar && cd jantar/dist/arch && makepkg -s && sudo pacman -U jantar-[0-9]*.pkg.tar.zst jantar-amber-*.pkg.tar.zst`):

```
curl -fsSLO https://spidero.github.io/jantar/jantar.asc
sudo pacman-key --add jantar.asc && sudo pacman-key --lsign-key B8EBCD89ABA78756EE921A4274B3CA3D8516218A
printf '\n[jantar]\nServer = %s\n' 'https://spidero.github.io/jantar/arch/stable/$arch' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu jantar
```

Signing key fingerprint: `B8EB CD89 ABA7 8756 EE92  1A42 74B3 CA3D 8516 218A` (also in `dist/pkg/jantar.asc`).
The `.deb` and `.rpm` files are attached to the [GitHub releases](https://github.com/spidero/jantar/releases)
too. Building and installing from source: [docs/development.md](docs/development.md).

### Try it without installing

The live image (`jantar-live-VERSION-amd64.iso`, attached to the
[releases](https://github.com/spidero/jantar/releases/latest)) starts Debian 13 with Jantar, Firefox and
a few programs from a USB stick or a DVD, on x86_64 computers (BIOS or UEFI), in English, Polish, German,
Spanish, French, Lithuanian, Latvian, Estonian or Norwegian. The *Install Jantar* icon on its desktop
installs it with Calamares. Write it to a stick with GNOME Disks, balenaEtcher, Rufus (*DD Image* mode)
or `sudo dd if=jantar-live-VERSION-amd64.iso of=/dev/sdX bs=4M oflag=sync status=progress`.

It runs in memory, so changes go at power-off (the shell says so). To keep them, add a partition
labelled `persistence` after the image with a `persistence.conf` saying `/ union`, and start the
*Keep changes on the stick* entry under *More languages, safe mode*:

```
echo ',,L' | sudo sfdisk --append /dev/sdX
sudo mkfs.ext4 -L persistence /dev/sdX4
sudo mount /dev/sdX4 /mnt && echo '/ union' | sudo tee /mnt/persistence.conf && sudo umount /mnt
```

The installer asks which sets of programs to add: office, games, multimedia, programming or
security, any number of them. They are downloaded while the system installs; without a network it is
installed anyway and offers them later. On an installed Debian or Ubuntu the same sets are on the settings'
**Program sets** page, or in a terminal (from Jantar's apt repository):

```
sudo apt install jantar-metapackage-installer
jantar-metapackage-installer list
sudo jantar-metapackage-installer install office
```

The image is built with live-build: `tools/live.sh build` (configuration in `dist/live`).

## Using Jantar

Log out and choose **Jantar** in the session menu of GDM, SDDM or another display manager.

### The login screen

Jantar has a login screen of its own, which looks like its screen lock. It is installed but not switched on,
because the login screen belongs to the whole computer. It runs under [greetd](https://git.sr.ht/~kennylevinsen/greetd),
a small login manager without Qt or an X server. To use it, on Debian and Ubuntu:

```sh
sudo apt install greetd
sudo cp /usr/share/jantar/greetd/config.toml /etc/greetd/config.toml
sudo systemctl enable --force greetd    # in place of the login manager there was
```

and restart the computer. On Arch write `user = "greeter"` instead of `_greetd`, on Fedora `user = "greetd"`, in
`/etc/greetd/config.toml`. The arrow keys choose the user, Tab goes to the session, Restart and Power off.
Only Wayland sessions are offered. Its colors and wallpaper come from `/etc/jantar/greeter.toml`: the `[theme]`
and `[wallpaper]` sections, written as in `jantar.toml`, with a picture every user may read.
Messages are in `journalctl -t jantar-greeter`.
The last user and session are remembered in the account's home folder; on Arch that account has none, so there
the screen starts with the first user each time.

If you stay with SDDM, there is a theme in Jantar's style (the gradient of its wallpapers, a clock and a light
card). To use it:

```sh
sudo mkdir -p /etc/sddm.conf.d && printf '[Theme]\nCurrent=jantar\n' | sudo tee /etc/sddm.conf.d/jantar-theme.conf
```

Its colors, the dimming and an optional picture are in `/usr/share/sddm/themes/jantar/theme.conf`
(copy the lines to `theme.conf.user` beside it to keep them across updates).

| Keys | |
|---|---|
| the **Jantar** button | the application menu: type to search; right button on a program pins it to the panel |
| Super+Return | a terminal window |
| F12 | the drop-down terminal ([terminal keys](docs/terminal.md)) |
| Super+E | the file manager |
| Super+L | lock the screen |
| Ctrl+F1…F4 | switch desktops; with Shift take the window along (Super+1… in the settings) |
| Ctrl+Alt+←/→ | the previous / next desktop; with Shift take the window along |
| Super+M, Super+=, Super+- | the magnifier: on and off, larger, smaller |
| Super+Alt+S, Super+Alt+W | the desktop speaks: on and off; say the time, the window and the battery |
| Super+Space | labwc's menu |
| Alt+F2 | run a program: type its name or a command |
| Alt+Tab, Alt+F4, Super+A, Super+arrows | switch, close, maximize and snap windows |
| Super+Ctrl+←/↓/→ | the window to the left, middle or right third of the screen |
| Super+Shift+←/→ | the window to the left or right two thirds |

**Window zones:** take a window by its title bar, hold Super (or Ctrl, Alt, Shift) and drop it on the zone that lights up:
a third, two thirds or a quarter of the screen. Which zones there are is set on the settings' **Appearance** page
(`[windows] zones` in `jantar.toml`).

Every shortcut can be changed, turned off or added (a key that runs a command, one of Jantar's
actions or an installed program, chosen from a list) on the settings' **Keyboard shortcuts** page, or in `[keys]` of `jantar.toml`.

Right-clicking the desktop opens the desktop settings; right-clicking the panel lets you edit it.

Optional per-user files:

| File | Purpose |
|---|---|
| `~/.config/jantar/session.env` | `KEY=VALUE` lines for the session, e.g. `XKB_DEFAULT_LAYOUT=pl` |
| `~/.config/jantar/autostart` | shell script run at login, e.g. `wlr-randr --output eDP-1 --scale 1.25` |
| `~/.config/jantar/labwc/` | your own labwc configuration (start from a copy of `/usr/share/jantar/labwc`) |

### Kiosk: a single program

The session "Jantar Kiosk" on the login screen shows one program on the whole screen: no panel, desktop,
shortcuts or screen lock, and Ctrl+Alt+F1…F12 do not switch to a console. The program is started again
whenever it ends. Set it on the settings' **Kiosk** page, or in `jantar.toml`, of the kiosk's user:

```toml
[kiosk]
enabled = true               # the session does not start without it
url = "https://example.org"  # in the first browser found: Firefox, Chromium, Chrome...
restart_after = 5            # minutes without use, then from the start again; 0 = never
# browser = "chromium"       # another browser, by its program's name
# private = false            # keep cookies and logins (a private window otherwise)
# command = "foot"           # a program instead of a page (without url)
```

To start it with the computer, give the kiosk a user of its own without administrator rights and let the login
manager log it in. With greetd, at the end of `/etc/greetd/config.toml`:

```ini
[initial_session]
command = "jantar-kiosk"
user = "kiosk"
```

With SDDM, in `/etc/sddm.conf.d/kiosk.conf`:

```ini
[Autologin]
User=kiosk
Session=kiosk-jantar
Relogin=true
```

There is no way out of the session at the computer itself, so set up SSH first. To turn the kiosk off, log in
to the kiosk's account through SSH and run `jantar-shell kiosk --off`: it ends the session, which does not start
again. With automatic login, delete those lines (or `/etc/sddm.conf.d/kiosk.conf`) first and restart the computer
afterwards.
Without automatic login, restarting the computer brings the login screen, where another session can be chosen.

The rest is outside
Jantar and up to you:

- **Magic SysRq.** On some systems (Debian among them) Alt+SysRq+R gives Ctrl+Alt+F1…F12 back, and with
  them a console that asks for a login. Turn it off with `kernel.sysrq = 0` in
  `/etc/sysctl.d/90-kiosk.conf`, then restart the computer.
- **Restarting the computer.** Whoever can reach the power button or a USB port can start another
  system or change the boot options: set passwords for the firmware and for GRUB.
- **The program itself.** A browser may still open files or other pages; limit it with its own policies.

The log is `~/.local/state/jantar/jantar-kiosk.log`.

### Programs started at login

The session starts the XDG autostart programs, as other desktops do: the entries in
`~/.config/autostart` and `/etc/xdg/autostart`. A file in `~/.config/autostart` replaces the system one with
the same name, and `Hidden=true` in it turns that program off. The settings' "Autostart" page does this
for you: it turns programs on and off, adds installed applications and removes your own entries. Entries meant only for other desktops
(`OnlyShowIn=KDE`, ...) are skipped, and so are programs that do what Jantar does itself (tray watchers,
notification daemons, screen lockers, other panels). When no polkit agent is among them, the session starts
one that is installed (KDE, GNOME, MATE or LXQt); the packages recommend one. See the choice and the reasons:

```
jantar-shell autostart --list
```

What was started is logged in `~/.local/state/jantar/autostart.log`.

Passwords saved by Chrome, Chromium, VS Code and other Electron programs: they know the desktops they
can store them for, and on an unknown one, like Jantar, they keep them only lightly obscured. Tell them the
store, e.g. `--password-store=gnome-libsecret` (GNOME Keyring) or `--password-store=kwallet6` (KWallet); for
VS Code put `"password-store": "gnome-libsecret"` in `~/.vscode/argv.json`. The keyring opens with the
login password when the display manager unlocks it (PAM, as GDM and SDDM set it up).

The shell log is in `~/.local/state/jantar/jantar-shell.log`. After a crash the shell is restarted, up to
5 times in a row.

## Configuration

All settings live in `~/.config/jantar/jantar.toml` (example: `crates/jantar-config/jantar.example.toml`);
copying that one file moves the whole setup to another computer. Changes apply as soon as the file is
saved, whether by the settings application or by hand. Check a file without starting the shell:

```
jantar-shell --check-config [PATH]
```

A running shell takes commands; the reply is `ok` or `error: ...`, and the exit code is 0 only for `ok`:

```
jantar-shell msg reload          # re-read jantar.toml now
jantar-shell msg lock            # lock the screen
jantar-shell msg edit-panel      # panel edit mode on/off
jantar-shell msg run             # the run dialog (Alt+F2) on/off
jantar-shell msg wallpaper-next  # slideshow: next image now (also wallpaper-prev)
jantar-shell msg screensaver     # show the screensaver now (a preview)
jantar-shell msg screensaver-edit  # show it to drag its panels with the mouse
jantar-shell msg version
jantar-shell msg quit
```

### A copy of the desktop

The settings' **Desktop copy** page writes the whole desktop to one file, `jantar-<date>.tar.gz`: the settings, your plugins
with their data, the wallpaper picture and a list of the installed programs. Bring it back there, on this computer or another
one; the programs that are missing come with a command to install them. The same without a window:

```sh
jantar-settings --export ~/Documents
jantar-settings --import ~/Documents/jantar-2026-12-28.tar.gz
```

Passwords and keys found in the settings are left out; commands you typed and the plugins' data are copied as they are. What
was there before a restore is saved in `~/.local/state/jantar` first. Restore only files of your own: the plugins and commands in
them run on your computer. The kiosk mode is never turned on by a copy.

## Contributing and support

Bug reports, ideas and pull requests are welcome: see [CONTRIBUTING](.github/CONTRIBUTING.md) and the
[issue forms](https://github.com/spidero/jantar/issues/new/choose); questions go to
[Discussions](https://github.com/spidero/jantar/discussions). Security problems go privately through
the [security policy](.github/SECURITY.md). Everyone taking part follows the
[code of conduct](.github/CODE_OF_CONDUCT.md).

If Jantar is useful to you, you can support its development through
[GitHub Sponsors](https://github.com/sponsors/spidero) or [PayPal](https://paypal.me/spidero). Support is a voluntary
donation and does not buy features or priority.

## License

Jantar is free software: you can redistribute it and/or modify it under the terms of the
GNU General Public License as published by the Free Software Foundation, either version 3
of the License, or (at your option) any later version. See [LICENSE](LICENSE).
