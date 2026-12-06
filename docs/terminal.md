# jantar-term

![jantar-term: a translucent window with three tabs, the active one showing a git log](screenshots/terminal.png)

A terminal with tabs, a translucent background and a drop-down (quake) mode toggled with F12.

jantar-term starts with the session as a minimized window (`[term] autostart`), so new windows and the
drop-down terminal open at once. All windows and tabs share that one process: about 16 MB of memory for
a window, 22 MB with three tabs and a second window, no CPU use while idle.

## Keys

| Keys | |
|---|---|
| F12 | drop-down terminal: show / hide (`jantar-term --toggle`) |
| Ctrl+Shift+T / W / N | new tab (in the current tab's directory) / close tab / new window |
| Ctrl+PageUp / PageDown, Ctrl+Tab | previous / next tab; with Shift+PageUp/PageDown: move the tab |
| Ctrl+Shift+C / V, Shift+Insert | copy / paste; selecting copies, the middle button pastes |
| Shift+PageUp / PageDown / Home / End | scroll the history |
| Ctrl+plus / minus / 0 | font size |

Tabs can be dragged and closed with the middle button. The wheel over the tab bar goes through them.

## Command line

```
jantar-term -e COMMAND     # run a command instead of the shell
jantar-term --tab          # a new tab in the focused window
jantar-term --standalone   # a process of its own
```

## Settings

`[term]` and `[term.quake]` in `jantar.toml`, or the Terminal page of the settings; changes apply at once.
The color schemes range from the desktop's own to green / amber phosphor and an 8-bit home computer.

![jantar-term's drop-down terminal (F12) over the desktop and a terminal window, with two tabs](screenshots/terminal-quake.png)

![Jantar settings: the Terminal page (start with the session, size, font, opacity, colors, drop-down terminal)](screenshots/settings-terminal.png)
