# jantar-term

![jantar-term: a translucent window with two tabs over the desktop](screenshots/terminal.png)

A terminal with tabs, a translucent background and a drop-down (quake) mode toggled with F12.

jantar-term starts with the session as a minimized window (`[term] autostart`), so new windows and the
drop-down terminal open at once. All windows and tabs share that one process: about 16 MB of memory for
a window, 22 MB with three tabs and a second window, no CPU use while idle.

## Keys

| Keys | |
|---|---|
| F12 | drop-down terminal: show / hide (`jantar-term --toggle`); another key on the settings' Keyboard shortcuts page |
| Ctrl+Shift+T / W / N | new tab (in the current tab's directory) / close tab / new window |
| Shift+← / →, Ctrl+PageUp / PageDown, Ctrl+Tab / Ctrl+Shift+Tab | previous / next tab |
| Ctrl+Shift+← / →, Ctrl+Shift+PageUp / PageDown | move the tab left / right |
| double click on a tab | rename it (Enter keeps, Esc cancels; an empty name follows the program's title again) |
| Ctrl+Shift+C / V, Shift+Insert | copy / paste; selecting copies, the middle button pastes |
| Shift+PageUp / PageDown / Home / End | scroll the history |
| Ctrl+plus / minus / 0 | font size |

Tabs can be dragged and closed with the middle button. The wheel over the tab bar goes through them. A window shows its tab bar with **+** for a new tab with one tab too (`[term] tab_bar_always`, the settings' Terminal page; off: from two tabs on). The drop-down terminal has its tab bar at the bottom, always shown.

## Command line

```
jantar-term -e COMMAND     # run a command instead of the shell
jantar-term --tab          # a new tab in the focused window
jantar-term --standalone   # a process of its own
```

## Settings

`[term]` and `[term.quake]` in `jantar.toml`, or the Terminal page of the settings; changes apply at once.
The color schemes range from the desktop's own to green / amber phosphor and an 8-bit home computer, plus
Solarized (dark and light), Gruvbox Dark, Nord and Dracula; choose one from the list in the settings. **New
scheme** makes a copy of the chosen one that you can rename and recolor (text, background, cursor and the 16
colors, as `#rrggbb`). Your schemes are kept in `jantar.toml`, in `[term.schemes.<id>]`, so they move with
the file; `[term] colors = "<id>"` chooses one.

![jantar-term's drop-down terminal (F12) over the desktop and a terminal window, with two tabs](screenshots/terminal-quake.png)

![Jantar settings: the Terminal page (start with the session, size, font, opacity, colors, drop-down terminal)](screenshots/settings-terminal.png)

## Compatibility

The terminal emulation comes from `alacritty_terminal`, and `TERM` is `xterm-256color`.
Checked with vttest 2.7 at 80×24: cursor movements, screen features (wrap, tabs, scrolling
regions, origin mode, attributes, save and restore cursor), the DEC line-drawing set, and
the VT102 insert and delete tests look as vttest says they should. The 132-column mode
(DECCOLM) is not supported, as in alacritty and foot, so vttest's 132-column screens come
out wrong. Run vttest in an 80-column window: in a wider one its borders do not line up.
