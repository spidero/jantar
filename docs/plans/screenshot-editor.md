# Plan: a Flameshot-style screenshot editor in jantar-shell

Status: proposal. Nothing here is implemented yet.

## Goal

Pressing **Print** freezes every monitor. A selection can be drawn right away, with no extra step. Once the
area is chosen, it can be resized and moved, marked up (arrows, boxes, text, pixelate to redact) and then
**copied** or **saved**, with toolbar buttons or keys. No settings or configuration window opens during a
capture. Two or more monitors are a first-class case, not an afterthought. Mixed scales, offsets,
different sizes and rotated monitors must all work.

## Where we start from

`crates/jantar-shell/src/screenshot.rs` today:

- **Print** (`screenshot`) runs grim on the whole layout at once.
- **Shift+Print** (`screenshot-area`) puts a dimmed, *live* layer-shell overlay (`Layer::Overlay`, exclusive
  keyboard) on every monitor. A drag picks an area, a click picks one monitor, and Esc cancels. 150 ms
  later, grim takes that area.
- The result goes to `$XDG_PICTURES_DIR/<Screenshots>/Screenshot_<date>_<time>.png`, it is copied to the
  clipboard with `wl-copy`, and a notification shows a thumbnail.
- Shortcuts come from `jantar-config` (`("screenshot", "Print")`, `("screenshot-area", "S-Print")`), are
  edited in jantar-settings' Shortcuts page, and are bound in labwc as `jantar-shell msg …`.

Multi-monitor weaknesses to fix along the way:

1. **Scale is rounded up.** `scale120.div_ceil(120)` with `BufferScale` means a 1.5× monitor is drawn at 2×
   and scaled down by the compositor, which blurs and wastes memory. The shell already has `scale::SurfaceScale`
   (fractional scale + viewporter), and the overlay should use it like the wallpaper does.
2. **The overlay shows the live screen, not a frozen one.** Video or a clock changes under the selection,
   and the overlay's own fade-out has to be waited out (`SHOT_DELAY`).
3. **grim decides the output resolution when an area spans monitors with different scales.** We don't
   control it, and its result is not checked in tests.
4. **No tests with two monitors** of different scale or position. `run-nested.sh --headless --outputs N`
   already exists.

## What the user sees

### 1. Print pressed

- All open shell popups close (menus, calendar, run dialog), as `take_screenshot` does today.
- Each monitor's current image is grabbed and shown full-screen and **frozen**, dimmed (default 40%
  black, configurable).
- The pointer becomes a crosshair (`wp_cursor_shape`: `Crosshair`).
- A short hint sits in the middle of the monitor **under the pointer**, and only there: "Drag to select ·
  click for this monitor · Enter for all · Esc to cancel". It fades once the pointer moves.
- The settings application is not involved. Nothing but the overlay appears.

### 2. Selecting

