# Plugins

![Plugins on the panel: a command's output ("up 40h") and the bundled cpu plugin](screenshots/plugins.png)

A plugin is a small Lua script that describes a widget on the panel. Jantar draws the
widget with the theme's font and colours, so a plugin needs no graphics code. A plugin
can also add columns and file views to amber, the file manager: see
[Plugins for amber](#plugins-for-amber).

Jantar comes with two plugins:

| Plugin | Shows | Settings in `[plugins.<name>]` |
|---|---|---|
| `cpu` | CPU load, e.g. `CPU 12%`; a tile adds a level bar and a chart | `interval` (seconds, default 2), `graph` (a chart on the panel too, default `false`) |
| `battery` | charge, e.g. `Bat 85% +` while charging, hidden without a battery | `interval` (default 30), `low` (percent, default 15: shown faded with `!`) |

## Remote desktop: a package of its own

The `remote` plugin shows your screen to a VNC viewer through
[wayvnc](https://github.com/any1/wayvnc). New in Jantar 0.15.
Remote access should be there only for those who want it, so it is not part of Jantar: no other package installs, recommends or suggests
it. Install `jantar-remote` yourself (it needs wayvnc 0.9 or newer), then add *Remote
desktop* to the panel or the desktop.

```sh
sudo apt install jantar-remote     # Fedora: sudo dnf install, Arch: sudo pacman -S
```

- **Installing it turns nothing on.** A click asks (`VNC?`), a second one within a few
  seconds turns it on; one click turns it off at once. `VNC 2` means two viewers, and a
  notification says when one connects (with a network address already at the connection,
  before the password).
- **It never runs unseen.** wayvnc ends when you turn it off, take the widget away, change
  one of its settings, or when the shell ends, even by a crash. It stays off then.
  Only when wayvnc ends by itself, such as with the last monitor unplugged, does the
  widget show `VNC…` and try again until you click it.
- **By default only through SSH.** No port is open. wayvnc listens on a socket in a
  directory only you can enter; the tile on the desktop shows its path. On the other
  computer, with your SSH login:

  ```sh
  ssh -N -L 5900:/run/user/1000/jantar-remote-wayland-0/vnc.sock you@computer
  ```

  and point the VNC viewer at `localhost:5900`.

| Setting in `[plugins.remote]` | Meaning |
|---|---|
| `address` | empty (default): SSH only. An address of this computer, or `0.0.0.0` for all: open to that network, see below |
| `port` | the port with an `address` (5900) |
| `only_listed` | with an `address`: let in only the computers in `allowed` (default `false`) |
| `allowed` | their addresses or networks, e.g. `"192.168.1.64, 10.100.0.0/24"` (IPv4 and IPv6, up to 64) |
| `output` | the monitor to show, e.g. `HDMI-A-1`; empty: the first, and a middle click shows the next |
| `view_only` | no remote mouse and keyboard (default `false`); the clipboard is still shared |
| `autostart` | turn it on once when a session starts (default `false`) |

With an `address` it starts only when `~/.config/wayvnc/config` has a user name, a password
of at least 12 characters (or `enable_pam=true`) and a key, and nobody else can read them.
Set the login and password in the settings, Plugins, Remote desktop, Settings: the window can
make a password up, creates the key and shows its fingerprint. The same in a terminal, over
SSH for one:

```sh
jantar-remote setup
```

It asks for a login and a password (or makes one up), creates the key and shows its
fingerprint. They are only for the remote desktop, not those of your account. Run again, it
only adds what is missing; `jantar-remote setup --replace` sets a new login and password.
`jantar-remote fingerprint` shows the fingerprint later. The key needs `ssh-keygen`
(package `openssh-client`, `openssh` on Fedora and Arch).

The plugin always makes wayvnc require the password and encryption, whatever else that file
says. The viewer must support RSA-AES (TigerVNC does), or TLS with `private_key_file`
and `certificate_file`. The key is how a viewer recognises your computer: compare its
fingerprint with the one from `setup` when it first asks. KRDC and other viewers that know only
the older kinds of login cannot connect this way. When something is missing, the widget shows `VNC!`, a
notification says what, and nothing starts.

With `only_listed` a connection from any other computer is closed at once, before wayvnc
hears of it; an empty or wrong list means that nothing starts. It comes on top of the password
and the encryption, not instead of them: on a local network an address can be forged, and
a router may give a computer another one tomorrow. Through SSH the list does not apply:
there the keys and `sshd` decide who comes in.

Do not open the port to the internet: use
SSH or a VPN there.

## More plugins: the catalog

More plugins are in Jantar's catalog, [spidero/jantar-plugins](https://github.com/spidero/jantar-plugins).
Every plugin there is reviewed and tested before it is published. Today it has `memory`
(memory in use, with a chart), `cpu-temp` (the processor's temperature), `devices`
(batteries of wireless mice, keyboards and headsets) and `weather` (from Open-Meteo).

![The Plugins page of the settings](screenshots/settings-plugins.png)

The easiest way is the settings application, on the Plugins page. You can also open it by
right-clicking a tile and choosing "Plugin settings…". The page has three parts:

- **Installed**: each plugin with switches for the panel and the desktop, its settings
  (a form built from its `plugin.toml`), an update when the catalog has a newer
  version, and a Remove button for plugins in your own folder (your own code goes to the
  Trash).
- **Available**: the catalog's plugins that are not installed yet, with the programs
  they need, and an Install button.
- **Your own**: "New plugin" makes a working plugin from a template in your folder and
  opens it in your editor. "Open the folder" opens `~/.local/share/jantar/plugins`.

You can also install them from a terminal:

```sh
jantar-shell plugin available       # the catalog's plugins, with what is installed
jantar-shell plugin install memory
jantar-shell plugin update          # every plugin from the catalog
jantar-shell plugin list            # installed plugins and where they come from
jantar-shell plugin remove memory
```

A plugin from the catalog goes to `~/.local/share/jantar/plugins/<name>/`, and the
running shell loads it at once. The catalog's index is signed with the key of Jantar's
packages (`/usr/share/jantar/jantar.gpg`, checked with `gpgv`), and each file is checked
against the index's SHA-256 sum before it is saved. A plugin you wrote yourself, with the
same name, is never replaced. Removing a plugin from the catalog deletes it; removing
one of your own moves it to the Trash.

## Adding a plugin to the panel

You can add a plugin in either of these places:

- the settings application: Panel page, "Add a widget…";
- the panel's edit mode: the "+" button.

You can also add its name to the widget list in `~/.config/jantar/jantar.toml`:

```toml
[panel]
widgets = ["launcher", "pinned", "tasklist", "cpu", "battery", "network", "clock"]

[plugins.cpu]
interval = 3
```

## Tiles on the desktop

![Tiles on the desktop: weather, CPU load and temperature, memory and device batteries](screenshots/tiles.png)

A plugin whose `plugin.toml` lists `"desktop"` in `places` can also stand on the desktop
as a tile. Right-click the wallpaper and pick it under "Add a tile". Drag a tile with the
left button to move it, also to another monitor. Right-click a tile to change its size (small, medium, large) or
to remove it. A click with the left or middle button goes to the plugin, as on the panel.

Tiles are saved in `jantar.toml`. `x` and `y` are in logical pixels from the top-left
corner of the tile's monitor: `output` (a connector name such as `HDMI-A-1`) or, without
it, the main monitor. While that monitor is unplugged, the tile waits on the main one:

```toml
[[desktop.tiles]]
plugin = "cpu"
x = 900
y = 40
size = "medium"          # small, medium (default) or large
output = "HDMI-A-1"      # optional; the main monitor by default
```

A tile has more room than the panel, so `view` gets `"desktop"` and can return more:
a heading (`title`, by default the plugin's title), the main text drawn large with a
level bar (`value`) beside it, up to 8 `lines` under it, and a chart (`graph`) along the
tile's bottom edge. With `lines` the chart is drawn faint, behind them. When the text is
too wide for the bar beside it, the bar goes under the text.

### Notes and other tiles you can add many times

A plugin with `multiple = true` in its `plugin.toml` can stand on the desktop many
times, each tile with its own content: the tile menu gets "Add another". Each such tile
has an `id` in `jantar.toml`, and the plugin gets it as the last argument of every call
for that tile: `view("desktop", id)`, `click(button, id)`, `edited(text, id)`,
`menu(key, id)` and `removed(id)` (the panel and a tile without an id get `nil`).

A tile's view can also have:

- `body`: longer text (at most 4000 characters), wrapped to the tile's width;
- `editable = true`: a left click lets you edit `body` right on the tile. Escape or a
  click elsewhere ends the editing, and the plugin gets `edited(text, id)`. While you
  write, `lines` are hidden, so they can hold a hint for an empty tile;
- `title = false`: a tile without its heading, only its content (a note);
- `background`: the tile's color, such as `"#f6e27a"`; the text then becomes dark or
  light, whichever reads better;
- `menu`: extra entries in the tile's right-click menu, `{ { "key", "Label" }, … }`
  (at most 12); picking one calls `menu(key, id)`.

`removed(id)` comes when you remove the tile through its menu, so the plugin can forget
that tile's data. Editing `jantar.toml` by hand never calls it.

## A command's output, without Lua

A `[plugins.<name>]` section with a `command` key works as a plugin, even without a
script. The widget shows the first line of the command's output.

```toml
[panel]
widgets = ["launcher", "tasklist", "updates", "clock"]

[plugins.updates]
command = "apt list --upgradable 2>/dev/null | grep -c upgradable"
interval = 3600              # seconds between runs; 0 = once
click = "x-terminal-emulator -e sudo apt upgrade"   # optional, on a left click
icon = "software-update-available"                   # optional, theme icon or path
```

The command runs through `sh -c`. It is stopped after 10 s or 64 KiB of output.

## Writing a plugin

Save the script as `~/.local/share/jantar/plugins/<name>.lua`. System-wide plugins go in
`/usr/share/jantar/plugins/` or `/usr/local/share/jantar/plugins/`.

- A name uses only letters, digits, `-` and `_`.
- A built-in widget with the same name always wins.
- Jantar reloads a plugin when its file or its settings change. While its service runs
  (`jantar.service`), a changed file alone waits until the service ends.

A plugin can also be a folder, `<name>/plugin.lua`, with a `plugin.toml` next to it that
describes it and gives its settings' defaults (the folder form wins over `<name>.lua`):

```toml
version = "1.0"
title = { en = "Weather", pl = "Pogoda" }
description = { en = "Temperature from open-meteo.com", pl = "Temperatura z open-meteo.com" }
places = ["panel", "desktop"]   # also "screensaver", "amber"
category = "information"   # where the settings and the website list it

[[settings]]
key = "city"
type = "string"          # string, int, float, bool or choice
default = "Warszawa"
label = { en = "City", pl = "Miasto" }
```

`init` then gets the defaults with your `[plugins.<name>]` values over them.

`category` groups the plugin in the lists of the settings' Plugins page and of the website:
`remote` (access from afar, always first), `system` (the computer itself), `information`
(weather, rates, calendars), `tools`, `media`, `fun` (to look at), and for amber `images` and
`documents`. Without one, or with a name Jantar does not know,
the plugin is listed under Other. The lists are split in two as well: plugins for the panel
and the desktop, and plugins for amber, by `places`.

The script returns a table of functions. All of them are optional:

```lua
local p = {}
local count = 0

-- Once, with the [plugins.<name>] table (empty when there is none).
function p.init(cfg)
  count = cfg.start or 0
end

-- What the widget shows. It is called after every other function, with where it is
-- shown: "panel", or "desktop" for a tile. It returns a table, a string, or nil to
-- hide the widget (a tile then shows a dash).
function p.view(place)
  if place == "desktop" then
    return { text = tostring(count), title = "Clicks", lines = { "since login" } }
  end
  return { text = "clicks: " .. count, icon = "input-mouse", dim = count == 0 }
end

-- A click: "left" or "middle". The right button opens the panel menu.
function p.click(button)
  count = count + 1
end

-- The wall clock jumped (resume from sleep, time set).
function p.time_changed() end

return p
```

### What the shell provides

| Function | What it does |
|---|---|
| `jantar.timer(seconds, fn)` | calls `fn` once after `seconds` (at least 0.1); call it again from `fn` to repeat |
| `jantar.run(command, fn)` | runs `sh -c command` in the background, then calls `fn(output, exit_code)` |
| `jantar.spawn(command)` | starts a program (`sh -c`), without waiting for it; `false` when over the limit |
| `jantar.service(command, fn)` | runs one long-lived program (`sh -c`; `exec` it), such as a server; `true` when it started. `fn(exit_code)` is called when it ends by itself. It is killed when the plugin is removed, its settings change or it is turned off and when the shell ends; not in amber |
| `jantar.service_stop(again)` | kills that program at once; `true` when it was running. With `again` = `true` the plugin says it will start it again by itself: until it does, or stops it without `again`, new files of the plugin wait |
| `jantar.read(path)` | the file's text (at most 64 KiB), or `nil, error`; meant for `/proc` and `/sys` |
| `jantar.read_bytes(path, offset, length)` | `length` bytes (1 to 65536) of a file from `offset`, as a binary string (fewer at its end), or `nil, error`; for headers of pictures and other binary files |
| `jantar.log(...)`, `print(...)` | a line in the shell's log, `~/.local/state/jantar/jantar-shell.log` |
| `jantar.fetch(url, fn)` | downloads an `https://` address (curl, at most 256 KiB, 15 s), then calls `fn(body)` or `fn(nil, error)`; counts as a running command |
| `jantar.json(text)` | the JSON text as Lua tables (`null` is `nil`), or `nil, error` |
| `jantar.list(dir)` | the sorted names in a directory (at most 1024), or `nil, error` |
| `jantar.save(name, text)` | writes the plugin's own data file (at most 64 KiB) atomically; `true`, or `nil, error` |
| `jantar.load(name)` | the text of the plugin's data file; `nil` when there is none, or `nil, error` |
| `jantar.delete(name)` | removes the plugin's data file; `true` when there was one |
| `jantar.lang()` | the interface language: `"pl"`, `"en"`, `"de"`, `"es"`, `"lt"`, `"lv"`, `"et"`, `"nb"` or `"fr"` |

Besides `text`, `icon` and `dim`, a view table can have `value` (a level from 0 to 1,
drawn as a small bar) and `graph` (recent values from 0 to 1, oldest first, at most 120,
drawn as a small chart). The bundled `cpu` plugin shows one with `graph = true`.

#### Boards of cells: animations for the screensaver

A plugin can draw a picture of colored cells (since Jantar 0.16). With `"screensaver"` in its
`places` it can be the screensaver's animation (`[screensaver] animation = "<name>"`, or the
switch on the Plugins page); on the desktop the board fills its tile. The plugin says how
fine the board is and what each cell is; Jantar draws it and enlarges it to the monitor.

```lua
local p = { rows = 54 }        -- cells along the shorter side of the monitor, 20 to 180
local n = 0
local function run() jantar.timer(0.2, function() n = n + 1; run() end) end
function p.init() run() end

-- `board` is there only where a board fits: its width and height in cells, and on the
-- screensaver `mask`, one byte per cell, "1" where a panel (the clock's digits) covers it.
function p.view(place, id, board)
  if not board then return nil end
  local out = {}
  for i = 1, board.width * board.height do out[i] = (i + n) % 7 == 0 and "a" or "." end
  return { cells = {
    width = board.width, height = board.height,
    data = table.concat(out),                    -- one byte per cell, row by row
    colors = { a = "#f2b25c", b = "accent80" },  -- "#rrggbb[aa]" or the theme's accent (with
  } }                                            -- an opacity); a byte without a color is clear
end
return p
```

`gap = true` in `cells` draws rounded cells apart from each other. A board has at most 40000
cells. On the screensaver a plugin runs only while it is shown, a copy of its own for each
monitor, and cannot start programs with `jantar.spawn`; cells close to a panel's text are
drawn fainter, unless `cells` has `shade = false` (for a picture that fills the board). Set a timer only as often as the
picture needs it, and change few cells at a time: without a graphics card the compositor
blends every changed part anew, which costs far more than the plugin itself.

Data files live in `~/.local/share/jantar/plugin-data/<plugin>/`, outside `jantar.toml`:
they are what the user wrote or collected, not settings. A name has 1 to 64 letters,
digits, `.`, `-` or `_` and does not start with a dot; a plugin can keep at most 1000
files.

Lua's `string`, `table`, `math` and `utf8` libraries are available. From `os`, only
`os.date`, `os.time`, `os.clock` and `os.difftime` are.

### Limits

Every plugin runs in a thread of its own: the panel never waits for a plugin, and a
plugin that hangs stops only itself. Jantar also enforces these rules:

- **No direct system access.** There is no `io`, `require`, `load`, `debug`, or
  `os.execute`. Files are read only through `jantar.read`, and programs start only
  through `jantar.run`, `jantar.spawn` and `jantar.service`. A plugin writes only its own data files,
  through `jantar.save`. A command never blocks the panel.
- **Time:** each call into a plugin gets about 5 million Lua instructions, a few
  milliseconds of work. An endless loop is stopped there, and `pcall` cannot catch that
  error. One call to a string function with a pathological pattern is not counted in
  instructions: it can keep the plugin's own thread busy, but not the panel.
- **Memory:** each plugin gets 8 MiB. Like the time limit, `pcall` cannot catch this error.
- **Turning a plugin off:** a plugin that goes over a limit, or fails 5 times in a row,
  is turned off. Its widget shows `!` and the reason is written to the log. Saving the
  file again reloads it.
- **Pending work:** at most 32 timers and 4 running commands per plugin. At most 5
  programs start through `jantar.spawn` in 10 seconds; it returns `false` for the ones
  it drops.
- **Services:** one per plugin, never outliving it (`jantar.service`).
- **Files:** `jantar.read` reads regular files only, not pipes or devices.

These limits protect the panel's responsiveness. They are not a security boundary
against a hostile script: `jantar.run` and `jantar.spawn` can run any command as your
user. Install plugins only from sources you trust, as with any program.

## Plugins for amber

A plugin can add **columns** to amber's panels (like the content plugins of Total
Commander: a picture's dimensions, the date a photo was taken), show files its own
way in amber's **viewer** (F3: Markdown with headings, JSON indented) and add
**details** under the sidebar's (a song's artist and album, a PDF's pages, a photo's
camera). Its `plugin.toml` says so:

```toml
version = "1.0.0"
title = { en = "Image information", pl = "Informacje o obrazach" }
places = ["amber"]
category = "images"
match = ["image/*", "*.png", "*.jpg"]   # MIME types or name masks; none: every file
preview = true                          # it has a view for the viewer
details = true                          # it adds lines to the sidebar's details

[[columns]]
id = "size"                             # letters, digits, '-' and '_'
title = { en = "Dimensions", pl = "Wymiary" }
width = 11                              # characters, 1 to 40 (default 10)
```

and `plugin.lua` answers amber:

```lua
local p = {}

-- A column's text for one file: a string or a number, or nil for an empty cell.
-- info = { name = "a.png", size = 1234, mtime = 1700000000, mime = "image/png" }
function p.column(id, path, info)
  local head = jantar.read_bytes(path, 0, 24)
  if id == "size" and head and head:sub(2, 4) == "PNG" then
    local w, h = string.unpack(">I4I4", head, 17)
    return w .. "×" .. h
  end
end

-- The viewer: nil leaves the file to amber, otherwise the lines to show.
function p.preview(path, info)
  return {
    { text = info.name, style = "head" },   -- in the accent colour, a rule under it
    "Plain text is wrapped to the window.",
    { text = "code, not wrapped", style = "code" },
    { text = info.size .. " bytes", style = "muted" },
  }
end

-- The sidebar's details of the file under the cursor: { what, text } pairs, or nil.
-- `more` (Jantar 0.15) adds lines later, e.g. when a command has ended.
function p.details(path, info, more)
  jantar.run("wc -l < '" .. path:gsub("'", "'\\''") .. "'", function(out, code)
    if code == 0 then more({ { "Lines", out:match("%d+") } }) end
  end)
  return { { "Dimensions", "1920 × 1080" }, { "Camera", "Canon EOS R6" } }
end

return p
```

- **Columns** are off until chosen: in amber under *View > Columns…*, or on the *Amber*
  page of the settings (also the switches on the *Plugins* page). They are kept in
  `[amber] columns = ["<plugin>.<column>"]`. A column stands between the name and the
  size; when the window is narrow, the last columns give way to the name. Dragging the
  line before a column's head changes its width (kept in `[amber.widths]`, in
  characters, over the plugin's `width`); a double click on the line gives it back.
- amber asks a plugin only for the files on the screen that match `match`, once for
  each file and its modification time; folders and files inside archives get none. A
  cell is one line of at most 80 characters.
- **Sorting:** a click on a column's head sorts the panel by it, a second click the other
  way round. Numbers in the texts are compared as numbers (`726×466` before `4000×1844`),
  files without a text come last, folders stay first by name. A panel sorted by a
  column asks the plugin for all its files (up to 5000, 500 on a server), not only those on the screen;
  when the column is hidden, the panel goes back to sorting by name.
- **The viewer** asks the first plugin with `preview = true` whose `match` fits. `preview`
  returns a string or a list of lines: strings and `{ text = …, style = … }` tables with
  the styles `head`, `muted` and `code` (anything else is plain text); at most 20000
  lines. Tab switches between the plugin's view and the file as it is.
- **Details** (Jantar 0.14.1): the sidebar's box at the bottom, about the file under the
  active panel's cursor, gets the lines of every plugin with `details = true` whose
  `match` fits, under amber's own (type, size, permissions…), in the plugins' order.
  `details` returns `{ what, text }` pairs (at most 30; a pair with an empty text is
  left out), in the interface language (`jantar.lang()`). amber asks once for each file
  and its modification time, and only for files on disk (not folders, not files inside
  archives); the answer comes a moment later. When the window is too short, the last
  lines are left out.
- **Later details** (Jantar 0.15): `details` gets a third argument, `more`. Calling
  `more({ { what, text }, … })` adds lines under the ones `details` returned, for that
  file only, e.g. from the function `jantar.run` calls when a command has ended; it may
  be called more than once (at most 30 lines in all). Lines given for a file amber has
  since forgotten are dropped.
- **Unpacking** (amber only, Jantar 0.15): `jantar.unpack(data, format [, limit])`
  unpacks a binary string from `"xz"`, `"zstd"` or `"brotli"` and returns the result, at
  most `limit` bytes (1 MiB by default, 4 MiB at most); a stream that was cut short gives
  what came before the cut, and nothing gives `nil, error`. It runs outside the
  instruction budget, so a plugin can read a `.deb`'s `control.tar.xz` or a WOFF2 font's
  tables.
- amber starts a plugin only when one of its columns is shown, when F3 first opens
  one of its files, or when its details are first wanted: without plugins for amber, amber runs no Lua at all. The functions,
  libraries and limits are the shell's (above); a plugin over a limit is turned off,
  amber goes on without its column or view and writes why in its log.
- Each running plugin takes about 1 MB of memory (measured with `image-info` and
  `markdown`).

The catalog has `image-info` (dimensions and the date taken; in the details also the
camera, lens, exposure and GPS place), `music-info` (a song's tags, length and sound),
`pdf-info` (title, author, pages, page size, program), `video-info` (resolution, length,
codecs, sound tracks, subtitles), `office-info` (documents), `ebook-info`, `archive-info`
(files and sizes without unpacking), `package-info` (DEB, RPM, AppImage), `elf-info`
(programs and libraries), `cert-info` (certificates and when they expire), `text-info`
(lines, words, encoding), `git-info` (the repository, branch and last commit of any file
in one), `font-info`, `disk-image-info` (ISO, partitions, file systems, qcow2), `markdown`
and `json`.

