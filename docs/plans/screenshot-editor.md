# Screenshot editor: what was built, and what is left

Shift+Print (`screenshot-area`) now opens a Flameshot-style editor; Print (`screenshot`) is unchanged
(the whole screen, saved and copied). Code: `crates/jantar-shell/src/screenshot/`:

- `mod.rs`: grabbing, the editor (overlays, input, toolbars), the picture of an area, saving and copying.
- `geom.rs`: the selection's geometry in layout coordinates (handles, resizing, snapping, toolbar placement).
- `paint.rs`: marks, pixelate and blur, the toolbar icons. Tested without Wayland.

## Behaviour

- **Freeze first.** Every monitor is taken with `grim -o NAME` (in parallel, 60 ms after the key, so a closing
  popup is not in it); the overlays appear when all pictures are there.
- **Selecting.** Drag anywhere, across monitors; a click selects the monitor under it. Edges snap to monitor
  edges (Alt: off). The label shows the size in the saved picture's pixels.
- **Changing it.** Eight handles; a drag inside moves it. Shift+handle: around the center. Ctrl+handle: keep the
  aspect ratio. Arrows move 1 px (Alt: 10), Shift+arrows resize, Ctrl+Shift+arrows resize symmetrically by 2 px,
  Ctrl+A everything, Ctrl+Backspace clears.
- **Tools** (buttons and keys): Selection S, Pencil P, Line D, Arrow A, Rectangle R, Box X, Ellipse C, Marker M,
  Text T (Ctrl+Enter commits), Counter N, Pixelate B, Blur U. Wheel: thickness. Right click or the color
  button: colors. Ctrl+Z, Ctrl+Shift+Z / Ctrl+Y: undo, redo.
- **Finishing.** Enter: save and copy (as Print does). Ctrl+C: copy. Ctrl+S: save. Esc, Ctrl+Q or the X:
  cancel. With no selection these take all monitors.
- **Redaction** is applied to the saved pixels, never kept under the mark. Pixelate: blocks of at least
  8 px, on a grid fixed in the layout. Blur: blocks of at least 12 px with a small random shift of each block's
  color, then blurred, so it cannot be undone by guessing text and fonts.

## Monitors

- Each monitor's picture keeps its own scale; its overlay uses fractional scale and a viewport, so 1×, 1.25×
  and 2× monitors beside each other are each drawn sharp.
- A saved area across monitors has the highest scale among them; the part over empty space (between monitors
  of different sizes) is transparent.
- Toolbars sit on the monitor holding most of the selection, and appear when a drag ends.
- The editor ends (nothing saved) when a monitor is added, removed or changes its place or size.

## Tests

`tools/scenarios/screenshot.sh` (one monitor: drag, handle, Enter, click, Ctrl+C, Ctrl+S, pixelate, Esc) and
`tools/scenarios/screenshot-dual.sh` (1× and 1.5× monitors: the seam at the right pixel, the scale of the
picture, a monitor click, transparent gaps, ending on a monitor change). Unit tests in the three modules.

## Not done

- Pin, Open with, Save as…, upload; a settings page (the colors, tool set and dim are constants).
- Capture by screencopy instead of grim; the pictures take a moment on very large screens.
- A magnifier for exact pixels.
- Tooltips show keys only (no names, so no translations are needed).