- **Drag** anywhere to draw the area, starting on any monitor and ending on any other. While dragging, the
  area is clear and undimmed. Its border is in the accent color, and a `W × H` label (in output pixels, see
  [Export resolution](#export-resolution)) follows it.
- **A click without dragging** selects the whole monitor under the pointer. It becomes a normal, editable
  selection, and nothing is taken yet. That is a change from today.
- **A magnifier** (loupe, about 120 px, 8× zoom with a pixel grid and the pointer's coordinates) follows
  the pointer while selecting or resizing. It is drawn from the frozen pixels at the monitor's native
  resolution. It moves to the other side of the pointer near a screen edge, and it never straddles two
  monitors. Shift toggles it on and off.
- **Snapping:** a drag edge within 8 logical px of a monitor edge snaps to it, so "exactly this monitor"
  or "exactly these two" is easy. Alt while dragging turns snapping off.

### 3. Adjusting

As in Flameshot (see the reference screenshot of Flameshot 12):

- **Eight handles**, one at each corner and one in the middle of each edge, drawn as small accent-colored
  dots. **Dragging a handle resizes**, and the cursor shows the matching resize shape (`NwResize`, `NResize`,
  …). **Dragging inside** the area moves it (`Move` / `Grabbing` cursor).
- **Shift + drag a handle** resizes symmetrically around the center. **Ctrl + drag a handle** keeps the
  aspect ratio.
- **Arrows** move the area 1 px, **Shift+arrows** resize 1 px, and **Ctrl+Shift+arrows** resize
  symmetrically 2 px. Alt makes any of these 10 px.
- Dragging outside the area (with the Selection tool) starts a new one. **Ctrl+Backspace** clears it.
- A handle dragged past the opposite one flips the area instead of collapsing it.
- The area is clamped to the bounding box of all monitors. See [Gaps](#gaps-between-monitors) for space
  not covered by any monitor.

### 4. Marking up

Two toolbars appear once there is an area. Their layout is in [Toolbar placement](#toolbar-placement).

**Tools** (bottom bar). Each has a button and a key:

| Key | Tool | Notes |
|---|---|---|
| S | Selection | the default: adjust the area |
| P | Pencil | freehand |
| D | Line | Ctrl: 0/45/90° |
| A | Arrow | Ctrl: 0/45/90° |
| R | Rectangle | outline; Ctrl: square |
| F | Filled rectangle | Ctrl: square |
| C | Ellipse | Ctrl: circle |
| M | Marker | translucent highlighter, Ctrl: straight |
| T | Text | Ctrl+Enter or a click outside commits, Esc drops it |
| N | Counter | numbered circles 1, 2, 3… |
| **B** | **Pixelate** | **redaction**: drag a rectangle; mosaic block size follows the thickness |
| U | Blur | a softer redaction; the toolbar notes that pixelate is the one to trust |

- **Undo:** Ctrl+Z. **Redo:** Ctrl+Shift+Z or Ctrl+Y.
- **Thickness:** the mouse wheel changes it, with a small "8 px" bubble near the pointer.
- **Color:** a right-click opens a small color wheel at the pointer, with eight presets and the accent color.
- A drawn shape can be selected with the Selection tool, then moved, or deleted with Delete.
- **Annotations may extend beyond the area** but are clipped to it in the result, the same as Flameshot.

**Redaction must really remove information.** Pixelate replaces each block by its average color in the
*exported* image. It is computed from the frozen pixels at export resolution, not from a downscaled
preview, and with a block size of at least 8 output px. Blur uses a large radius and is labelled as weaker.
Both are applied before encoding, so no original pixels end up in the PNG.

### 5. Finishing

**Actions** (side bar). Each has a button and a key:

| Key | Action |
|---|---|
| Ctrl+C | **Copy** to the clipboard and close |
| Ctrl+S | **Save** to the Screenshots folder and close (no dialog, as today) |
| Enter | **Save and copy**, the same as the current Print behavior; with no area, all monitors |
| Ctrl+Shift+S | Save as…: file chooser through the desktop portal (phase 3) |
| Ctrl+O | Open with: the default image app (phase 3) |
| Ctrl+P | Pin: a small always-on-top window with the picture (phase 3, optional) |
| Esc, Ctrl+Q | Cancel |

- After Copy or Save, the existing notification appears with its thumbnail and "Show in folder". After a
  copy alone, it says "Copied to the clipboard", and clicking it saves nothing.
- The buttons have tooltips that show the key.

### Keys while not in the overlay

Defaults change, but bindings stay user-editable:

| Key | Action id | What it does |
|---|---|---|
| Print | `screenshot-area` | the new editor |
| Shift+Print | `screenshot` | the whole layout at once, no overlay (today's Print) |
| Ctrl+Print | `screenshot-monitor` (new) | the monitor under the pointer at once |

Users who changed these bindings keep their own. The swap of Print and Shift+Print goes in the release
notes. The Shortcuts page names become "Screenshot (choose and edit)", "Screenshot of all screens" and
"Screenshot of this screen".

## Two monitors and more: first-class rules

Everything is modelled in **layout logical coordinates**, the same space `wl_output`'s logical position
and size use and the one jantar-displays edits. Each monitor contributes a *frame*: its frozen pixels with
their own scale and transform.

### Capturing

- Grab each output **in parallel** with `zwlr_screencopy_manager_v1.capture_output(overlay_cursor = 0,
  output)`. It comes from `wayland-protocols-wlr`, which is already a workspace dependency. When labwc
  offers `ext_image_copy_capture_v1` + `ext_output_image_capture_source_manager_v1`, prefer those: they
  are the newer standard and avoid a copy for damage. Fall back to grim per output (`grim -o NAME -`) only
  if neither protocol is there, and log it.
- The overlay surfaces are created **only after all frames have arrived**, so they cannot end up in the
  picture. Budget: under 80 ms from the key to the frozen image on two 4K monitors. Measure it with
  `tools/metrics.sh`.
- Each frame keeps the screencopy `flags` (`y_invert`) and the output's `transform` (90/180/270, flipped).
  The frame is turned upright once, on arrival. A rotated portrait monitor beside a landscape one must
  look right.
- The buffer format comes from what the compositor offers (XRGB/ARGB 8888, or 2101010 on 10-bit
  outputs), converted to premultiplied RGBA in a worker thread.

### Drawing the overlay

- **One layer surface per monitor**, anchored to all edges, with `exclusive_zone(-1)` and the exclusive
  keyboard, as today.
- Each surface uses **`SurfaceScale`**: fractional scale + viewporter when available, otherwise integer
  `buffer_scale`. The frozen frame is shown 1:1 at device pixels, so text in the screenshot stays sharp on
  a 1.25× or 1.5× monitor, and a 1× monitor beside it is not upscaled.
- Annotations, handles, labels and toolbars are drawn per surface from the shared logical-space model,
  at that monitor's own scale. A line crossing the seam continues exactly. The two halves meet at the same
  logical point even when one side is 1× and the other 2×.
- Only the changed rectangles are redrawn: the old and new area outlines, the moved magnifier, the stroke
  in progress. Each monitor keeps its dimmed frame as a cached layer. Redraws follow `wl_surface.frame`
  callbacks instead of the fixed 16 ms timer, so a 144 Hz monitor beside a 60 Hz one is smooth on both.

### Input across the seam

- A drag that starts on monitor A keeps the pointer's implicit grab on A's surface, with coordinates
  outside its bounds (wlroots does this). Positions are converted with A's origin, so the drag continues
  correctly over B. This is how `Select::pointer` already works, and it gets a test.
- When the pointer *enters* B without a button held, B's surface gets the events. Hover state (cursor
  shape, magnifier) moves to B, and A's magnifier is erased.
- Keyboard focus goes to one surface, but key handling is global and does not depend on which one.
- Cursor shapes are set per surface on enter, so the right cursor shows on both monitors.

### Gaps between monitors

Monitors of different sizes leave parts of the bounding box that no monitor covers, for example below a
1080 px monitor beside a 1440 px one.

- **On screen**, nothing is drawn there, since it isn't visible.
- **In the file**, uncovered pixels are **transparent** (PNG with alpha), the same as grim. A config
  option `fill_gaps = "transparent" | "black"` exists, defaulting to transparent.
- The size label shows the bounding size. A small note, "includes empty space", appears when the area
  covers a gap.

### Export resolution

An area spanning a 1× and a 2× monitor has no single native pixel size.

- **Default: the highest scale among the monitors the area touches** (grim's choice). The 1× part is
  upscaled with a filter chosen for screenshots: nearest neighbour for integer ratios, otherwise
  Catmull-Rom. Nothing is lost on the sharp monitor.
- Option `scale = "highest" | "lowest" | "1"`.
- An area entirely on one monitor always uses that monitor's frame 1:1, at its exact device pixels.
- The `W × H` label shows these output pixels, so what is shown is what is saved.

### Toolbar placement

Rules, checked in order:

1. Pick the monitor that holds the largest part of the area. The toolbars live there and never cross a
   seam or leave a screen.
2. The tool bar goes under the area, centered on its visible part on that monitor. If there is no room,
   it goes above, and if there is still no room, inside the area along its bottom edge.
3. The action bar goes to the right of the area, then the left, then inside along the right edge.
4. If the bar is wider than the space, it wraps into two rows.
5. When the area is moved or resized so that another monitor now holds most of it, the toolbars move
   there after the drag ends, not during it, so they do not jump about.

The panel's position does not matter. The overlay covers it, and the toolbars may overlap where the panel
was.

### Monitors changing during a capture

- When an output is added, removed, or changes mode, scale or position, the capture is **cancelled**,
  with a short notification: "The screens changed; screenshot cancelled". The frozen frames no longer
  match the layout. This matches what `output_destroyed` does today.
- The night light: screencopy returns pixels *before* gamma (wlroots applies gamma on scan-out), so the
  picture is not tinted. A test checks this with night light on.
- Screensaver or lock: Print does nothing while the screensaver or the locker is shown.

## Settings, without a window during capture

New `[screenshot]` section in `jantar.toml`, with schema, validation and `jantar-shell check` support:

```toml
[screenshot]
dim = 40               # % darkening outside the area
scale = "highest"      # "highest" | "lowest" | "1"
fill_gaps = "transparent"
magnifier = true
snap = true
after = "save-and-copy" # what Enter does: "save-and-copy" | "copy" | "save"
tools = ["selection", "pencil", "line", "arrow", "rectangle", "filled", "ellipse", "marker",
         "text", "counter", "pixelate", "blur"]   # which buttons show, and in what order
color = "#e01b24"
thickness = 4
```

These settings appear on a **Screenshots page in jantar-settings**, opened only from the settings app
itself, never from the capture overlay. The last tool, color and thickness used are remembered in
`$XDG_STATE_HOME/jantar/screenshot.toml`, not in the user's config file.

## Code layout

`screenshot.rs` becomes `crates/jantar-shell/src/screenshot/`:

| File | Purpose | Wayland? |
|---|---|---|
| `mod.rs` | the capture session's state machine (Grabbing → Selecting → Editing → Exporting) and the calls from `shell.rs` | yes |
| `grab.rs` | screencopy / ext-image-copy per output, transforms, format conversion → `Frame { origin, logical, scale120, pixels }` | yes |
| `geom.rs` | layout space: rects, handle hit-testing, resize/move/flip/aspect/symmetric, snapping, clamping, gap detection, toolbar placement | **no**, fully unit-tested |
| `model.rs` | shapes, the selection of a shape, the undo/redo stack | no |
| `paint.rs` | drawing shapes, pixelate and blur onto a pixmap through a logical→pixel transform (the same code for screen and export) | no |
| `overlay.rs` | the layer surface per monitor, `SurfaceScale`, damage, cached dim layer, cursor shapes | yes |
| `toolbar.rs` | buttons, icons (from the icon theme, with bundled fallbacks), tooltips, the hit map | no |
| `export.rs` | composing frames + shapes at the export scale, gaps, PNG encode, save (existing `reserve`), clipboard (existing `wl-copy`), thumbnail | no |

`shell.rs` keeps only routing: pointer, key and axis events go to the session when it owns the surface,
and the session's outcome goes to `screenshot_taken`.

Bindings: add `screenshot-monitor` to `ipc.rs`, `labwc.rs`, the defaults in `schema.rs` and the Shortcuts
page, and swap the Print and Shift+Print defaults.

Translations: new `Msg` entries in `jantar-shell/src/tr.rs` and `jantar-settings/src/tr.rs` for all eight
languages.

## Phases

Each phase can be merged on its own.

1. **Frozen, multi-monitor-correct selection.** Includes `grab.rs`, `geom.rs`, the `overlay.rs` rewrite with
   `SurfaceScale`, handles, move/resize, arrows, magnifier, snapping, `export.rs` with the scale and gap
   rules, Ctrl+C / Ctrl+S / Enter / Esc, the new default keys and `screenshot-monitor`. The existing full
   capture (Shift+Print) switches from grim to `grab.rs` + `export.rs`, and grim becomes a fallback only.
2. **Mark-up.** Includes `model.rs`, `paint.rs`, `toolbar.rs`, all tools including pixelate and blur,
   undo/redo, color wheel, thickness, toolbar placement across monitors.
3. **Extras.** Save as… (portal), Open with, Pin, the settings page, remembered tool state.

## Tests

**Unit** (`geom.rs`, `model.rs`, `paint.rs`, `export.rs`, without Wayland):

- Handle hit areas, resize from each of the 8 handles with and without Shift and Ctrl, and flipping past
  the opposite edge.
- Clamping to the layout's bounding box with monitors at negative positions.
- Snapping to monitor edges.
- Toolbar placement on side-by-side layouts (L/R), stacked layouts (top/bottom), mixed sizes, an area that
  fills a monitor, and an area mostly on the smaller monitor.
- Export of an area spanning a 1× and a 2× monitor: output size, the seam at the right pixel column, gaps
  transparent.
- Pixelate: no source pixel survives, and every block is uniform.
- A 90°-rotated frame put upright.

**Scenarios** (`tools/scenarios/screenshot-editor.sh`, headless labwc with `--outputs 2`, driven by
`jantar-testinput`):

- Two monitors with solid wallpapers of different colors (red left, blue right).
- Drag across the seam, then Ctrl+C. The clipboard PNG's left part is red and its right part blue, with
  the boundary at the expected column.
- The same with monitor 2 at scale 1.5 and then 2 (set through `jantar-shell msg` / jantar-displays). The
  PNG size follows the "highest" rule.
- Monitor 2 offset down by 200 px. The area covering the gap has transparent pixels there.
- Monitor 2 rotated 90°. The PNG content is upright.
- Click on monitor 2, then Enter. The file is exactly monitor 2.
- Print, wait for the frozen image, change the wallpaper color, then Enter. The file has the old color,
  which shows the frame was frozen.
- Pixelate over a text-like checkerboard. The saved pixels in that rectangle are block-uniform.
- Remove an output during the capture. It is cancelled and the shell is still alive.
- Esc leaves no overlay surface and no file.
- The existing `screenshot.sh` is updated for the new defaults and keeps passing.

**Manual** (release checklist): a laptop at 1.25× with an external 1× monitor, a 4K at 2× with a 1080p at
1×, and a portrait monitor.

## Open questions

1. **Swapping Print and Shift+Print defaults.** The proposal makes Print open the editor, as Flameshot
   users expect. The alternative is to keep Print as "whole screen" and only upgrade Shift+Print.
2. **Should Enter save *and* copy,** as Jantar does today, or only copy, as Flameshot does?
3. **Pin** (a floating picture window) needs a small xdg-toplevel in jantar-shell. Is it worth it in phase 3?
4. **Blur** gives a false sense of safety for text. One option is to ship pixelate only, and add a solid
   black "redact box" instead of blur.
