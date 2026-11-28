# Chonk

A fast, keyboard-first meme & quote-card editor. Rust + GPUI for the shell,
tiny-skia for rasterizing the canvas itself. Built to make captioned images
and quote cards without leaving the home row.

## Getting started

```sh
cargo run --release -p chonk-app            # empty meme to start
cargo run --release -p chonk-app photo.jpg  # open something specific
```

Release mode matters: debug builds are ~100× slower at rasterizing.

There is also a headless engine (`chonk-core`) with CLI tools:
`chonk-quote` (quote cards), `chonk-gif` (caption/effect a GIF), and
`chonk-sample` (composite a document to PNG).

## Opening & saving

| Action | How |
|---|---|
| Open file | drag onto the window, `Ctrl+O`, or command-line argument |
| Quick export | `E` PNG · `J` JPEG · `W` WebP · `G` GIF → `~/Pictures/Chonk/chonk-<time>.<ext>` |
| Save as… | `Ctrl+S` — choose path & format (by extension) |

Supported inputs: PNG, JPEG, WebP, GIF (animated), SVG, BMP.
GIF exports animate when the document contains an animated layer.

## Editing

| Action | Key |
|---|---|
| Toggle quote-card mode | `Q` |
| Add caption | `T` then **click where you want it** (`Esc` cancels) |
| Add speech bubble | `B` then click (`Esc` cancels); cycle speech/thought/shout in the properties panel |
| Aim bubble at a face | `A` with a bubble selected — tail points at the nearest detected face, body dodges it (`B` does this automatically once faces are known) |
| Label something (arrow + caption) | `V` then click the thing; drag the endpoint squares to re-aim (curved arrows get a third, dim Bezier handle) |
| Copy / paste layer | `Ctrl+C` / `Ctrl+V` (in-app clipboard) |
| Paste files/image/text | `Ctrl+V` with empty in-app clipboard |
| Edit selected caption | `Enter` (inserts line breaks while editing; finish with `Esc` or click away) |
| Caption font size | `+` / `_` (shift+`=` / shift+`-`) on the selected caption |
| Legibility fix (fill/stroke vs background) | `L` on a selected caption |
| Auto-place caption in clearest area | `P` |
| Resize canvas to selected layer | `C` (first image added also adopts the canvas size) |
| Resize caption box (text auto-fits inside) | drag the corner handles |
| Resize image | drag the corner handles (aspect locked) |
| Snap while moving | automatic: canvas edges/centers + other layers' edges/centers; guide lines show what you snapped to. Hold `Alt` mid-drag to move free |
| Stretch image (free aspect) | `Shift` + drag the corner handles |
| Impact mode (ALL CAPS, auto-size, outline, top band) | `I` |
| Move caret while editing | `←` / `→`, or click in the text |
| Paste text into a caption | `Ctrl+V` while editing (newlines kept) |
| Undo / redo **text** while editing | `Ctrl+Z` / `Ctrl+Y` (batched by typing burst; leaves the rest of the canvas alone) |
| Delete selected layer | `Del` / `Backspace` |
| Nudge selected layer | arrow keys (10 px) |
| Selected layer opacity | `]` up · `[` down (5% steps) |
| Selected layer blend mode | `,` prev · `.` next (16 modes) |
| Mark layer as template slot | `S` (or the `[ ]` tag in the panel) |
| Deep-fry selected image layer | `F` (walks mild → medium → heavy → ultra) |
| Undo / redo | `Ctrl+Z` · `Ctrl+Y` / `Ctrl+Shift+Z` |
| Toggle light/dark theme | `Ctrl+T` |
| Play / pause GIF | `Space` |
| Export quick | `E` `J` `W` `G` |

Click a layer to select it (cyan outline). Drag to move it — layers can't
escape the canvas; oversized ones slide but always keep the canvas covered.
An empty caption you backspaced away stays alive while you're editing it
(shown as a placeholder box) and is removed when you finish or click away.

### Selecting stacked layers

- Plain click selects the **topmost** layer under the cursor.
- `Alt+click` steps **down** through the layers at that point (wraps).
- `Tab` / `Shift+Tab` cycle selection through the whole stack.
- The layer panel (right side) always shows the full stack.

### Zoom & pan

- Scroll wheel zooms toward the cursor (0.1×–8×); zoom speed eases off at
  high magnification.
- Drag empty canvas to pan. `=` / `-` zoom at center, `0` resets.
- Zoomed-out canvases composite at display resolution automatically, so
  panning a 4K import at 20% stays smooth.

## Layer panel

Right side, topmost layer first:

- Click a row to select the layer.
- `◉` / `◎` toggle visibility.
- `▲` / `▼` reorder.
- A small bar shows each layer's opacity (`]`/`[` adjust the selected one).
- Blend mode short name (`.`/`,` cycle the selected one).
- `[slotname]` tag marks fillable template slots (`S` toggles).
- **EXTRACT PALETTE** pulls up to 8 dominant colors from the composite;
  click a swatch to recolor the selected caption to match the image.
- `✕` delete.

## Properties panel

Select a layer and the sidebar grows a **PROPERTIES** section under the
layer list. Every control is click-to-change and undoable (rapid clicks
coalesce into one undo step):

- **font** — cycle the five bundled families.
- **size** — effective point size (`+`/`-`; for bubbles this is the
  auto-fit cap).
- **fill** / **stroke** — cycle through nine preset colors (starts from
  the nearest match to the current one); stroke also gets a width stepper.
- **align** — left / center / right. **shadow** — on/off.
- **bubble** — cycle speech / thought / shout shape.
- **shape / width / color** — arrows: straight vs curved bow (the dim
  handle steers the curve), shaft
  width, and stroke color (opens the swatch picker).
- **scale** / **rot** — layer transform steppers.
- **blend** — the same 16 modes as `,`/`.`, but clickable.

Click any value with a `▾` (font, align, blend, bubble kind, fill/stroke
swatches) and a **PICK** section opens below: a search box plus the full
option list, filtered as you type. The current value is highlighted;
`Enter` picks the first match, `Esc` or a canvas click closes it. The
search box reuses the canvas input plumbing, so typing works the same
way as typing in a caption.

## Templates & batch filling

A `.chonk` file with slots is a template. Mark text/image slots with `S`,
save with `Ctrl+S`, share it like any file (a git repo of templates works
great — text-only templates are plain JSON and diff cleanly).

**Fill mode in the app**: open a template and the sidebar grows a
**TEMPLATE SLOTS** list at the top — no CLI needed.

- `[T]` text slot: click it and the caption jumps into editing on the
  canvas; type, paste, `Esc` when done.
- `[I]` image slot: click to pick a file, or drag an image straight onto
  the row. The photo **contain-fits** the slot's box — uniform scale,
  centered, never stretched — and the slot's position and style stay
  exactly as the template author set them. The box is a real stored
  size (captured when you mark the slot with `S`, updated when you drag
  the image's corner handles), so filling the same slot with a portrait
  and then a landscape fits both into the *same* frame. Want a
  different frame? Drag the corner handles. The frame is drawn as a
  **dashed outline** on the canvas so the target is always visible, and
  while a file drag is over the window every image-slot row dims to
  "drop here" (stage 1), and the row under the cursor lights up bright
  with "release to fill" (stage 2); the status bar names both drop
  targets. Everything clears the moment the drag leaves or lands.
- **EXPORT** fills the loop: one click writes the PNG to
  `~/Pictures/Chonk`.

Every fill is one undo step, and the slot list updates live.

Fill from the CLI:

```
chonk-fill template.chonk --list                       # show slots
chonk-fill template.chonk --set top="CHONK MODE" \
    --set avatar=face.png --out meme.png
```

Values that name an existing file fill image slots (scaled to the slot's
box); everything else fills text slots. Loop it over a folder or a CSV
for batch memes.

Fry and repost the whole composite from the CLI:

```
chonk-fill template.chonk --set top="CHONK MODE" \
    --fry heavy --watermark tiktok=@chonk_enjoyer --out fried.png
```

`--fry` runs genuine JPEG round-trips (downscale → compress → blow back
up) plus contrast/saturation blowout and noise — the real artifacts, not
an impression of them. `--watermark` styles a fake platform overlay:
tiktok, instagram, youtube, snapchat, reddit.

## Status bar

Feedback (exports, deep-fries, blend changes, errors) shows in a status
bar along the bottom of the window — never in the window title. With
nothing to report it shows a shortcut cheat sheet.

## Themes

Dark is the default; `Ctrl+T` toggles the light theme.

## Design notes

- The canvas engine (`chonk-core`) never touches GPUI — the same code runs
  headless in the CLI tools and tests.
- All rasterization, encoding, and file dialogs run off the UI thread; the
  window never blocks while a GIF encodes or a save dialog is open.
- Fonts: Anton, Archivo Black, Noto Sans/Serif, and Space Mono are bundled
  (OFL-1.1), so quote cards look the same on every machine.

See `PLAN.md` for the roadmap and `PERFORMANCE.md` for benchmarks.
