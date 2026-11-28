//! Chonk — a meme/quote-card editor. GPUI chrome, chonk-core engine.

use chonk_core::document::{Background, Document, LayerKind, Shadow, TextAlign, TextStyle};
use chonk_core::quote::{QuoteSpec, quote_document};
use chonk_core::render::Renderer;
use chonk_core::text::TextEngine;
use chonk_core::tiny_skia as sk;
use gpui::{
    App, AsyncApp, Bounds, ClickEvent, ClipboardEntry, Context, Corners, CursorStyle, Div,
    ElementInputHandler, EntityInputHandler, ExternalPaths, FileDropEvent, FocusHandle,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    RenderImage, ScrollDelta, ScrollEvent, SharedString, UTF16Selection, Window, WindowBounds,
    WindowOptions, actions, canvas, div, fill, point, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

actions!(
    chonk,
    [
        ToggleQuote,
        Undo,
        Redo,
        AddText,
        AddBubble,
        AimAtFace,
        AddArrow,
        DeleteLayer,
        NudgeUp,
        NudgeDown,
        NudgeLeft,
        NudgeRight,
        TogglePlay,
        EditCaption,
        FinishEdit,
        InsertNewline,
        DeleteChar,
        CaretLeft,
        CaretRight,
        ExportPng,
        ExportJpg,
        ExportWebp,
        ExportGif,
        ResetView,
        ZoomIn,
        ZoomOut,
        OpenFile,
        SaveAs,
        CycleUp,
        CycleDown,
        ToggleTheme,
        OpacityUp,
        FontSizeUp,
        FontSizeDown,
        OpacityDown,
        BlendPrev,
        BlendNext,
        ToggleSlot,
        ResizeCanvas,
        LegibilityFix,
        AutoPlace,
        ImpactMode,
        FryLayer,
        CopyLayer,
        Paste,
        CancelPending,
        ClosePicker,
        QueryBackspace,
        PickFirst,
        PasteText,
        UndoText,
        RedoText,
    ]
);

/// Key context this view installs while focused (Shale's pattern: bindings
/// are scoped to a focused, tracked view — not dispatched globally).
const CHONK_CTX: &str = "chonk";
/// Swapped in while editing a caption: printable keys must reach the input
/// handler instead of firing app shortcuts.
const CHONK_EDIT_CTX: &str = "chonk-edit";
/// Active while a properties picker is open: printable keys fall through
/// to the search field instead of firing canvas shortcuts.
const CHONK_PICKER_CTX: &str = "chonk-picker";

/// Largest char boundary <= `i` (str::floor_char_boundary is unstable).
fn floor_char_boundary(s: &str, i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    let mut i = i;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Smallest char boundary >= `i`.
fn ceil_char_boundary(s: &str, i: usize) -> usize {
    let mut i = i;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Layer panel width and the gap between canvas and panel (window px).
const PANEL_W: f32 = 260.0;

/// Bundled font families, in panel-cycle order.
const FONTS: [&str; 5] = [
    "Anton",
    "Archivo Black",
    "Noto Sans",
    "Noto Serif",
    "Space Mono",
];

/// Preset colors the properties panel cycles fill/stroke through.
const SWATCHES: [(u8, u8, u8); 9] = [
    (10, 10, 12),
    (245, 245, 245),
    (220, 38, 38),
    (249, 115, 22),
    (234, 179, 8),
    (34, 197, 94),
    (34, 211, 238),
    (59, 130, 246),
    (217, 70, 239),
];
const GAP: f32 = 8.0;

/// Minimal theme palette. Dark is the default; a light theme is planned —
/// every color in the UI should come from here, not an inline rgb literal.
struct Theme {
    bg: u32,
    panel: u32,
    border: u32,
    text: u32,
    dim: u32,
    accent: u32,
    sel: u32,
    danger: u32,
    caret: u32,
}

const DARK: Theme = Theme {
    bg: 0x101014,
    panel: 0x17171e,
    border: 0x3a3a46,
    text: 0xe8e8ee,
    dim: 0x8f8f9c,
    accent: 0x22d3ee,
    sel: 0x23233a,
    danger: 0xf87171,
    caret: 0xf59e0b,
};

const LIGHT: Theme = Theme {
    bg: 0xd9d9e0,
    panel: 0xcbcbd6,
    border: 0x9494a2,
    text: 0x1a1a22,
    dim: 0x555562,
    accent: 0x0e7490,
    sel: 0xb9d8e4,
    danger: 0xc23636,
    caret: 0xc2410c,
};

/// Which property a picker is choosing for.
#[derive(Clone, Copy, PartialEq)]
enum PickerKind {
    Font,
    Align,
    Blend,
    BubbleKind,
    Fill,
    Stroke,
}

/// An open picker: which property, which layer it targets (pinned so
/// selection changes can't repoint it), and the live search query.
struct Picker {
    kind: PickerKind,
    layer: usize,
    query: String,
}

fn kind_is_fill(k: PickerKind) -> bool {
    k == PickerKind::Fill
}

fn kind_label(k: PickerKind) -> &'static str {
    match k {
        PickerKind::Font => "font",
        PickerKind::Align => "align",
        PickerKind::Blend => "blend",
        PickerKind::BubbleKind => "bubble",
        PickerKind::Fill => "fill",
        PickerKind::Stroke => "stroke",
    }
}

/// Full option list for a kind, filtered by the search query
/// (case-insensitive substring). Indices are into the FULL list, so a
/// pick maps straight to the value regardless of filtering.
fn picker_options(kind: PickerKind, query: &str) -> Vec<(usize, &'static str)> {
    let names: Vec<&'static str> = match kind {
        PickerKind::Font => FONTS.to_vec(),
        PickerKind::Align => vec!["left", "center", "right"],
        PickerKind::Blend => chonk_core::BlendMode::CYCLE
            .iter()
            .map(|b| b.short_name())
            .collect(),
        PickerKind::BubbleKind => vec!["speech", "thought", "shout"],
        PickerKind::Fill | PickerKind::Stroke => vec![
            "black", "white", "red", "orange", "yellow", "green", "cyan", "blue", "magenta",
        ],
    };
    let q = query.trim().to_lowercase();
    names
        .into_iter()
        .enumerate()
        .filter(|(_, n)| q.is_empty() || n.to_lowercase().contains(&q))
        .collect()
}

/// Properties-panel row parts: dim label column, value text.
fn pl(th: &Theme, s: &'static str) -> Div {
    div()
        .w(px(56.0))
        .text_size(px(11.0))
        .text_color(rgb(th.dim))
        .child(s)
}
fn pv(th: &Theme, s: impl IntoElement) -> Div {
    div().text_size(px(11.0)).text_color(rgb(th.text)).child(s)
}
/// Value cell with a FIXED width: the arrows flanking it must not slide
/// when the text changes (e.g. cycling fonts), or the cursor keeps
/// missing the button it was aiming for.
fn pvw(th: &Theme, w: f32, s: impl IntoElement) -> Div {
    div()
        .flex_none()
        .w(px(w))
        .text_size(px(11.0))
        .text_color(rgb(th.text))
        .text_center()
        .child(s)
}

/// Short human name for a layer row.
fn layer_name(l: &chonk_core::document::Layer) -> String {
    match &l.kind {
        LayerKind::Bubble { text, .. } => format!("Bubble: {}", text.trim()),
        LayerKind::Text { text, .. } => {
            let t: String = text.chars().take(18).collect();
            if text.chars().count() > 18 {
                format!("“{t}…”")
            } else if t.is_empty() {
                "(empty)".to_string()
            } else {
                format!("“{t}”")
            }
        }
        LayerKind::Image { pixmap } => format!("image {}×{}", pixmap.width(), pixmap.height()),
        LayerKind::AnimatedImage { image } => format!("gif {} frames", image.frame_count()),
        LayerKind::Svg { .. } => "svg".to_string(),
        LayerKind::Arrow { .. } => "arrow".to_string(),
    }
}

struct MemeView {
    doc: Document,
    /// UI-thread renderer, used ONLY for layer sizes (hit-testing/outline);
    /// all rasterization happens on the render worker.
    renderer: Renderer,
    composited: Option<Arc<RenderImage>>,
    /// The canvas image whose tile currently lives in gpui's sprite
    /// atlas. gpui never evicts image tiles on its own (only the
    /// explicit drop_image does), so every new composited frame must
    /// drop its predecessor or VRAM climbs ~4.7MB/frame and the atlas
    /// reallocates (black frames) until allocation fails.
    atlas_keep: Option<Arc<RenderImage>>,
    /// Last composited pixmap (palette extraction source).
    last_pixmap: Option<Arc<sk::Pixmap>>,
    /// Extracted palette swatches (click = recolor selected caption).
    palette: Vec<sk::Color>,
    /// In-app layer clipboard (Ctrl+C / Ctrl+V) — deliberately NOT the
    /// system clipboard; system paste is only a Ctrl+V fallback.
    layer_clip: Option<chonk_core::Layer>,
    /// T is armed and waiting for the placement click.
    pending_text_place: bool,
    /// B armed: the next canvas click places a speech bubble there.
    pending_bubble_place: bool,
    /// V armed: the next canvas click drops an arrow + label there.
    pending_arrow_place: bool,
    /// Cached face boxes: (media layer index, pixmap fingerprint, faces in
    /// that layer's NATIVE pixel coordinates). Derived data — recomputed
    /// when the fingerprint changes, never stored in the Document.
    face_cache: Option<(usize, u64, Vec<chonk_core::face::Face>)>,
    /// A bubble was placed while face detection was still running; aim
    /// its tail at a face when the results land.
    pending_bubble_aim: Option<usize>,
    /// Dragging an arrow endpoint: (layer, endpoint 0=tail 1=head).
    arrow_drag: Option<(usize, u8)>,
    /// Open properties picker (search + option list in the sidebar).
    picker: Option<Picker>,
    /// Per-edit-session text history: (text, caret) snapshots taken at
    /// BATCH boundaries (a burst of same-kind edits within 600ms = one
    /// batch). Ctrl+Z while editing walks these and never touches the
    /// canvas undo stack or document structure.
    text_undo: Vec<(String, usize)>,
    text_redo: Vec<(String, usize)>,
    last_text_edit: Option<(std::time::Instant, bool /* was_insert */)>,
    job_tx: std::sync::mpsc::Sender<RenderJob>,
    result_rx: Arc<std::sync::Mutex<std::sync::mpsc::Receiver<WorkerMsg>>>,
    seq: u64,
    applied_seq: u64,
    in_flight: bool,
    selected: Option<usize>,
    /// (layer index, last mouse x, last mouse y) in window pixels.
    drag: Option<(usize, f32, f32)>,
    /// Set by any mutation; render() sends at most one job per frame
    /// (mouse-move events fire far faster than frames).
    dirty: bool,
    /// Union of dirty document rects since the last job (drag path),
    /// or None = full canvas.
    dirty_region: Option<(f32, f32, f32, f32)>,
    /// Size of the square canvas viewport in window pixels + its origin
    /// (set each render), used to map mouse coords into document space.
    view_size: (f32, f32),
    /// Effective (post-fit_box) font sizes per layer, refreshed each render,
    /// so the panel tag shows the size actually drawn, not the requested one.
    font_sizes: Vec<Option<f32>>,
    /// Uniform doc-px -> window-px display scale (fit * zoom).
    view_disp: f32,
    view_origin: (f32, f32),
    /// Canvas zoom (1.0 = fit) and pan offset in window px.
    zoom: f32,
    pan: (f32, f32),
    /// Pan gesture in flight: (start_x, start_y, start_pan).
    pan_drag: Option<(f32, f32, (f32, f32))>,
    /// Corner-handle resize of a caption: (layer, anchor = opposite corner
    /// in doc px, grab offset = corner - mouse in doc px). The dragged
    /// corner moves *relative* to the mouse (no snap-to-cursor); the
    /// caption gets a fit_box of the new rect and its text auto-fills it.
    resize_drag: Option<(usize, (f32, f32), (f32, f32))>,
    /// Image-slot row currently under a platform file-drag hover.
    file_hover_slot: Option<usize>,
    /// A platform file drag is active somewhere over this window
    /// (stage 1: all image slots invite the drop; stage 2: the hovered
    /// row lights up).
    file_drag_active: bool,
    /// Cursor bucket from the last mouse move (0 arrow, 1 pointing hand):
    /// notify only on change so hover checks don't repaint every pixel.
    cursor_bucket: u8,
    quote_mode: bool,
    playing: bool,
    frame: usize,
    /// True while the selected text layer receives typed characters.
    edit_mode: bool,
    /// One-shot message to surface in the window title (export results).
    status: Option<String>,
    /// Dark theme by default; Ctrl+T toggles.
    dark: bool,
    /// True while the worker is encoding an export — draws a badge.
    busy: bool,
    /// Caret byte-offset within the caption being edited (always a char
    /// boundary). UI-side text measurement uses `texts`.
    caret_pos: usize,
    texts: TextEngine,
    /// Snapshot undo/redo. Document clones are cheap at meme scale
    /// (Pixmap memcpy ~ms); history is capped.
    undo_stack: Vec<Document>,
    redo_stack: Vec<Document>,
    /// True once the in-progress drag has taken its snapshot (so a pure
    /// click, or a drag that never moves, creates no undo step).
    drag_snapshotted: bool,
    /// Snap targets (doc-space x / y lines) gathered when a layer drag
    /// starts: canvas edges/centers + every other visible layer's edges
    /// and centers. Recomputed per drag, not per mouse-move.
    drag_targets: (Vec<f32>, Vec<f32>),
    /// Free (unsnapped) layer position during a drag, in doc coords.
    /// The mouse delta accumulates into THIS, never into the snapped
    /// transform — otherwise a snapped layer sits on the target, every
    /// frame's small delta re-snaps to zero, and normal-speed mouse
    /// motion can never escape the snap.
    drag_free: (f32, f32),
    /// Guide lines active during the current drag (0 = vertical at x,
    /// 1 = horizontal at y; doc coords).
    snap_guides: Vec<(u8, f32)>,
    last_snap_tag: Option<&'static str>,
    focus_handle: FocusHandle,
}

/// Load an image/gif/svg file into the document as a new top layer.
fn load_path(doc: &mut Document, path: &str) -> Result<Option<usize>, String> {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    if ext == "chonk" {
        // A whole document replaces the current one.
        *doc = chonk_core::save::load_chonk(std::path::Path::new(path))?;
        return Ok(None);
    }
    // Adopt the canvas size when this is the document's first raster/vector
    // layer -- captions already placed shouldn't block the photo's size
    // from winning (they get clamped into the new bounds).
    let image_free = doc
        .layers
        .iter()
        .all(|l| matches!(l.kind, LayerKind::Text { .. }));
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let idx = match ext.as_str() {
        "gif" => {
            let anim = chonk_core::codecs::load_gif(&bytes).map_err(|e| e.to_string())?;
            doc.add_animated(anim)
        }
        "svg" => {
            let tree = chonk_core::svg::parse(&bytes).map_err(|e| e.to_string())?;
            doc.add_svg(tree)
        }
        _ => {
            let pm = chonk_core::codecs::load_image(&bytes).map_err(|e| e.to_string())?;
            doc.add_image(pm)
        }
    };
    // First media into the document adopts the canvas size.
    if image_free {
        if let Some((w, h)) = doc.layers.get(idx).and_then(|l| match &l.kind {
            LayerKind::Image { pixmap } => Some((pixmap.width(), pixmap.height())),
            LayerKind::AnimatedImage { image } => {
                let f = image.frame(0);
                Some((f.width(), f.height()))
            }
            LayerKind::Svg { tree } => Some((
                tree.size().width().max(1.0) as u32,
                tree.size().height().max(1.0) as u32,
            )),
            LayerKind::Text { .. } | LayerKind::Bubble { .. } | LayerKind::Arrow { .. } => None,
        }) {
            doc.set_size(w, h);
        }
    }
    // Media layers enter above older media, below text.
    Ok(Some(idx))
}

/// A compositing request for the background render worker.
struct RenderJob {
    seq: u64,
    doc: Document,
    frame: usize,
    /// Document-space rect to patch, or None = full canvas.
    region: Option<(f32, f32, f32, f32)>,
    /// Optional file to write after compositing (encoding stays off the UI
    /// thread; gif re-composites every frame with the worker's caches).
    export: Option<(String, String)>, // (path, format)
    /// Preview resolution: composite at doc*scale (zoomed-out display).
    /// Export jobs always force 1.0.
    scale: f32,
}

/// What the worker sends back.
enum WorkerMsg {
    Frame(u64, sk::Pixmap),
    Status(String),
}

/// Worker thread owning the Renderer (and its caches) plus the last full
/// canvas; region jobs patch its copy. The UI thread never rasterizes.
fn spawn_render_worker() -> (
    std::sync::mpsc::Sender<RenderJob>,
    std::sync::mpsc::Receiver<WorkerMsg>,
) {
    let (jt, jr) = std::sync::mpsc::channel::<RenderJob>();
    let (rt, rr) = std::sync::mpsc::channel::<WorkerMsg>();
    std::thread::spawn(move || {
        let mut renderer = Renderer::new();
        let mut canvas: Option<sk::Pixmap> = None;
        let mut canvas_scale: f32 = 1.0;
        let mut last_seq: u64 = 0;
        while let Ok(mut job) = jr.recv() {
            // Coalesce queued jobs into one (newest doc/frame, union region).
            while let Ok(j2) = jr.try_recv() {
                job.region = match (job.region, j2.region) {
                    (Some((a0, b0, a1, b1)), Some((c0, d0, c1, d1))) => {
                        Some((a0.min(c0), b0.min(d0), a1.max(c1), b1.max(d1)))
                    }
                    (None, _) | (_, None) => None,
                };
                job.doc = j2.doc;
                job.frame = j2.frame;
                job.seq = j2.seq;
                job.export = j2.export.or(job.export);
                job.scale = j2.scale;
            }
            if job.seq <= last_seq {
                continue;
            }
            last_seq = job.seq;
            // Exports must be full resolution.
            if job.export.is_some() {
                job.scale = 1.0;
            }
            let pm = if job.scale < 0.999 {
                // Zoomed-out preview: composite at display resolution.
                renderer.composite_scaled(&job.doc, job.frame, job.scale)
            } else if let (Some((x0, y0, x1, y1)), Some(base)) = (job.region, canvas.as_ref())
                && canvas_scale == 1.0
            {
                let x = x0.max(0.0).floor() as u32;
                let y = y0.max(0.0).floor() as u32;
                let w = (x1.floor().max(x as f32 + 1.0)) as u32 - x;
                let h = (y1.floor().max(y as f32 + 1.0)) as u32 - y;
                let mut c = base.clone();
                let region = renderer.render_region_at(&job.doc, x, y, w, h, job.frame);
                Renderer::overlay_region(&mut c, &region, x, y);
                c
            } else {
                renderer.composite_at(&job.doc, job.frame)
            };
            canvas_scale = job.scale;
            if let Some((path, fmt)) = &job.export {
                let encoded = match fmt.as_str() {
                    "gif" => {
                        let (frames, delays) = renderer.composite_animated(&job.doc);
                        chonk_core::codecs::export_gif(&frames, &delays)
                    }
                    "jpg" => chonk_core::codecs::export_jpeg(&pm, 92),
                    "webp" => chonk_core::codecs::export_webp(&pm),
                    _ => chonk_core::codecs::export_png(&pm),
                };
                let msg = match encoded {
                    Ok(bytes) => match std::fs::write(path, bytes) {
                        Ok(()) => format!("saved {path}"),
                        Err(e) => format!("export failed: {e}"),
                    },
                    Err(e) => format!("export failed: {e}"),
                };
                if rt.send(WorkerMsg::Status(msg)).is_err() {
                    break;
                }
            }
            canvas = Some(pm.clone());
            if rt.send(WorkerMsg::Frame(job.seq, pm)).is_err() {
                break; // view gone
            }
        }
    });
    (jt, rr)
}

/// True for a caption with no manual box (grabbing its handle adopts one).
fn style_is_plain_text(doc: &Document, i: usize) -> bool {
    matches!(
        doc.layers.get(i).map(|l| &l.kind),
        Some(LayerKind::Text { style, .. }) if style.fit_box.is_none()
    )
}

/// Untransformed layer size in document pixels (free fn so event handlers
/// can borrow doc and renderer disjointly).
/// Layout-only bbox size: never rasterizes, safe on every mouse-move.
fn layout_box_of(doc: &Document, renderer: &mut Renderer, i: usize) -> Option<(f32, f32)> {
    let l = doc.layers.get(i)?;
    if !l.visible {
        return None;
    }
    Some(match &l.kind {
        LayerKind::Text { text, style } => {
            if let Some((bw, bh)) = style.fit_box {
                (bw, bh)
            } else {
                renderer.text.layout_size(text, style)?
            }
        }
        LayerKind::Bubble { w, h, .. } => (*w, *h),
        LayerKind::Arrow {
            kind,
            x1,
            y1,
            x2,
            y2,
            ctrl,
            width,
            ..
        } => {
            let (_, _, aw, ah) =
                chonk_core::arrow::arrow_bounds(*kind, *x1, *y1, *x2, *y2, *ctrl, *width);
            (aw, ah)
        }
        LayerKind::Image { pixmap } => (pixmap.width() as f32, pixmap.height() as f32),
        LayerKind::AnimatedImage { image } => {
            let f = image.frame(0);
            (f.width() as f32, f.height() as f32)
        }
        LayerKind::Svg { tree } => {
            let pm = chonk_core::svg::render(tree);
            (pm.width() as f32, pm.height() as f32)
        }
    })
}

/// Snap target lines for a layer drag: canvas edges/centers plus the
/// edges/centers of every other visible layer's display box.
fn snap_targets(doc: &Document, renderer: &mut Renderer, moving: usize) -> (Vec<f32>, Vec<f32>) {
    let (docw, doch) = (doc.width as f32, doc.height as f32);
    let mut tx = vec![0.0, docw / 2.0, docw];
    let mut ty = vec![0.0, doch / 2.0, doch];
    for (n, l) in doc.layers.iter().enumerate() {
        if n == moving || !l.visible {
            continue;
        }
        if let Some((w0, h0)) = layout_box_of(doc, renderer, n) {
            let s = l.transform.scale.max(0.01);
            let sy = l.transform.sy().max(0.01);
            let (x, y) = (l.transform.x, l.transform.y);
            tx.extend([x, x + w0 * s / 2.0, x + w0 * s]);
            ty.extend([y, y + h0 * sy / 2.0, y + h0 * sy]);
        }
    }
    (tx, ty)
}

fn layer_size_of(doc: &Document, renderer: &mut Renderer, i: usize) -> Option<(f32, f32)> {
    let layer = doc.layers.get(i)?;
    Some(match &layer.kind {
        LayerKind::Image { pixmap } => (pixmap.width() as f32, pixmap.height() as f32),
        LayerKind::AnimatedImage { image } => {
            let f = image.frame(0);
            (f.width() as f32, f.height() as f32)
        }
        LayerKind::Svg { tree } => {
            let pm = chonk_core::svg::render(tree);
            (pm.width() as f32, pm.height() as f32)
        }
        LayerKind::Bubble { w, h, .. } => (*w, *h),
        LayerKind::Arrow {
            kind,
            x1,
            y1,
            x2,
            y2,
            ctrl,
            width,
            ..
        } => {
            let (_, _, w, h) =
                chonk_core::arrow::arrow_bounds(*kind, *x1, *y1, *x2, *y2, *ctrl, *width);
            (w, h)
        }
        LayerKind::Text { text, style } => {
            // A caption with a manual box reports the BOX, not the ink:
            // handles, outline, and hit area stay exactly where the user
            // dragged them, independent of how the text re-fits inside.
            if let Some((bw, bh)) = style.fit_box {
                (bw, bh)
            } else {
                match renderer.text.render(text, style) {
                    Some(rt) if rt.pixmap.width() > 0 && rt.pixmap.height() > 0 => {
                        (rt.pixmap.width() as f32, rt.pixmap.height() as f32)
                    }
                    // Empty caption: placeholder box so it still has a selection
                    // outline and stays clickable while being edited.
                    _ => ((style.font_size * 2.0).max(60.0), style.font_size * 1.2),
                }
            }
        }
    })
}

impl MemeView {
    fn new(cx: &mut Context<Self>) -> Self {
        let (job_tx, rr) = spawn_render_worker();
        let mut v = Self {
            doc: Self::meme_doc(),
            renderer: Renderer::new(),
            composited: None,
            atlas_keep: None,
            last_pixmap: None,
            palette: Vec::new(),
            layer_clip: None,
            pending_text_place: false,
            pending_bubble_place: false,
            pending_arrow_place: false,
            face_cache: None,
            pending_bubble_aim: None,
            arrow_drag: None,
            picker: None,
            text_undo: Vec::new(),
            text_redo: Vec::new(),
            last_text_edit: None,
            job_tx,
            result_rx: Arc::new(std::sync::Mutex::new(rr)),
            seq: 0,
            applied_seq: 0,
            in_flight: false,
            selected: None,
            drag: None,
            dirty: false,
            dirty_region: None,
            view_size: (0.0, 0.0),
            font_sizes: Vec::new(),
            view_disp: 1.0,
            view_origin: (0.0, 0.0),
            zoom: 1.0,
            pan: (0.0, 0.0),
            pan_drag: None,
            resize_drag: None,
            file_hover_slot: None,
            file_drag_active: false,
            cursor_bucket: 0,
            quote_mode: false,
            playing: false,
            frame: 0,
            edit_mode: false,
            status: None,
            dark: true,
            busy: false,
            caret_pos: 0,
            texts: TextEngine::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            drag_snapshotted: false,
            drag_targets: (Vec::new(), Vec::new()),
            drag_free: (0.0, 0.0),
            snap_guides: Vec::new(),
            last_snap_tag: None,
            focus_handle: cx.focus_handle(),
        };
        v.recomposite();
        // Result pump: block on the worker's channel off the UI thread,
        // apply finished frames back on it.
        let rx = v.result_rx.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                let got = {
                    let rx = rx.clone();
                    cx.background_executor()
                        .spawn(async move { rx.lock().unwrap().recv() })
                        .await
                };
                match got {
                    Ok(WorkerMsg::Frame(seq, pm)) => {
                        let _ = this.update(cx, |v, cx| v.apply_frame(seq, pm, cx));
                    }
                    Ok(WorkerMsg::Status(msg)) => {
                        let _ = this.update(cx, |v, _cx| {
                            eprintln!("[chonk] {msg}");
                            v.busy = false;
                            v.status = Some(msg);
                        });
                    }
                    Err(_) => break, // view dropped
                }
            }
        })
        .detach();
        v
    }

    fn apply_frame(&mut self, seq: u64, pm: sk::Pixmap, cx: &mut Context<Self>) {
        if seq < self.applied_seq {
            return; // stale
        }
        self.applied_seq = seq;
        self.in_flight = false;
        let pm = Arc::new(pm);
        self.last_pixmap = Some(pm.clone());
        self.composited = Some(Arc::new(render_image_from_pixmap(&pm)));
        // If more happened while the job ran, render() sends the next job.
        cx.notify();
    }

    fn meme_doc() -> Document {
        let (w, h) = (1080u32, 1080u32);
        let mut doc = Document::new(w, h);
        doc.background = Background::LinearGradient {
            x1: 0.0,
            y1: 0.0,
            x2: w as f32,
            y2: h as f32,
            stops: vec![
                (0.0, sk::Color::from_rgba8(30, 30, 90, 255)),
                (1.0, sk::Color::from_rgba8(230, 120, 40, 255)),
            ],
        };
        doc.add_text(
            "CHONK",
            TextStyle {
                font_family: "Noto Sans".into(),
                font_size: 260.0,
                fill: sk::Color::from_rgba8(255, 255, 255, 255),
                stroke: Some((sk::Color::from_rgba8(0, 0, 0, 255), 16.0)),
                shadow: Some(Shadow {
                    dx: 10.0,
                    dy: 14.0,
                    blur: 10.0,
                    color: sk::Color::from_rgba8(0, 0, 0, 170),
                }),
                align: TextAlign::Center,
                max_width: Some(1000.0),
                fit_box: None,
                ..TextStyle::default()
            },
        );
        doc.add_text(
            "when the meme opens in a single frame",
            TextStyle {
                font_family: "Noto Sans".into(),
                font_size: 64.0,
                fill: sk::Color::from_rgba8(255, 255, 255, 255),
                stroke: Some((sk::Color::from_rgba8(0, 0, 0, 255), 6.0)),
                shadow: None,
                align: TextAlign::Center,
                max_width: Some(900.0),
                fit_box: Some((900.0, 400.0)),
                ..TextStyle::default()
            },
        );
        doc.layers[0].transform = chonk_core::Transform {
            x: 0.0,
            y: 140.0,
            ..Default::default()
        };
        doc.layers[1].transform = chonk_core::Transform {
            x: 0.0,
            y: 640.0,
            ..Default::default()
        };
        doc
    }

    fn toggle_quote(&mut self) {
        self.snapshot();
        self.quote_mode = !self.quote_mode;
        self.doc = if self.quote_mode {
            let spec = QuoteSpec::new("It is not enough to succeed; others must fail.", "Caligula");
            quote_document(&mut self.renderer.text, &spec)
        } else {
            Self::meme_doc()
        };
        self.drag = None;
        self.select(None);
        self.sync_layer_state();
        self.recomposite();
    }

    /// B arms bubble placement: the next canvas click drops a bubble.
    fn add_bubble(&mut self) {
        self.pending_bubble_place = true;
        self.status = Some("click to place a speech bubble (Esc cancels)".into());
    }

    /// T arms placement mode: the next canvas click drops a caption there.
    fn add_text(&mut self) {
        self.pending_text_place = true;
        self.status = Some("click to place a caption (Esc cancels)".into());
    }

    fn place_text_at(&mut self, dx: f32, dy: f32) {
        self.pending_text_place = false;
        self.snapshot();
        const MW: f32 = 900.0;
        const FS: f32 = 72.0;
        self.doc.add_text(
            "",
            TextStyle {
                font_family: "Noto Sans".into(),
                font_size: FS,
                fill: sk::Color::from_rgba8(255, 255, 255, 255),
                stroke: Some((sk::Color::from_rgba8(0, 0, 0, 255), 6.0)),
                align: TextAlign::Center,
                max_width: Some(MW),
                ..TextStyle::default()
            },
        );
        // Center the (center-aligned) text box on the click point.
        if let Some(l) = self.doc.layers.last_mut() {
            l.transform.x = dx - MW / 2.0;
            l.transform.y = dy - FS * 0.6;
        }
        self.select(Some(self.doc.layers.len() - 1));
        // Go straight into editing: an empty caption shows its placeholder
        // box and is pruned if left empty on finish (no ghost layers).
        self.caret_pos = 0;
        self.edit_mode = true;
        self.recomposite();
    }

    fn arm_arrow(&mut self) {
        self.pending_arrow_place = true;
        self.edit_mode = false;
        self.status = Some("click what to label (arrow + caption)".into());
    }

    /// V then click: arrow head at the click, tail + caption auto-placed
    /// in a clear diagonal pocket around it (P-style clearance, cheap
    /// version: four candidates, first that fits wins).
    fn place_arrow_at(&mut self, dx: f32, dy: f32) {
        self.pending_arrow_place = false;
        self.snapshot();
        let (docw, doch) = (self.doc.width as f32, self.doc.height as f32);
        let d = (docw.min(doch) * 0.18).clamp(80.0, 400.0);
        let mut rects: Vec<(f32, f32, f32, f32)> = Vec::new();
        for i in 0..self.doc.layers.len() {
            if let Some(r) = self.layer_doc_rect(i) {
                rects.push(r);
            }
        }
        let (cw, ch) = (260.0f32, 70.0f32);
        let cands: [(f32, f32); 4] = [(d, d), (-d, d), (d, -d), (-d, -d)];
        let mut tail = (dx + d, dy + d);
        for &(ox, oy) in &cands {
            let tx = dx + ox - if ox < 0.0 { cw } else { 0.0 };
            let ty = dy + oy - if oy < 0.0 { ch } else { 0.0 };
            let inb = tx > 4.0 && ty > 4.0 && tx + cw < docw - 4.0 && ty + ch < doch - 4.0;
            let clear = !rects
                .iter()
                .any(|(x0, y0, x1, y1)| tx < *x1 && tx + cw > *x0 && ty < *y1 && ty + ch > *y0);
            if inb && clear {
                tail = (dx + ox, dy + oy);
                break;
            }
        }
        let w = (docw.min(doch) * 0.012).clamp(4.0, 14.0);
        self.doc.add_arrow(
            chonk_core::ArrowKind::Straight,
            tail,
            (dx, dy),
            w,
            (220, 38, 38, 255),
        );
        self.normalize_arrow(self.doc.layers.len() - 1);
        const MW: f32 = 420.0;
        const FS: f32 = 56.0;
        self.doc.add_text(
            "",
            TextStyle {
                font_family: "Noto Sans".into(),
                font_size: FS,
                fill: sk::Color::from_rgba8(255, 255, 255, 255),
                stroke: Some((sk::Color::from_rgba8(0, 0, 0, 255), 6.0)),
                align: TextAlign::Center,
                max_width: Some(MW),
                ..TextStyle::default()
            },
        );
        if let Some(l) = self.doc.layers.last_mut() {
            l.transform.x = tail.0 - MW / 2.0;
            l.transform.y = tail.1 - FS * 0.4;
        }
        self.select(Some(self.doc.layers.len() - 1));
        self.caret_pos = 0;
        self.edit_mode = true;
        self.recomposite();
    }

    /// Window-space 9px grab radius around the selected arrow's
    /// endpoints; returns 0 (tail) or 1 (head).
    fn arrow_endpoint_grab(&mut self, dx: f32, dy: f32) -> Option<u8> {
        let i = self.selected?;
        let l = self.doc.layers.get(i)?;
        let (kind, x1, y1, x2, y2, ctrl, width) = match &l.kind {
            LayerKind::Arrow {
                kind,
                x1,
                y1,
                x2,
                y2,
                ctrl,
                width,
                ..
            } => (*kind, *x1, *y1, *x2, *y2, *ctrl, *width),
            _ => return None,
        };
        let t = &l.transform;
        let sc = t.scale.max(0.01);
        let r = 9.0 / self.view_disp.max(0.01);
        let mut pts = vec![
            (t.x + x1 * sc, t.y + y1 * sc),
            (t.x + x2 * sc, t.y + y2 * sc),
        ];
        if kind == chonk_core::ArrowKind::Curved {
            pts.push((t.x + ctrl.0 * sc, t.y + ctrl.1 * sc));
        }
        let _ = width;
        pts.iter()
            .position(|(px, py)| (dx - px).hypot(dy - py) <= r)
            .map(|p| p as u8)
    }

    /// Arrows must keep transform = bounds-min so the generic hitbox,
    /// outline, and drag math (origin + size) matches the drawn stroke.
    /// Call after ANY arrow geometry mutation (create, endpoint drag,
    /// width, shape): points shift local, transform absorbs the delta.
    fn normalize_arrow(&mut self, i: usize) {
        if let Some(l) = self.doc.layers.get_mut(i) {
            if let LayerKind::Arrow {
                kind,
                x1,
                y1,
                x2,
                y2,
                ctrl,
                width,
                ..
            } = &mut l.kind
            {
                let (minx, miny, _, _) =
                    chonk_core::arrow::arrow_bounds(*kind, *x1, *y1, *x2, *y2, *ctrl, *width);
                *x1 -= minx;
                *y1 -= miny;
                *x2 -= minx;
                *y2 -= miny;
                l.transform.x += minx;
                l.transform.y += miny;
            }
        }
    }

    fn cycle_arrow_kind(&mut self) {
        let Some(i) = self.selected else { return };
        self.snapshot_tagged("arrowkind");
        if let Some(LayerKind::Arrow {
            kind,
            x1,
            y1,
            x2,
            y2,
            ctrl,
            ..
        }) = self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            *kind = match kind {
                chonk_core::ArrowKind::Straight => chonk_core::ArrowKind::Curved,
                chonk_core::ArrowKind::Curved => chonk_core::ArrowKind::Straight,
            };
            if *kind == chonk_core::ArrowKind::Curved {
                *ctrl = chonk_core::arrow::default_ctrl(*x1, *y1, *x2, *y2);
            }
        }
        if let Some(l) = self.doc.layers.get(i) {
            if matches!(l.kind, LayerKind::Arrow { .. }) {
                self.normalize_arrow(i);
            }
            self.invalidate();
        }
    }

    fn adjust_arrow_width(&mut self, dir: i32) {
        let Some(i) = self.selected else { return };
        self.snapshot_tagged("arrowwidth");
        if let Some(LayerKind::Arrow { width, .. }) =
            self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            let f = if dir > 0 { 1.25 } else { 0.8 };
            *width = (*width * f).clamp(1.0, 200.0);
        }
        if let Some(l) = self.doc.layers.get(i) {
            if matches!(l.kind, LayerKind::Arrow { .. }) {
                self.normalize_arrow(i);
            }
            self.invalidate();
        }
    }

    fn place_bubble_at(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        self.pending_bubble_place = false;
        self.snapshot();
        let bw = (self.doc.width as f32 * 0.4).clamp(160.0, 900.0);
        let bh = (self.doc.height as f32 * 0.25).clamp(120.0, 600.0);
        let x = (dx - bw / 2.0).max(0.0);
        let y = (dy - bh / 2.0).max(0.0);
        self.doc.add_bubble(
            "",
            TextStyle {
                font_family: "Noto Sans".into(),
                font_size: 48.0,
                fill: sk::Color::from_rgba8(10, 10, 12, 255),
                ..TextStyle::default()
            },
            chonk_core::bubble::BubbleKind::Speech,
            bw,
            bh,
            (bw * 0.30, bh * 1.35),
        );
        if let Some(l) = self.doc.layers.last_mut() {
            l.transform.x = x;
            l.transform.y = y;
        }
        self.select(Some(self.doc.layers.len() - 1));
        self.caret_pos = 0;
        self.edit_mode = true;
        // Smart placement: point the tail at a face and keep the body off
        // it. Detection runs on the background executor; if it hasn't run
        // yet, the bubble is aimed when the results land.
        let idx = self.doc.layers.len() - 1;
        if self.refresh_faces(cx, false) {
            self.aim_bubble_at_face(idx);
        } else if self.face_target_layer().is_some() {
            self.pending_bubble_aim = Some(idx);
        }
        self.recomposite();
    }

    /// The media layer faces should be computed for: the largest visible
    /// image/animated layer by display area.
    fn face_target_layer(&self) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        for (i, l) in self.doc.layers.iter().enumerate() {
            if !l.visible {
                continue;
            }
            let pm = match &l.kind {
                chonk_core::LayerKind::Image { pixmap } => Some(pixmap),
                chonk_core::LayerKind::AnimatedImage { image } => image.frames.first(),
                _ => None,
            };
            let Some(pm) = pm else { continue };
            let area = pm.width() as f64
                * pm.height() as f64
                * (l.transform.scale.max(0.0) as f64)
                * (l.transform.sy().max(0.0) as f64);
            if best.is_none_or(|(_, a)| area > a) {
                best = Some((i, area));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Cheap pixmap identity: size + a strided byte sample, so a deep-fry
    /// (same size, new pixels) invalidates the face cache.
    fn pixmap_fingerprint(pm: &sk::Pixmap) -> u64 {
        fn mix(h: &mut u64, b: u64) {
            *h ^= b;
            *h = h.wrapping_mul(0x100_0000_01b3);
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        mix(&mut h, pm.width() as u64);
        mix(&mut h, pm.height() as u64);
        let d = pm.data();
        let step = (d.len() / 257).max(1);
        let mut i = 0;
        while i < d.len() {
            mix(&mut h, d[i] as u64);
            i += step;
        }
        h
    }

    /// Ensure face_cache is fresh for the largest media layer. Returns
    /// true when faces are already cached; otherwise runs detection on
    /// the background executor (never the UI thread) and aims any pending
    /// bubble when the results land.
    fn refresh_faces(&mut self, cx: &mut Context<Self>, force: bool) -> bool {
        let Some(i) = self.face_target_layer() else {
            return false;
        };
        let pm = match &self.doc.layers[i].kind {
            chonk_core::LayerKind::Image { pixmap } => pixmap.clone(),
            chonk_core::LayerKind::AnimatedImage { image } => match image.frames.first() {
                Some(p) => p.clone(),
                None => return false,
            },
            _ => return false,
        };
        let fp = Self::pixmap_fingerprint(&pm);
        if !force
            && self
                .face_cache
                .as_ref()
                .is_some_and(|(li, f, _)| *li == i && *f == fp)
        {
            return true;
        }
        if pm.width() < 40 || pm.height() < 40 {
            return false;
        }
        let rgba = pm.data().to_vec();
        let (w, h) = (pm.width(), pm.height());
        self.busy = true;
        self.status = Some("finding faces...".into());
        let me = cx.entity().downgrade();
        cx.spawn(async move |_this, cx: &mut AsyncApp| {
            let faces = cx
                .background_executor()
                .spawn(async move { chonk_core::face::detect_faces_rgba(w, h, &rgba, 640) })
                .await;
            let _ = me.update(cx, |v, cx| {
                v.busy = false;
                let n = faces.len();
                v.face_cache = Some((i, fp, faces));
                v.status = Some(format!("found {n} face(s)"));
                if let Some(b) = v.pending_bubble_aim.take() {
                    v.aim_bubble_at_face(b);
                }
                v.invalidate();
                cx.notify();
            });
        })
        .detach();
        false
    }

    /// Point the bubble's tail at the nearest cached face, and shove the
    /// body off the face if it covers it.
    fn aim_bubble_at_face(&mut self, idx: usize) {
        let Some((li, _, faces)) = self.face_cache.clone() else {
            return;
        };
        if faces.is_empty() {
            return;
        }
        let Some(bl) = self.doc.layers.get(idx) else {
            return;
        };
        let (bw, bh) = match bl.kind {
            chonk_core::LayerKind::Bubble { w, h, .. } => (w, h),
            _ => return,
        };
        let (bx, by) = (bl.transform.x, bl.transform.y);
        // Face rects in doc coordinates via the media layer transform.
        let (sx, sy, lox, loy) = match self.doc.layers.get(li) {
            Some(l) => (
                l.transform.scale.max(0.0),
                l.transform.sy().max(0.0),
                l.transform.x,
                l.transform.y,
            ),
            None => (1.0, 1.0, 0.0, 0.0),
        };
        let faces: Vec<(f32, f32, f32, f32)> = faces
            .iter()
            .map(|f| (lox + f.x * sx, loy + f.y * sy, f.w * sx, f.h * sy))
            .collect();
        let Some((nx, ny, tail)) = chonk_core::bubble::aim_bubble(
            bx,
            by,
            bw,
            bh,
            &faces,
            self.doc.width as f32,
            self.doc.height as f32,
        ) else {
            return;
        };
        if let Some(l) = self.doc.layers.get_mut(idx) {
            l.transform.x = nx;
            l.transform.y = ny;
            if let chonk_core::LayerKind::Bubble { tail: t, .. } = &mut l.kind {
                *t = tail;
            }
        }
        self.status = Some("bubble aimed at face".into());
    }

    /// A: force a face re-scan and aim the selected bubble at the result.
    fn aim_at_face(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.selected else {
            self.status = Some("select a bubble first".into());
            return;
        };
        if !matches!(
            self.doc.layers[sel].kind,
            chonk_core::LayerKind::Bubble { .. }
        ) {
            self.status = Some("select a bubble first".into());
            return;
        }
        if self.refresh_faces(cx, true) {
            self.aim_bubble_at_face(sel);
        } else {
            self.pending_bubble_aim = Some(sel);
        }
    }

    /// Ctrl+C: copy the selected layer into the in-app clipboard. The
    /// system clipboard is intentionally left alone.
    fn copy_layer(&mut self) {
        if let Some(i) = self.selected {
            self.layer_clip = Some(self.doc.layers[i].clone());
            self.status = Some("layer copied (in-app clipboard)".into());
        }
    }

    /// Ctrl+V: in-app layer clipboard wins; otherwise paste from the
    /// system clipboard (files, an image, or plain text).
    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(l) = self.layer_clip.clone() {
            self.snapshot();
            let mut l = l;
            l.transform.x += 20.0;
            l.transform.y += 20.0;
            self.doc.layers.push(l);
            self.select(Some(self.doc.layers.len() - 1));
            self.status = Some("layer pasted".into());
            self.recomposite();
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            self.status = Some("clipboard is empty".into());
            return;
        };
        let mut loaded = 0usize;
        let mut snapshotted = false;
        for entry in item.entries {
            match entry {
                ClipboardEntry::ExternalPaths(ep) => {
                    for p in ep.paths() {
                        if !snapshotted {
                            self.snapshot();
                            snapshotted = true;
                        }
                        match load_path(&mut self.doc, &p.to_string_lossy()) {
                            Ok(idx) => {
                                self.select(idx);
                                loaded += 1;
                            }
                            Err(e) => self.status = Some(format!("paste failed: {e}")),
                        }
                    }
                }
                ClipboardEntry::Image(img) => {
                    match chonk_core::codecs::load_image(&img.bytes) {
                        Ok(pm) => {
                            if !snapshotted {
                                self.snapshot();
                                snapshotted = true;
                            }
                            let idx = self.doc.add_image(pm);
                            if self
                                .doc
                                .layers
                                .iter()
                                .filter(|l| !matches!(l.kind, LayerKind::Text { .. }))
                                .count()
                                == 1
                            {
                                // First media into the doc adopts canvas size.
                                let l = &self.doc.layers[idx];
                                if let LayerKind::Image { pixmap } = &l.kind {
                                    let (w, h) = (pixmap.width(), pixmap.height());
                                    self.doc.set_size(w, h);
                                }
                            }
                            self.select(Some(idx)); // images enter below captions
                            loaded += 1;
                        }
                        Err(e) => self.status = Some(format!("paste failed: {e}")),
                    }
                }
                ClipboardEntry::String(s) => {
                    let t = s.text.trim().to_string();
                    if std::path::Path::new(&t).is_file() {
                        if !snapshotted {
                            self.snapshot();
                            snapshotted = true;
                        }
                        match load_path(&mut self.doc, &t) {
                            Ok(idx) => {
                                self.select(idx);
                                loaded += 1;
                            }
                            Err(e) => self.status = Some(format!("paste failed: {e}")),
                        }
                    } else if !t.is_empty() {
                        if !snapshotted {
                            self.snapshot();
                            snapshotted = true;
                        }
                        self.doc.add_text(
                            t,
                            TextStyle {
                                font_family: "Noto Sans".into(),
                                font_size: 48.0,
                                fill: sk::Color::from_rgba8(255, 255, 255, 255),
                                stroke: Some((sk::Color::from_rgba8(0, 0, 0, 255), 5.0)),
                                align: TextAlign::Center,
                                max_width: Some(900.0),
                                ..TextStyle::default()
                            },
                        );
                        self.select(Some(self.doc.layers.len() - 1));
                        loaded += 1;
                    }
                }
            }
        }
        if loaded > 0 {
            self.status = Some(format!("pasted {loaded} item(s)"));
            self.recomposite();
        } else if self
            .status
            .as_deref()
            .map(|s| s.starts_with("paste failed"))
            != Some(true)
        {
            self.status = Some("nothing to paste on the clipboard".into());
        }
    }

    /// Push the current document onto the undo stack BEFORE a mutation.
    fn snapshot(&mut self) {
        self.undo_stack.push(self.doc.clone());
        if self.undo_stack.len() > 64 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        self.last_snap_tag = None;
    }

    /// Snapshot, but repeated same-tag actions (holding an arrow key,
    /// holding [ for opacity) coalesce into ONE undo step.
    fn snapshot_tagged(&mut self, tag: &'static str) {
        if self.last_snap_tag == Some(tag) {
            return;
        }
        self.snapshot();
        self.last_snap_tag = Some(tag);
    }

    /// The ONLY way `selected` should change. Clamped to the live layer
    /// count: a stale index (layer removed under it, doc replaced) must
    /// degrade to "nothing selected", never crash a later render. Debug
    /// builds log the clamp so the leaking call site can be found.
    fn select(&mut self, i: Option<usize>) {
        let clamped = i.filter(|x| *x < self.doc.layers.len());
        if cfg!(debug_assertions) && clamped != i {
            eprintln!(
                "chonk: dropped stale layer index {i:?} (doc has {} layers)\n{}",
                self.doc.layers.len(),
                std::backtrace::Backtrace::force_capture()
            );
        }
        self.selected = clamped;
    }

    /// Drop every index-keyed view field that no longer points at a real
    /// layer. Call after ANY change to the layer count (remove, doc
    /// replacement, undo/redo): these are view fields, and undo swaps
    /// whole Documents, so an index cached here can outlive its layer.
    fn sync_layer_state(&mut self) {
        let n = self.doc.layers.len();
        let live = |i: usize| i < n;
        self.selected = self.selected.filter(|i| live(*i));
        self.drag = self.drag.filter(|(i, _, _)| live(*i));
        self.arrow_drag = self.arrow_drag.filter(|(i, _)| live(*i));
        self.resize_drag = self.resize_drag.filter(|(i, _, _)| live(*i));
        self.pending_bubble_aim = self.pending_bubble_aim.filter(|i| live(*i));
        if self
            .face_cache
            .as_ref()
            .is_some_and(|(li, _, _)| !live(*li))
        {
            self.face_cache = None;
        }
        if self.edit_mode && self.selected.is_none() {
            // The text-edit session belongs to one layer: if that layer is
            // gone, its (text, caret) history must go with it.
            self.edit_mode = false;
            self.text_undo.clear();
            self.text_redo.clear();
        }
    }

    fn undo(&mut self) {
        if let Some(prev) = self.undo_stack.pop() {
            self.redo_stack.push(self.doc.clone());
            self.doc = prev;
            self.after_history_change();
        }
    }

    fn redo(&mut self) {
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack.push(self.doc.clone());
            self.doc = next;
            self.after_history_change();
        }
    }

    fn after_history_change(&mut self) {
        self.edit_mode = false;
        self.drag = None;
        self.sync_layer_state();
        self.recomposite();
    }

    fn delete_layer(&mut self) {
        if let Some(i) = self.selected {
            if i < self.doc.layers.len() {
                self.snapshot();
                self.doc.layers.remove(i);
                self.select(None);
                self.sync_layer_state();
                self.recomposite();
            }
        }
    }

    fn nudge(&mut self, dx: f32, dy: f32) {
        if let Some(i) = self.selected {
            self.snapshot_tagged("nudge");
            if let Some(l) = self.doc.layers.get_mut(i) {
                l.transform.x += dx;
                l.transform.y += dy;
            }
            self.clamp_layer_pos(i);
            self.recomposite();
        }
    }

    /// Keep a layer on the canvas: fully inside when it fits; when it is
    /// larger than the document it can still slide, but the canvas must stay
    /// covered by it (x in [docw - w, 0]).
    fn clamp_layer_pos(&mut self, i: usize) {
        let Some((w0, h0)) = self.layer_size(i) else {
            return;
        };
        let (docw, doch) = (self.doc.width as f32, self.doc.height as f32);
        if let Some(l) = self.doc.layers.get_mut(i) {
            let (sx, sy) = (l.transform.scale.max(0.01), l.transform.sy().max(0.01));
            let (w, h) = (w0 * sx, h0 * sy);
            l.transform.x = l
                .transform
                .x
                .clamp((docw - w).min(0.0), (docw - w).max(0.0));
            l.transform.y = l
                .transform
                .y
                .clamp((doch - h).min(0.0), (doch - h).max(0.0));
        }
    }

    /// Untransformed layer size in document pixels (text uses the render
    /// cache, so this is cheap for unchanged layers).
    fn layer_size(&mut self, i: usize) -> Option<(f32, f32)> {
        layer_size_of(&self.doc, &mut self.renderer, i)
    }

    /// Topmost visible layer whose (scaled) box contains the document point.
    fn hit_test(&mut self, dx: f32, dy: f32) -> Option<usize> {
        self.hit_stack(dx, dy).first().copied()
    }

    /// All visible layers whose (scaled) box contains the point, top first.
    fn hit_stack(&mut self, dx: f32, dy: f32) -> Vec<usize> {
        let mut out = Vec::new();
        for i in (0..self.doc.layers.len()).rev() {
            if !self.doc.layers[i].visible {
                continue;
            }
            let l = &self.doc.layers[i];
            let (tx, ty, scale) = (l.transform.x, l.transform.y, l.transform.scale);
            let sy = l.transform.sy();
            // layer_size needs &mut self; copy the transform out first.
            let Some((w, h)) = self.layer_size_checked(i) else {
                continue;
            };
            let s = scale.max(0.01);
            let sy = sy.max(0.01);
            if dx >= tx && dx <= tx + w * s && dy >= ty && dy <= ty + h * sy {
                out.push(i);
            }
        }
        out
    }

    /// Tab / Shift+Tab: cycle selection through the layer stack (wrapping).
    fn cycle_layer(&mut self, dir: i32) {
        let n = self.doc.layers.len();
        if n == 0 {
            return;
        }
        let next = match self.selected {
            Some(i) => {
                let j = if dir > 0 { i + 1 } else { i + n - 1 };
                Some(j % n)
            }
            None => Some(n - 1),
        };
        self.select(next);
        self.edit_mode = false;
    }

    fn layer_size_checked(&mut self, i: usize) -> Option<(f32, f32)> {
        if i < self.doc.layers.len() {
            self.layer_size(i)
        } else {
            None
        }
    }

    /// Window pixel -> document pixel (canvas is a centered square).
    fn to_doc(&self, wx: f32, wy: f32) -> (f32, f32) {
        let s = self.doc.width as f32 / self.view_size.0.max(1.0);
        let sy = self.doc.height as f32 / self.view_size.1.max(1.0);
        (
            (wx - self.view_origin.0) * s,
            (wy - self.view_origin.1) * sy,
        )
    }

    /// Doc-space rect (x0,y0,x1,y1) of the selected text caption's box.
    fn caption_box(&mut self) -> Option<(f32, f32, f32, f32)> {
        let i = self.selected?;
        if !matches!(
            self.doc.layers[i].kind,
            LayerKind::Text { .. }
                | LayerKind::Bubble { .. }
                | LayerKind::Image { .. }
                | LayerKind::AnimatedImage { .. }
                | LayerKind::Svg { .. }
        ) {
            return None;
        }
        let (w, h) = self.layer_size(i)?;
        let l = &self.doc.layers[i];
        let (sx, sy) = (l.transform.scale.max(0.01), l.transform.sy().max(0.01));
        Some((
            l.transform.x,
            l.transform.y,
            l.transform.x + w * sx,
            l.transform.y + h * sy,
        ))
    }

    /// Window-px corners of the selected caption's box (handles are drawn
    /// and hit-tested at constant window size, so zoom/canvas size never
    /// changes how grabbable they are).
    fn caption_handles(&mut self) -> Option<[(f32, f32); 4]> {
        let (x0, y0, x1, y1) = self.caption_box()?;
        let disp = self.view_disp;
        let (ox, oy) = self.view_origin;
        Some([
            (ox + x0 * disp, oy + y0 * disp),
            (ox + x1 * disp, oy + y0 * disp),
            (ox + x0 * disp, oy + y1 * disp),
            (ox + x1 * disp, oy + y1 * disp),
        ])
    }

    fn frame_delay_ms(&self) -> u64 {
        self.doc
            .layers
            .iter()
            .find_map(|l| match &l.kind {
                LayerKind::AnimatedImage { image } => {
                    Some(image.delays_ms[self.frame % image.delays_ms.len()] as u64)
                }
                _ => None,
            })
            .unwrap_or(100)
            .max(20)
    }

    fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        self.playing = playing;
        if !playing {
            self.recomposite();
            return;
        }
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                let Some(delay) = this
                    .update(cx, |v, _cx| {
                        if v.playing {
                            Some(v.frame_delay_ms())
                        } else {
                            None
                        }
                    })
                    .ok()
                    .flatten()
                else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                let _ = this.update(cx, |v, cx| {
                    if v.playing {
                        v.frame += 1;
                        v.recomposite();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Bounding rect (doc coords, padded) of layer i; None if unknown.
    /// Rotation falls back to the bbox diagonal (conservative). Text
    /// metrics come from layout only — rasterizing here would put a
    /// multi-MB glyph render on the UI thread every keystroke.
    fn layer_doc_rect(&mut self, i: usize) -> Option<(f32, f32, f32, f32)> {
        let l = self.doc.layers.get(i)?;
        let (w, h) = match &l.kind {
            LayerKind::Text { text, style } => self.renderer.text.layout_size(text, style)?,
            _ => layer_size_of(&self.doc, &mut self.renderer, i)?,
        };
        let (sx, sy) = (l.transform.scale.max(0.0), l.transform.sy().max(0.0));
        let (w, h) = if l.transform.rotation_deg != 0.0 {
            let d = ((w * sx) * (w * sx) + (h * sy) * (h * sy)).sqrt();
            (d, d)
        } else {
            (w * sx, h * sy)
        };
        Some((
            l.transform.x - 2.0,
            l.transform.y - 2.0,
            l.transform.x + w + 2.0,
            l.transform.y + h + 2.0,
        ))
    }

    /// The rect a layer actually PAINTS at document position (x, y),
    /// including overhang that lives outside its box: a bubble's tail
    /// (aim_bubble points it well past the box) and an arrow's curve and
    /// stroke caps. Move-type invalidation must use this — a box-only rect
    /// leaves the vacated overhang painted on the canvas (drag smearing).
    fn layer_paint_rect(&mut self, i: usize, x: f32, y: f32) -> Option<(f32, f32, f32, f32)> {
        let l = self.doc.layers.get(i)?;
        let (sx, sy) = (l.transform.scale.max(0.01), l.transform.sy().max(0.01));
        let (lx0, ly0, lx1, ly1) = match &l.kind {
            LayerKind::Bubble { w, h, tail, .. } => {
                let (mx, my, mw, mh) = chonk_core::bubble::bubble_sprite_rect(*w, *h, *tail);
                (mx, my, mx + mw, my + mh)
            }
            LayerKind::Arrow {
                kind,
                x1,
                y1,
                x2,
                y2,
                ctrl,
                width,
                ..
            } => {
                let (mx, my, mw, mh) =
                    chonk_core::arrow::arrow_bounds(*kind, *x1, *y1, *x2, *y2, *ctrl, *width);
                (mx, my, mx + mw, my + mh)
            }
            LayerKind::Text { style, .. } => {
                let (w0, h0) = layer_size_of(&self.doc, &mut self.renderer, i)?;
                // Stroke and shadow bleed past the layout box.
                let mut pad = 2.0;
                if let Some((_, sw)) = style.stroke {
                    pad += sw;
                }
                if let Some(sh) = &style.shadow {
                    pad += sh.blur + sh.dx.abs().max(sh.dy.abs());
                }
                (-pad, -pad, w0 + pad, h0 + pad)
            }
            _ => {
                let (w0, h0) = layer_size_of(&self.doc, &mut self.renderer, i)?;
                (-2.0, -2.0, w0 + 2.0, h0 + 2.0)
            }
        };
        let (rx0, ry0, rx1, ry1) = (x + lx0 * sx, y + ly0 * sy, x + lx1 * sx, y + ly1 * sy);
        if l.transform.rotation_deg == 0.0 {
            return Some((rx0, ry0, rx1, ry1));
        }
        // Rotation is about the layer origin: rotate the corners, take the bbox.
        let rad = l.transform.rotation_deg.to_radians();
        let (cs, sn) = (rad.cos(), rad.sin());
        let (mut mnx, mut mny, mut mxx, mut mxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (cx, cy) in [
            (lx0 * sx, ly0 * sy),
            (lx1 * sx, ly0 * sy),
            (lx0 * sx, ly1 * sy),
            (lx1 * sx, ly1 * sy),
        ] {
            let (px, py) = (x + cx * cs - cy * sn, y + cx * sn + cy * cs);
            mnx = mnx.min(px);
            mny = mny.min(py);
            mxx = mxx.max(px);
            mxy = mxy.max(py);
        }
        Some((mnx, mny, mxx, mxy))
    }

    /// Invalidate the union of a layer's old and new rects (text edits:
    /// only the caption's neighborhood needs recompositing, not the whole
    /// canvas — the big win at large font sizes).
    fn invalidate_caption_edit(&mut self, i: usize, old: Option<(f32, f32, f32, f32)>) {
        match (old, self.layer_doc_rect(i)) {
            (Some((x0, y0, x1, y1)), Some((a0, b0, a1, b1))) => {
                self.invalidate_region(x0.min(a0), y0.min(b0), x1.max(a1), y1.max(b1));
            }
            _ => self.invalidate(),
        }
    }

    /// Full recomposite requested; actual work happens once in render().
    fn invalidate(&mut self) {
        self.dirty = true;
        self.dirty_region = None;
    }

    /// Mark a document-space rect dirty (union-accumulated until the frame).
    fn invalidate_region(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.dirty = true;
        match &mut self.dirty_region {
            Some((ax0, ay0, ax1, ay1)) => {
                *ax0 = ax0.min(x0);
                *ay0 = ay0.min(y0);
                *ax1 = ax1.max(x1);
                *ay1 = ay1.max(y1);
            }
            None => self.dirty_region = Some((x0, y0, x1, y1)),
        }
    }

    /// Selected layer is editable text?
    fn selected_text(&self) -> Option<&str> {
        let i = self.selected?;
        match &self.doc.layers.get(i)?.kind {
            LayerKind::Text { text, .. } | LayerKind::Bubble { text, .. } => Some(text),
            _ => None,
        }
    }

    fn edit_caption(&mut self, window: &mut Window) {
        let len = self.selected_text().map(|t| t.len());
        if let Some(len) = len {
            // One undo step per editing session, not per keystroke.
            self.snapshot();
            self.text_undo.clear();
            self.text_redo.clear();
            self.last_text_edit = None;
            self.caret_pos = len;
            self.edit_mode = true;
        }
    }

    /// Text-batch bookkeeping: snapshot the caption at batch boundaries
    /// only, so undo steps back over whole bursts (a typed word, a held
    /// backspace), not single keystrokes. `is_insert` distinguishes
    /// typing from deleting; a >600ms gap or a kind flip starts a batch.
    fn begin_text_batch(&mut self, is_insert: bool) {
        let Some(i) = self.selected else { return };
        let now = std::time::Instant::now();
        let fresh = match self.last_text_edit {
            Some((t, was_insert)) => {
                was_insert != is_insert || now.duration_since(t) > Duration::from_millis(600)
            }
            None => true,
        };
        self.last_text_edit = Some((now, is_insert));
        if fresh {
            if let Some(LayerKind::Text { text, .. } | LayerKind::Bubble { text, .. }) =
                self.doc.layers.get(i).map(|l| &l.kind)
            {
                self.text_undo.push((text.clone(), self.caret_pos));
                self.text_redo.clear();
                if self.text_undo.len() > 128 {
                    self.text_undo.remove(0);
                }
            }
        }
    }

    /// Ctrl+Z while editing: undo one text batch in the caption only.
    /// Deliberately does NOT touch the canvas undo stack or the layer.
    fn undo_text(&mut self) {
        let Some(i) = self.selected else { return };
        let Some((prev, caret)) = self.text_undo.pop() else {
            return;
        };
        let old_rect = self.layer_doc_rect(i);
        if let Some(LayerKind::Text { text, .. } | LayerKind::Bubble { text, .. }) =
            self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            self.text_redo.push((text.clone(), self.caret_pos));
            *text = prev;
            self.caret_pos = caret.min(text.len());
            // Next edit must start a fresh batch, not merge into the
            // undone one.
            self.last_text_edit = None;
            self.invalidate_caption_edit(i, old_rect);
        }
    }

    fn redo_text(&mut self) {
        let Some(i) = self.selected else { return };
        let Some((next, caret)) = self.text_redo.pop() else {
            return;
        };
        let old_rect = self.layer_doc_rect(i);
        if let Some(LayerKind::Text { text, .. }) = self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            self.text_undo.push((text.clone(), self.caret_pos));
            *text = next;
            self.caret_pos = caret.min(text.len());
            self.last_text_edit = None;
            self.invalidate_caption_edit(i, old_rect);
        }
    }

    /// Caret geometry (x, y_top, height) in DOCUMENT coords for the caption
    /// being edited; None if unavailable (falls back to text-box edge).
    fn caret_doc_geom(&mut self) -> Option<(f32, f32, f32)> {
        if !self.edit_mode {
            return None;
        }
        let i = self.selected?;
        let kind = self.doc.layers.get(i).map(|l| l.kind.clone())?;
        // Bubbles render their text centered inside the box; the caret
        // geometry must account for that inner offset.
        let (text, style, ix, iy) = match &kind {
            LayerKind::Text { text, style } => (text.clone(), style.clone(), 0.0f32, 0.0f32),
            LayerKind::Bubble {
                text,
                style,
                kind,
                w,
                h,
                ..
            } => {
                let (ts, _rt, tx, ty) = chonk_core::bubble::inner_text_layout(
                    &mut self.texts,
                    *kind,
                    text,
                    style,
                    *w,
                    *h,
                )?;
                (text.clone(), ts, tx, ty)
            }
            _ => return None,
        };
        let (lx, ly, s) = self
            .doc
            .layers
            .get(i)
            .map(|l| (l.transform.x, l.transform.y, l.transform.scale.max(0.01)))
            .unwrap_or((0.0, 0.0, 1.0));
        let (x, y_top, h) = self.texts.caret_geometry(&text, &style, self.caret_pos)?;
        Some((lx + (ix + x) * s, ly + (iy + y_top) * s, h * s))
    }

    /// Move the caret to the glyph nearest a document-space point.
    fn position_caret_at(&mut self, doc_x: f32, doc_y: f32) {
        let Some(i) = self.selected else { return };
        let kind = match self.doc.layers.get(i).map(|l| l.kind.clone()) {
            Some(k) => k,
            None => return,
        };
        let (text, style, ix, iy) = match &kind {
            LayerKind::Text { text, style } => (text.clone(), style.clone(), 0.0f32, 0.0f32),
            LayerKind::Bubble {
                text,
                style,
                kind,
                w,
                h,
                ..
            } => {
                match chonk_core::bubble::inner_text_layout(
                    &mut self.texts,
                    *kind,
                    text,
                    style,
                    *w,
                    *h,
                ) {
                    Some((ts, _rt, tx, ty)) => (text.clone(), ts, tx, ty),
                    None => (text.clone(), style.clone(), 0.0, 0.0),
                }
            }
            _ => return,
        };
        let (lx, ly, s) = self
            .doc
            .layers
            .get(i)
            .map(|l| (l.transform.x, l.transform.y, l.transform.scale.max(0.01)))
            .unwrap_or((0.0, 0.0, 1.0));
        if let Some(idx) =
            self.texts
                .hit_byte(&text, &style, (doc_x - lx) / s - ix, (doc_y - ly) / s - iy)
        {
            self.caret_pos = floor_char_boundary(&text, idx.min(text.len()));
        }
    }

    /// Zoom by an adaptive factor (gentler at high magnification), anchored
    /// at the canvas center. The canvas center is 12 + ew/2 + pan — it does
    /// not depend on side — so center-anchored zoom needs no pan change.
    fn zoom_at_center(&mut self, zoom_in: bool) {
        // Constant multiplicative step so =/- pairs cancel exactly.
        // (The adaptive taper belongs on the wheel, where pixel deltas
        // compound; on discrete key presses it caused net zoom-in drift.)
        let factor = 1.25f32;
        self.zoom = if zoom_in {
            (self.zoom * factor).clamp(0.1, 8.0)
        } else {
            (self.zoom / factor).clamp(0.1, 8.0)
        };
    }

    fn finish_edit(&mut self, window: &mut Window) {
        self.edit_mode = false;
        self.prune_empty_caption();
    }

    /// An emptied caption is a ghost: remove the layer entirely.
    fn prune_empty_caption(&mut self) {
        if let Some(i) = self.selected {
            let empty = self.doc.layers.get(i).is_some_and(|l| {
                matches!(&l.kind, LayerKind::Text { text, .. } | LayerKind::Bubble { text, .. } if text.trim().is_empty())
            });
            if empty {
                self.doc.layers.remove(i);
                self.select(None);
                self.edit_mode = false;
                self.sync_layer_state();
                self.invalidate();
            }
        }
    }

    /// Queue an export job; encoding + file write happen on the worker.
    fn export(&mut self, fmt: &str, window: &mut Window) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // Default export folder: ~/Pictures/Chonk (USERPROFILE on Windows;
        // PathBuf::join keeps the separators right on both).
        let dir = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|h| std::path::PathBuf::from(h).join("Pictures").join("Chonk"))
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join(format!("chonk-{ts}.{fmt}"));
        self.export_to(&path, fmt);
    }

    /// Export to an explicit path (dialog save-as). Format from the caller.
    fn export_to(&mut self, path: &std::path::Path, fmt: &str) {
        let path = path.display().to_string();
        self.seq += 1;
        let frame = if self.playing { self.frame } else { 0 };
        let job = RenderJob {
            seq: self.seq,
            doc: self.doc.clone(),
            frame,
            region: None,
            export: Some((path.clone(), fmt.to_string())),
            scale: 1.0,
        };
        if self.job_tx.send(job).is_ok() {
            self.busy = true;
            self.status = Some(format!("exporting {path}…"));
        }
    }

    /// Portal file dialogs (rfd/xdg-portal): run on a background thread so
    /// the UI never blocks while the picker is open.
    fn open_dialog(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        cx.spawn(async move |_this, cx: &mut AsyncApp| {
            let picked = cx
                .background_executor()
                .spawn(async {
                    rfd::FileDialog::new()
                        .set_title("Chonk — open image or document")
                        .add_filter(
                            "Images & documents",
                            &["png", "jpg", "jpeg", "webp", "gif", "svg", "bmp", "chonk"],
                        )
                        .pick_file()
                })
                .await;
            let Some(p) = picked else { return };
            let _ = me.update(cx, |v, cx| {
                v.snapshot();
                match load_path(&mut v.doc, &p.to_string_lossy()) {
                    Ok(idx) => {
                        v.select(idx);
                        v.recomposite();
                        v.status = Some(format!("opened {}", p.display()));
                    }
                    Err(e) => v.status = Some(format!("open failed: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_dialog(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let doc = self.doc.clone();
        cx.spawn(async move |_this, cx: &mut AsyncApp| {
            let picked = cx
                .background_executor()
                .spawn(async {
                    rfd::FileDialog::new()
                        .set_title("Chonk — save as")
                        .set_file_name("chonk.chonk")
                        .add_filter("Chonk document", &["chonk"])
                        .add_filter("PNG", &["png"])
                        .add_filter("JPEG", &["jpg", "jpeg"])
                        .add_filter("WebP", &["webp"])
                        .add_filter("GIF (animated)", &["gif"])
                        .save_file()
                })
                .await;
            let Some(p) = picked else { return };
            // .chonk = the full editable document (serialized off the UI
            // thread); anything else is an image export via the worker.
            if p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                == Some("chonk".to_string())
            {
                let path = p.clone();
                let msg = match cx
                    .background_executor()
                    .spawn(async move { chonk_core::save::save_chonk(&doc, &path) })
                    .await
                {
                    Ok(()) => format!("saved {}", p.display()),
                    Err(e) => format!("save failed: {e}"),
                };
                let _ = me.update(cx, |v, cx| {
                    v.status = Some(msg);
                    cx.notify();
                });
                return;
            }
            let fmt = match p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("png")
                .to_ascii_lowercase()
                .as_str()
            {
                "jpg" | "jpeg" => "jpg",
                "webp" => "webp",
                "gif" => "gif",
                _ => "png",
            };
            let _ = me.update(cx, |v, cx| {
                v.export_to(&p, fmt);
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_char(&mut self) {
        if let Some(i) = self.selected {
            let pos = self
                .caret_pos
                .min(self.selected_text().map_or(0, |t| t.len()));
            if pos == 0 {
                return;
            }
            self.begin_text_batch(false);
            let old_rect = self.layer_doc_rect(i);
            if let Some(LayerKind::Text { text, .. } | LayerKind::Bubble { text, .. }) =
                self.doc.layers.get_mut(i).map(|l| &mut l.kind)
            {
                let prev = floor_char_boundary(text, pos - 1);
                let prev = if prev == pos {
                    prev.saturating_sub(1)
                } else {
                    prev
                };
                if text.is_char_boundary(prev) {
                    text.remove(prev);
                    self.caret_pos = prev;
                    self.invalidate_caption_edit(i, old_rect);
                }
            }
        }
        // NOTE: no pruning here — an empty caption mid-edit is still being
        // typed into; pruning happens when editing ENDS (finish_edit or
        // clicking away).
    }

    fn recomposite(&mut self) {
        self.invalidate();
    }
}

/// chonk-core premultiplied-RGBA pixmap -> gpui RenderImage.
/// gpui-pre 0.3.13 expects **BGRA** frames (its own decoders swap RGBA->BGR
/// before upload; see platform.rs decode_static_image_from_decoder), so swap
/// R/B here. (0.3.10 consumed RGBA directly — re-check on every gpui bump.)
fn render_image_from_pixmap(pm: &sk::Pixmap) -> RenderImage {
    let mut buf = pm.data().to_vec();
    for pixel in buf.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let img =
        image::RgbaImage::from_raw(pm.width(), pm.height(), buf).expect("buffer sized to pixmap");
    let frame = image::Frame::new(img);
    RenderImage::new(smallvec::smallvec![frame])
}

impl EntityInputHandler for MemeView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.picker.is_some() {
            return None;
        }
        let t = self.selected_text()?.to_string();
        adjusted.replace(range.clone());
        Some(t.get(range)?.to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        // v1: caret-at-end append model, no selection.
        None
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _marked_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // v1: no inline IME marking; commit composed text as a normal insert.
        self.replace_text_in_range(range, text, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        _element_bounds: Bounds<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<gpui::Pixels>> {
        None // no IME candidate window to position
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None // v1: caret stays at text end (no click-to-position)
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Picker search field owns the keyboard while it is open: the same
        // ElementInputHandler feeds both surfaces; the picker is a simple
        // append + backspace model (caret always at the end).
        if let Some(pk) = &mut self.picker {
            if let Some(r) = range {
                let end = pk.query.len().min(r.end);
                pk.query
                    .replace_range(pk.query.len().min(r.start)..end, text);
            } else {
                pk.query.push_str(text);
            }
            cx.notify();
            return;
        }
        if !self.edit_mode || text.is_empty() {
            return;
        }
        self.begin_text_batch(true);
        if let Some(i) = self.selected {
            let old_rect = self.layer_doc_rect(i);
            if let Some(LayerKind::Text { text: t, .. } | LayerKind::Bubble { text: t, .. }) =
                self.doc.layers.get_mut(i).map(|l| &mut l.kind)
            {
                match range {
                    Some(r) => {
                        let start = floor_char_boundary(t, r.start.min(t.len()));
                        let end = ceil_char_boundary(t, r.end.max(start).min(t.len()));
                        t.replace_range(start..end, text);
                        self.caret_pos = start + text.len();
                    }
                    None => {
                        let at = self.caret_pos.min(t.len());
                        let at = floor_char_boundary(t, at);
                        t.insert_str(at, text);
                        self.caret_pos = at + text.len();
                    }
                }
                self.invalidate_caption_edit(i, old_rect);
                cx.notify();
            }
        }
    }
}

impl Render for MemeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Invariant guard: index-keyed view state must point at live
        // layers before anything reads it this frame.
        self.sync_layer_state();
        // Retire the previous canvas texture from the sprite atlas the
        // moment a newer composite replaces it.
        let new_id = self.composited.as_ref().map(|c| c.id);
        if self.atlas_keep.as_ref().map(|k| k.id) != new_id {
            if let Some(old) = self.atlas_keep.take() {
                _window.drop_image(old).ok();
            }
            self.atlas_keep = self.composited.clone();
        }
        // Window focus loss swallows the eventual mouse-up: drop every
        // in-flight drag so refocusing never resumes a stale gesture.
        if !_window.is_window_active()
            && (self.drag.is_some()
                || self.pan_drag.is_some()
                || self.resize_drag.is_some()
                || self.arrow_drag.is_some())
        {
            self.drag = None;
            self.pan_drag = None;
            self.resize_drag = None;
            self.arrow_drag = None;
            self.snap_guides.clear();
            self.cursor_bucket = 0;
            // A file drag cancelled/ended while we were away leaves
            // stale stage-1/2 highlights otherwise.
            if self.file_drag_active || self.file_hover_slot.is_some() {
                self.file_drag_active = false;
                self.file_hover_slot = None;
                if self
                    .status
                    .as_deref()
                    .is_some_and(|st| st.starts_with("file drag:"))
                {
                    self.status = None;
                }
            }
        }
        // Send at most one composite job per frame to the render worker;
        // rasterization never happens on the UI thread.
        if self.dirty && !self.in_flight {
            let frame = if self.playing { self.frame } else { 0 };
            self.seq += 1;
            // Preview resolution: when the canvas displays smaller than the
            // document, composite at display size (dirty-region path is
            // full-res only). Mirror render()'s side math below.
            let ew = _window.bounds().size.width / px(1.0) - 24.0 - GAP - PANEL_W;
            let eh = _window.bounds().size.height / px(1.0) - 24.0 - 30.0; // -status bar+gap
            let (dw, dh) = (self.doc.width as f32, self.doc.height as f32);
            let fit = (ew / dw).min(eh / dh).max(0.01);
            let scale = (fit * self.zoom).min(1.0).max(0.05);
            let region = if scale < 0.999 {
                self.dirty_region = None;
                None
            } else {
                self.dirty_region.take()
            };
            // Region path pays sub-doc construction; only worth it while
            // the region is a minority of the canvas.
            let region = region.filter(|(x0, y0, x1, y1)| {
                (x1 - x0).max(0.0) * (y1 - y0).max(0.0)
                    < 0.6 * self.doc.width as f32 * self.doc.height as f32
            });
            let job = RenderJob {
                seq: self.seq,
                doc: self.doc.clone(),
                frame,
                region,
                export: None,
                scale,
            };
            if self.job_tx.send(job).is_ok() {
                self.in_flight = true;
                self.dirty = false;
            }
        }
        let image = self.composited.clone();
        let b = _window.bounds();
        let th = if self.dark { &DARK } else { &LIGHT };
        // Canvas element sits inside p_3 padding (12px) and shares the row
        // with the layer panel (PANEL_W + GAP). The image is a centered
        // square within the remaining area. Mirror the paint closure's math
        // so mouse->doc mapping and hit-testing line up with what is drawn.
        let ew = b.size.width / px(1.0) - 24.0 - GAP - PANEL_W;
        let eh = b.size.height / px(1.0) - 24.0 - 30.0; // -status bar+gap
        let (dw, dh) = (self.doc.width as f32, self.doc.height as f32);
        let fit = (ew / dw).min(eh / dh).max(0.01);
        let disp = fit * self.zoom;
        let (vw, vh) = (dw * disp, dh * disp);
        self.view_size = (vw, vh);
        self.view_disp = disp;
        self.view_origin = (
            12.0 + (ew - vw) / 2.0 + self.pan.0,
            12.0 + (eh - vh) / 2.0 + self.pan.1,
        );
        let (vw_px, vh_px) = (px(vw), px(vh));
        let origin_px = point(px(self.view_origin.0), px(self.view_origin.1));

        // Effective font sizes for the panel tags: fit_box auto-fit shrinks
        // the rendered size below style.font_size, so the requested size
        // (e.g. 994pt) can look absurd next to what's on screen.
        self.font_sizes = {
            let doc = &self.doc;
            let r = &mut self.renderer;
            doc.layers
                .iter()
                .map(|l| match &l.kind {
                    LayerKind::Text { text, style } => {
                        r.text.render(text, style).map(|rt| rt.font_size)
                    }
                    LayerKind::Bubble {
                        text,
                        style,
                        kind,
                        w,
                        h,
                        ..
                    } => {
                        let ts = chonk_core::bubble::inner_text_layout(
                            &mut r.text,
                            *kind,
                            text,
                            style,
                            *w,
                            *h,
                        )
                        .map(|(ts, _, _, _)| ts)
                        .unwrap_or_else(|| style.clone());
                        r.text.render(text, &ts).map(|rt| rt.font_size)
                    }
                    _ => None,
                })
                .collect()
        };

        // Selection outline in document coords (converted to window px in the
        // paint closure); recomputed lazily is fine — selection changes rarely.
        // Stored slot frames (template fill targets): dashed outlines so
        // the letterbox target is visible while filling.
        let slot_boxes: Vec<(usize, f32, f32)> = self
            .doc
            .layers
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                l.slot_box.is_some() && l.visible && matches!(l.kind, LayerKind::Image { .. })
            })
            .map(|(i, l)| (i, l.slot_box.unwrap().0, l.slot_box.unwrap().1))
            .collect();
        // layer_size needs &mut self, so the transform math runs after
        // the immutable pass above.
        let mut slot_rects: Vec<(f32, f32, f32, f32)> = Vec::new();
        for (i, bw, bh) in slot_boxes {
            if let Some((w0, h0)) = self.layer_size(i) {
                let l = &self.doc.layers[i];
                let (sx, sy) = (l.transform.scale.max(0.01), l.transform.sy().max(0.01));
                // Frame top-left = image top-left minus centering offset.
                slot_rects.push((
                    l.transform.x - (bw - w0 * sx) * 0.5,
                    l.transform.y - (bh - h0 * sy) * 0.5,
                    bw,
                    bh,
                ));
            }
        }
        // Selected arrow endpoints (doc coords) for the handle squares.
        let arrow_pts: Option<Vec<(f32, f32)>> = self.selected.and_then(|i| {
            let Some(l) = self.doc.layers.get(i) else {
                return None;
            };
            match &l.kind {
                LayerKind::Arrow {
                    kind,
                    x1,
                    y1,
                    x2,
                    y2,
                    ctrl,
                    ..
                } => {
                    let t = &l.transform;
                    let sc = t.scale.max(0.01);
                    let mut pts = vec![
                        (t.x + x1 * sc, t.y + y1 * sc),
                        (t.x + x2 * sc, t.y + y2 * sc),
                    ];
                    if *kind == chonk_core::ArrowKind::Curved {
                        pts.push((t.x + ctrl.0 * sc, t.y + ctrl.1 * sc));
                    }
                    Some(pts)
                }
                _ => None,
            }
        });
        let sel_rect = self.selected.and_then(|i| {
            // Bounds-checked up front: layer_size needs &mut self, so the
            // borrow order below can't re-check.
            if self.doc.layers.get(i).is_none() {
                return None;
            }
            let (w, h) = self.layer_size(i)?;
            let l = &self.doc.layers[i];
            let (sx, sy) = (l.transform.scale.max(0.01), l.transform.sy().max(0.01));
            Some((l.transform.x, l.transform.y, w * sx, h * sy))
        });
        // Kinds that get corner resize handles (drawn + grabbed + cursor).
        let sel_resizable = self.selected.map_or(false, |i| {
            matches!(
                self.doc.layers[i].kind,
                LayerKind::Text { .. }
                    | LayerKind::Bubble { .. }
                    | LayerKind::Image { .. }
                    | LayerKind::AnimatedImage { .. }
                    | LayerKind::Svg { .. }
            )
        });

        // Caret geometry (doc coords) for the caption being edited;
        // None falls back to painting at the text box's right edge.
        let caret_geom = self.caret_doc_geom();

        // gpui routes mouse-up to the hitbox under the cursor: a drag
        // released anywhere outside the canvas (sidebar, status bar,
        // padding) would otherwise stay live. The root catches them all;
        // the canvas's own handler runs first and this is idempotent.
        let end_drag = cx.listener(|this: &mut MemeView, _: &MouseUpEvent, _, cx| {
            if this.drag.is_some()
                || this.pan_drag.is_some()
                || this.resize_drag.is_some()
                || this.arrow_drag.is_some()
            {
                this.drag = None;
                this.pan_drag = None;
                this.resize_drag = None;
                this.arrow_drag = None;
                this.snap_guides.clear();
                this.cursor_bucket = 0;
                cx.notify();
            }
        });
        div()
            .size_full()
            .on_mouse_up(MouseButton::Left, end_drag)
            .bg(rgb(th.bg))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
        div()
            .id("chonk-root")
            .key_context(if self.picker.is_some() {
                CHONK_PICKER_CTX
            } else if self.edit_mode {
                CHONK_EDIT_CTX
            } else {
                CHONK_CTX
            })
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &EditCaption, window, cx| {
                this.edit_caption(window);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FinishEdit, window, cx| {
                this.finish_edit(window);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InsertNewline, window, cx| {
                // Enter inserts a line break; only Escape (or clicking
                // away) leaves edit mode.
                this.replace_text_in_range(None, "\n", window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &DeleteChar, _window, cx| {
                this.delete_char();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CaretLeft, _window, cx| {
                if let Some(t) = this.selected_text() {
                    let pos = this.caret_pos.min(t.len());
                    this.caret_pos = if pos == 0 { 0 } else { floor_char_boundary(t, pos - 1) };
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CaretRight, _window, cx| {
                if let Some(t) = this.selected_text() {
                    this.caret_pos = ceil_char_boundary(t, (this.caret_pos + 1).min(t.len()));
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &UndoText, _window, cx| {
                this.undo_text();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &RedoText, _window, cx| {
                this.redo_text();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PasteText, window, cx| {
                // Ctrl+V while editing: insert the clipboard's text at the
                // caret (system clipboard; newlines kept for multi-line
                // captions, other control characters stripped).
                let Some(item) = cx.read_from_clipboard() else { return };
                let s: String = item
                    .entries
                    .iter()
                    .filter_map(|e| match e {
                        ClipboardEntry::String(cs) => Some(cs.text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let s: String = s
                    .chars()
                    .filter(|c| *c == '\n' || !c.is_control())
                    .collect();
                if !s.is_empty() {
                    this.replace_text_in_range(None, &s, window, cx);
                    this.status = Some(format!("pasted {} chars into caption", s.chars().count()));
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ExportPng, window, cx| {
                this.export("png", window);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ExportJpg, window, cx| {
                this.export("jpg", window);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ExportWebp, window, cx| {
                this.export("webp", window);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ExportGif, window, cx| {
                this.export("gif", window);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ResetView, _window, cx| {
                this.zoom = 1.0;
                this.pan = (0.0, 0.0);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _window, cx| {
                this.zoom_at_center(true);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _window, cx| {
                this.zoom_at_center(false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenFile, _window, cx| this.open_dialog(cx)))
            .on_action(cx.listener(|this, _: &SaveAs, _window, cx| this.save_dialog(cx)))
            .on_action(cx.listener(|this, _: &CycleUp, _window, cx| {
                this.cycle_layer(1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CycleDown, _window, cx| {
                this.cycle_layer(-1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _window, cx| {
                this.dark = !this.dark;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpacityUp, _window, cx| {
                this.adjust_opacity(0.05);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpacityDown, _window, cx| {
                this.adjust_opacity(-0.05);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FontSizeUp, _window, cx| {
                this.adjust_font_size(1.15);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FontSizeDown, _window, cx| {
                this.adjust_font_size(1.0 / 1.15);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &BlendPrev, _window, cx| {
                this.cycle_blend(-1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &BlendNext, _window, cx| {
                this.cycle_blend(1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleSlot, _window, cx| {
                this.toggle_slot();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ResizeCanvas, _window, cx| {
                this.resize_canvas_to_layer();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &LegibilityFix, _window, cx| {
                this.legibility_fix();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &AutoPlace, _window, cx| {
                this.auto_place();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ImpactMode, _window, cx| {
                this.impact_mode();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FryLayer, _window, cx| {
                this.fry_selected(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleQuote, _window, cx| {
                this.toggle_quote();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Undo, _window, cx| {
                this.undo();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Redo, _window, cx| {
                this.redo();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &AddText, window, cx| {
                this.add_text();
                    cx.notify();
            }))
            .on_action(cx.listener(|this, _: &AddArrow, _window, cx| {
                this.arm_arrow();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &AddBubble, _window, cx| {
                this.add_bubble();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &AimAtFace, _window, cx| {
                this.aim_at_face(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ClosePicker, _window, cx| {
                this.picker = None;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &QueryBackspace, _window, cx| {
                this.query_backspace();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PickFirst, _window, cx| {
                this.pick_first();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CopyLayer, _window, cx| {
                this.copy_layer();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Paste, _window, cx| {
                this.paste(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CancelPending, _window, cx| {
                if this.pending_text_place || this.pending_bubble_place || this.pending_arrow_place {
                    this.pending_text_place = false;
                    this.pending_bubble_place = false;
                    this.pending_arrow_place = false;
                    this.status = Some("placement cancelled".into());
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteLayer, _window, cx| {
                this.delete_layer();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NudgeUp, _window, cx| {
                this.nudge(0.0, -10.0);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NudgeDown, _window, cx| {
                this.nudge(0.0, 10.0);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NudgeLeft, _window, cx| {
                this.nudge(-10.0, 0.0);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NudgeRight, _window, cx| {
                this.nudge(10.0, 0.0);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &TogglePlay, window, cx| {
                let has_anim =
                    this.doc
                        .layers
                        .iter()
                        .any(|l| matches!(l.kind, LayerKind::AnimatedImage { .. }));
                if has_anim {
                    this.set_playing(!this.playing, cx);
                    cx.notify();
                }
            }))
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .gap_2()
            .child(
                div()
                    .id("canvas")
                    .flex_1()
                    .h_full()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        if this.picker.is_some() {
                            this.picker = None;
                            cx.notify();
                            return;
                        }
                        window.focus(&this.focus_handle, cx);
                        let (dx, dy) = this.to_doc(ev.position.x / px(1.0), ev.position.y / px(1.0));
                        // T armed: this click places the caption.
                        if this.pending_text_place {
                            this.place_text_at(dx, dy);
                            cx.notify();
                            return;
                        }
                        if this.pending_bubble_place {
                            this.place_bubble_at(dx, dy, cx);
                            cx.notify();
                            return;
                        }
                        if this.pending_arrow_place {
                            this.place_arrow_at(dx, dy);
                            cx.notify();
                            return;
                        }
                        // Topmost wins; Alt+click steps DOWN through the
                        // stack at this point (Illustrator/Inkscape style).
                        let stack = this.hit_stack(dx, dy);
                        let mut new_sel = if ev.modifiers.alt && !stack.is_empty() {
                            match this
                                .selected
                                .and_then(|cur| stack.iter().position(|&i| i == cur))
                            {
                                Some(p) => stack.get(p + 1).or(stack.first()).copied(),
                                None => stack.first().copied(),
                            }
                        } else {
                            stack.first().copied()
                        };
                        // Clicking away from an empty caption being edited:
                        // it is a ghost now — remove it. Clicking ON it
                        // (e.g. to drag it) keeps it alive.
                        if this.edit_mode && new_sel != this.selected {
                            let old = this.selected;
                            this.prune_empty_caption();
                            if this.selected.is_none() && old.is_some() {
                                // Layer removed: shift higher indices.
                                let old = old.unwrap();
                                new_sel = new_sel.map(|s| if s > old { s - 1 } else { s });
                            }
                        }
                        // Clicking the caption being edited positions the
                        // caret instead of dragging (exit editing to drag).
                        if this.edit_mode && new_sel == this.selected {
                            if let Some(i) = new_sel {
                                if matches!(
                                    this.doc.layers[i].kind,
                                    LayerKind::Text { .. } | LayerKind::Bubble { .. }
                                ) {
                                    this.position_caret_at(dx, dy);
                                    cx.notify();
                                    return;
                                }
                            }
                        }
                        // Corner handles on the selected caption: grab one
                        // (9px window radius, zoom-independent) to drag a fit
                        // box. The opposite corner anchors; text auto-fills.
                        if !this.edit_mode {
                            let grab = this.caption_handles().and_then(|hs| {
                                let wx = ev.position.x / px(1.0);
                                let wy = ev.position.y / px(1.0);
                                hs.iter().position(|(hx, hy)| {
                                    (wx - hx).hypot(wy - hy) <= 9.0
                                })
                            });
                            if let Some(corner) = grab {
                                let i = this.selected.unwrap();
                                let (x0, y0, x1, y1) = this.caption_box().unwrap();
                                // Anchor = opposite corner of the box.
                                let (ax, ay) = match corner {
                                    0 => (x1, y1),
                                    1 => (x0, y1),
                                    2 => (x1, y0),
                                    _ => (x0, y0),
                                };
                                // Grab offset: the corner keeps its position
                                // under the pointer instead of snapping to it.
                                let (cx0, cy0) = match corner {
                                    0 => (x0, y0),
                                    1 => (x1, y0),
                                    2 => (x0, y1),
                                    _ => (x1, y1),
                                };
                                let mdx = dx;
                                let mdy = dy;
                                this.snapshot();
                                // A plain caption becomes a box caption at
                                // grab time: adopt its current ink box
                                // FIRST, then raise the request so the fit
                                // search fills the box. Bumping the size
                                // without a box leaves the caption rendering
                                // at the ceiling — a 2000pt raster on every
                                // hover freezes the UI.
                                let adopt = if style_is_plain_text(&this.doc, i) {
                                    this.layer_size(i)
                                } else {
                                    None
                                };
                                if let Some(LayerKind::Text { style, .. }) =
                                    this.doc.layers.get_mut(i).map(|l| &mut l.kind)
                                {
                                    if let Some((w, h)) = adopt {
                                        style.fit_box = Some((w, h));
                                        style.max_width = Some(w);
                                    }
                                    style.font_size = 2000.0;
                                }
                                this.resize_drag = Some((i, (ax, ay), (cx0 - mdx, cy0 - mdy)));
                                cx.notify();
                                return;
                            }
                        }
                        // Selected arrow: grab an endpoint to re-aim it.
                        if let Some(i) = this.selected {
                            if this.arrow_endpoint_grab(dx, dy).is_some_and(|ep| {
                                this.snapshot();
                                this.arrow_drag = Some((i, ep));
                                true
                            }) {
                                cx.notify();
                                return;
                            }
                        }
                        if new_sel != this.selected {
                            this.select(new_sel);
                            this.edit_mode = false; // selection change ends editing
                        }
                        if let Some(layer) = this.selected {
                            this.drag_targets = snap_targets(&this.doc, &mut this.renderer, layer);
                            this.drag_free = this
                                .doc
                                .layers
                                .get(layer)
                                .map(|l| (l.transform.x, l.transform.y))
                                .unwrap_or((0.0, 0.0));
                            this.drag = Some((layer, ev.position.x / px(1.0), ev.position.y / px(1.0)));
                            this.drag_snapshotted = false;
                        } else {
                            // Empty canvas: drag pans the view (GPU-only, no
                            // recomposite).
                            this.pan_drag = Some((
                                ev.position.x / px(1.0),
                                ev.position.y / px(1.0),
                                this.pan,
                            ));
                        }
                        cx.notify();
                    }))
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                        let dy = match ev.delta {
                            ScrollDelta::Lines(p) => p.y,
                            ScrollDelta::Pixels(p) => p.y / px(18.0),
                        };
                        if dy == 0.0 {
                            return;
                        }
                        // Zoom speed falls off at high magnification: one
                        // notch is ~20% at 1x but only ~5% at 8x, which
                        // kills the jolt when deep-zoomed.
                        let speed = 0.18 / (1.0 + (this.zoom - 1.0).max(0.0) * 0.35);
                        let new_zoom = (this.zoom * (dy * speed).exp()).clamp(0.1, 8.0);
                        let k = new_zoom / this.zoom;
                        // Keep the point under the cursor anchored. origin =
                        // 12 + (ew - side)/2 + pan, so pan must absorb both
                        // the anchor shift AND the centering shift from the
                        // side change: dpan = (pos-origin)(1-k) + ds/2.
                        let cx_ = ev.position.x / px(1.0);
                        let cy_ = ev.position.y / px(1.0);
                        let (vw, vh) = this.view_size;
                        this.pan.0 += (cx_ - this.view_origin.0) * (1.0 - k) + vw * (k - 1.0) / 2.0;
                        this.pan.1 += (cy_ - this.view_origin.1) * (1.0 - k) + vh * (k - 1.0) / 2.0;
                        this.zoom = new_zoom;
                        // Resolution may have changed with zoom: refresh the
                        // composite at the new preview scale.
                        this.invalidate();
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        if this.track_file_drag(cx.has_active_drag()) {
                            cx.notify();
                        }
                        if cx.has_active_drag() && this.clear_slot_hover() {
                            cx.notify();
                        }
                        // Hover cursor bucket: pointing hand within the
                        // handle grab radius (constant window px, so the
                        // affordance matches at any zoom/canvas size).
                        let bucket = if this.resize_drag.is_some() {
                            2
                        } else if !this.edit_mode {
                            let wx = ev.position.x / px(1.0);
                            let wy = ev.position.y / px(1.0);
                            let on_caption = this
                                .caption_handles()
                                .is_some_and(|hs| hs.iter().any(|(hx, hy)| (wx - hx).hypot(wy - hy) <= 9.0));
                            let (adx, ady) = this.to_doc(wx, wy);
                            if on_caption || this.arrow_endpoint_grab(adx, ady).is_some() {
                                1
                            } else {
                                0
                            }
                        } else {
                            0
                        };
                        if bucket != this.cursor_bucket {
                            this.cursor_bucket = bucket;
                            cx.notify();
                        }
                        if let Some((layer, ep)) = this.arrow_drag {
                            let (dx, dy) =
                                this.to_doc(ev.position.x / px(1.0), ev.position.y / px(1.0));
                            let (sc, tx, ty) = this
                                .doc
                                .layers
                                .get(layer)
                                .map(|l| (l.transform.scale.max(0.01), l.transform.x, l.transform.y))
                                .unwrap_or((1.0, 0.0, 0.0));
                            let (lx, ly) = ((dx - tx) / sc, (dy - ty) / sc);
                            if let Some(LayerKind::Arrow { x1, y1, x2, y2, ctrl, .. }) =
                                this.doc.layers.get_mut(layer).map(|l| &mut l.kind)
                            {
                                if ep == 0 {
                                    *x1 = lx;
                                    *y1 = ly;
                                } else if ep == 1 {
                                    *x2 = lx;
                                    *y2 = ly;
                                } else {
                                    *ctrl = (lx, ly);
                                }
                            }
                            this.normalize_arrow(layer);
                            this.invalidate();
                            cx.notify();
                            return;
                        }
                        if let Some((sx, sy, sp)) = this.pan_drag {
                            this.pan = (
                                sp.0 + ev.position.x / px(1.0) - sx,
                                sp.1 + ev.position.y / px(1.0) - sy,
                            );
                            cx.notify();
                            return;
                        }
                        // Caption box resize: the grabbed corner tracks the
                        // mouse *relatively* (mouse delta + grab offset), so
                        // the box never jumps when the drag starts.
                        if let Some((layer, anchor, grab)) = this.resize_drag {
                            let (dx, dy) =
                                this.to_doc(ev.position.x / px(1.0), ev.position.y / px(1.0));
                            let (gx, gy) = (dx + grab.0, dy + grab.1);
                            let (x0, x1) = if anchor.0 <= gx { (anchor.0, gx) } else { (gx, anchor.0) };
                            let (y0, y1) = if anchor.1 <= gy { (anchor.1, gy) } else { (gy, anchor.1) };
                            // Minimum box so the fit search never degenerates.
                            let (x1, y1) = (x1.max(x0 + 20.0), y1.max(y0 + 20.0));
                            // Native layer size for scale math (borrow-safe:
                            // computed before the layers.get_mut below).
                            let mut msizes = std::collections::HashMap::new();
                            if let Some((w0, h0)) =
                                layer_size_of(&this.doc, &mut this.renderer, layer)
                            {
                                msizes.insert(layer, (w0, h0));
                            }
                            if let Some(l) = this.doc.layers.get_mut(layer) {
                                l.transform.x = x0;
                                l.transform.y = y0;
                                match &mut l.kind {
                                    LayerKind::Text { style, .. } => {
                                        let s = l.transform.scale.max(0.01);
                                        style.fit_box = Some(((x1 - x0) / s, (y1 - y0) / s));
                                        style.max_width = Some((x1 - x0) / s);
                                    }
                                    LayerKind::Bubble { w, h, .. } => {
                                        let s = l.transform.scale.max(0.01);
                                        *w = (x1 - x0) / s;
                                        *h = (y1 - y0) / s;
                                    }
                                    // Media layers resize via scale.
                                    // Default LOCKS the current aspect (uniform
                                    // scale); Shift frees the other axis.
                                    LayerKind::Image { .. }
                                    | LayerKind::AnimatedImage { .. }
                                    | LayerKind::Svg { .. } => {
                                        if let Some((w0, h0)) = msizes.get(&layer) {
                                            let (w0, h0) = (*w0, *h0);
                                            if w0 > 0.0 && h0 > 0.0 {
                                                let rw = (x1 - x0) / w0;
                                                let rh = (y1 - y0) / h0;
                                                if ev.modifiers.shift {
                                                    let (ns, nsy) = (
                                                        rw.clamp(0.02, 50.0),
                                                        rh.clamp(0.02, 50.0),
                                                    );
                                                    l.transform.scale = ns;
                                                    l.transform.scale_y = Some(nsy);
                                                    if l.slot.is_some() {
                                                        l.slot_box = Some((w0 * ns, h0 * nsy));
                                                    }
                                                } else {
                                                    let f =
                                                        ((rw + rh) * 0.5).clamp(0.02, 50.0);
                                                    l.transform.scale = f;
                                                    l.transform.scale_y = None;
                                                    if l.slot.is_some() {
                                                        l.slot_box = Some((w0 * f, h0 * f));
                                                    }
                                                    // Aspect-locked: the ANCHOR
                                                    // corner stays fixed and the
                                                    // box extends toward the drag
                                                    // (the averaged factor means
                                                    // the drag rect itself is not
                                                    // the box).
                                                    let (w, h) = (w0 * f, h0 * f);
                                                    l.transform.x = if gx >= anchor.0 {
                                                        anchor.0
                                                    } else {
                                                        anchor.0 - w
                                                    };
                                                    l.transform.y = if gy >= anchor.1 {
                                                        anchor.1
                                                    } else {
                                                        anchor.1 - h
                                                    };
                                                }
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            this.status =
                                Some(format!("box: {}×{}", (x1 - x0) as i32, (y1 - y0) as i32));
                            this.invalidate();
                            cx.notify();
                            return;
                        }
                        if let Some((layer, lx, ly)) = this.drag.take() {
                            // Snapshot on the first actual movement: a pure
                            // click never creates an undo step.
                            if !this.drag_snapshotted {
                                this.snapshot();
                                this.drag_snapshotted = true;
                            }
                            let mut region_ok = false;
                            let mut rect = (0.0, 0.0, 0.0, 0.0);
                            let mut oldx = 0.0;
                            let mut oldy = 0.0;
                            let s = 1.0 / this.view_disp.max(0.001);
                            if let Some(l) = this.doc.layers.get_mut(layer) {
                                oldx = l.transform.x;
                                oldy = l.transform.y;
                            }
                            // Accumulate into the free position; the
                            // transform is derived from it below (free +
                            // snap + clamp), so snap never eats motion.
                            this.drag_free.0 += (ev.position.x / px(1.0) - lx) * s;
                            this.drag_free.1 += (ev.position.y / px(1.0) - ly) * s;
                            // Clamp into the canvas, then dirty the union of
                            // old+new layer bbox; the composite waits for
                            // render().
                            if let Some((w0, h0)) = layer_size_of(&this.doc, &mut this.renderer, layer) {
                                let (docw, doch) = (this.doc.width as f32, this.doc.height as f32);
                                let (scale, scaley) = this
                                    .doc
                                    .layers
                                    .get(layer)
                                    .map(|l| (l.transform.scale.max(0.01), l.transform.sy().max(0.01)))
                                    .unwrap_or((1.0, 1.0));
                                let (w, h) = (w0 * scale, h0 * scaley);
                                let (mut nx, mut ny) = this.drag_free;
                                // Snap the layer's left/center/right (and
                                // top/middle/bottom) to the nearest target
                                // within 6 window px. Alt held = free move.
                                this.snap_guides.clear();
                                if !ev.modifiers.alt {
                                    let thr = 6.0 / this.view_disp.max(0.001);
                                    let mut bx = f32::MAX;
                                    let mut boff = 0.0f32;
                                    let mut bt = 0.0f32;
                                    for &t in this.drag_targets.0.iter() {
                                        for mc in [nx, nx + w * 0.5, nx + w] {
                                            let d = t - mc;
                                            if d.abs() < bx {
                                                bx = d.abs();
                                                boff = d;
                                                bt = t;
                                            }
                                        }
                                    }
                                    if bx <= thr {
                                        nx += boff;
                                        this.snap_guides.push((0, bt));
                                    }
                                    let mut by = f32::MAX;
                                    let mut boffy = 0.0f32;
                                    let mut bty = 0.0f32;
                                    for &t in this.drag_targets.1.iter() {
                                        for mc in [ny, ny + h * 0.5, ny + h] {
                                            let d = t - mc;
                                            if d.abs() < by {
                                                by = d.abs();
                                                boffy = d;
                                                bty = t;
                                            }
                                        }
                                    }
                                    if by <= thr {
                                        ny += boffy;
                                        this.snap_guides.push((1, bty));
                                    }
                                }
                                nx = nx.clamp((docw - w).min(0.0), (docw - w).max(0.0));
                                ny = ny.clamp((doch - h).min(0.0), (doch - h).max(0.0));
                                if let Some(l) = this.doc.layers.get_mut(layer) {
                                    l.transform.x = nx;
                                    l.transform.y = ny;
                                }
                                // PAINTED rects (tail/curve overhang included)
                                // at both positions: a box-only rect leaves
                                // the vacated overhang on the canvas.
                                let old_r = this.layer_paint_rect(layer, oldx, oldy);
                                let new_r = this.layer_paint_rect(layer, nx, ny);
                                if let (Some(a), Some(b)) = (old_r, new_r) {
                                    rect = (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3));
                                    region_ok = true;
                                }
                            }
                            if region_ok {
                                this.invalidate_region(rect.0, rect.1, rect.2, rect.3);
                            } else {
                                this.invalidate();
                            }
                            this.drag = Some((layer, ev.position.x / px(1.0), ev.position.y / px(1.0)));
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| {
                        this.drag = None;
                        this.pan_drag = None;
                        this.resize_drag = None;
                        this.arrow_drag = None;
                        this.snap_guides.clear();
                    }))
                    // Wayland/X11 file drops (gpui turns them into a drag
                    // session carrying ExternalPaths).
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                        if this.end_file_drag() {
                            cx.notify();
                        }
                        this.snapshot();
                        let mut loaded = 0usize;
                        for p in paths.paths() {
                            match load_path(&mut this.doc, &p.to_string_lossy()) {
                                Ok(idx) => {
                                    this.select(idx);
                                    loaded += 1;
                                }
                                Err(e) => this.status = Some(format!("drop failed: {e}")),
                            }
                        }
                        if loaded > 0 {
                            this.status = Some(format!("imported {loaded} file(s)"));
                        }
                        this.invalidate();
                        cx.notify();
                    }))
                    .child(canvas(
                        |bounds, _window, _cx| bounds,
                        {
                            let view = cx.entity().clone();
                            let fh = self.focus_handle.clone();
                            let editing = self.edit_mode;
                            let border = th.border;
                            let accent = th.accent;
                            let dim = th.dim;
                            let caret = th.caret;
                            let busy = self.busy;
                            let caret_geom = caret_geom;
                            let disp = self.view_disp;
                            let cursor_bucket = self.cursor_bucket;
                            let guides = self.snap_guides.clone();
                            let (vw, vh) = self.view_size;
                            move |bounds, _bounds, window, cx| {
                                // Route typed characters (IME included) to the
                                // view's EntityInputHandler while focused.
                                window.handle_input(
                                    &fh,
                                    ElementInputHandler::new(bounds, view.clone()),
                                    cx,
                                );
                                // Cursor affordance: pointing hand over the
                                // handle grab radius, closed hand while a
                                // box resize is in flight.
                                match cursor_bucket {
                                    2 => window.set_window_cursor_style(CursorStyle::ClosedHand),
                                    1 => window.set_window_cursor_style(CursorStyle::PointingHand),
                                    _ => {}
                                }
                                let w = vw_px;
                                let h = vh_px;
                                let origin = origin_px;
                            if let Some(img) = &image {
                                let target = Bounds { origin, size: size(w, h) };
                                window
                                    .paint_image(target, target, Corners::default(), img.clone(), 0, false)
                                    .ok();
                            }
                            // Frame around the canvas.
                            let bt = px(1.0);
                            let bc = rgb(border);
                            window.paint_quad(fill(Bounds { origin: point(origin.x - bt, origin.y - bt), size: size(w + bt + bt, bt) }, bc));
                            window.paint_quad(fill(Bounds { origin: point(origin.x - bt, origin.y + h), size: size(w + bt + bt, bt) }, bc));
                            window.paint_quad(fill(Bounds { origin: point(origin.x - bt, origin.y), size: size(bt, h) }, bc));
                            window.paint_quad(fill(Bounds { origin: point(origin.x + w, origin.y), size: size(bt, h) }, bc));
                            // Slot frames: dashed accent rects (window-space
                            // dashes, constant at any zoom).
                            for (rx, ry, rw, rh) in &slot_rects {
                                let k = disp;
                                let x0 = origin.x + px(rx * k);
                                let y0 = origin.y + px(ry * k);
                                let w = px(rw * k);
                                let h = px(rh * k);
                                let t = px(1.0);
                                let dash = px(6.0);
                                let step = px(10.0);
                                let c = rgb(accent);
                                let mut off = px(0.0);
                                while off < w {
                                    let len = dash.min(w - off);
                                    window.paint_quad(fill(
                                        Bounds {
                                            origin: point(x0 + off, y0 - t),
                                            size: size(len, t),
                                        },
                                        c,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds {
                                            origin: point(x0 + off, y0 + h),
                                            size: size(len, t),
                                        },
                                        c,
                                    ));
                                    off += step;
                                }
                                let mut off = px(0.0);
                                while off < h {
                                    let len = dash.min(h - off);
                                    window.paint_quad(fill(
                                        Bounds {
                                            origin: point(x0 - t, y0 + off),
                                            size: size(t, len),
                                        },
                                        c,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds {
                                            origin: point(x0 + w, y0 + off),
                                            size: size(t, len),
                                        },
                                        c,
                                    ));
                                    off += step;
                                }
                            }
                            // Busy badge: accent square in the canvas' top-right
                            // while the worker encodes an export.
                            if busy {
                                let s = px(10.0);
                                window.paint_quad(fill(
                                    Bounds { origin: point(origin.x + w - s - px(6.0), origin.y + px(6.0)), size: size(s, s) },
                                    rgb(accent),
                                ));
                            }
                            // Selection outline: four 2px quads in canvas space.
                            if let Some((rx, ry, rw, rh)) = sel_rect {
                                let k = disp; // doc px -> window px (uniform)
                                let x0 = origin.x + px(rx * k);
                                let y0 = origin.y + px(ry * k);
                                let w = px(rw * k);
                                let h = px(rh * k);
                                let t = px(2.0);
                                let c = rgb(accent);
                                window.paint_quad(fill(Bounds { origin: point(x0 - t, y0 - t), size: size(w + t + t, t) }, c));
                                window.paint_quad(fill(Bounds { origin: point(x0 - t, y0 + h), size: size(w + t + t, t) }, c));
                                window.paint_quad(fill(Bounds { origin: point(x0 - t, y0), size: size(t, h) }, c));
                                window.paint_quad(fill(Bounds { origin: point(x0 + w, y0), size: size(t, h) }, c));
                                // Corner handles on captions: constant 9px
                                // window squares (grab radius matches), so
                                // they stay usable at any zoom/canvas size.
                                if sel_resizable {
                                    let hs = px(9.0);
                                    for (hx, hy) in [
                                        (x0, y0),
                                        (x0 + w, y0),
                                        (x0, y0 + h),
                                        (x0 + w, y0 + h),
                                    ] {
                                        window.paint_quad(fill(
                                            Bounds {
                                                origin: point(hx - hs / 2.0, hy - hs / 2.0),
                                                size: size(hs, hs),
                                            },
                                            c,
                                        ));
                                    }
                                }
                                // Arrow endpoints: same 9px squares.
                                // Snap guide lines span the canvas while
                                // the drag is snapped to a target.
                                for (axis, gp) in guides.iter() {
                                    let k = disp;
                                    let b = if *axis == 0 {
                                        Bounds {
                                            origin: point(origin.x + px(gp * k), origin.y),
                                            size: size(px(1.0), px(vh * k)),
                                        }
                                    } else {
                                        Bounds {
                                            origin: point(origin.x, origin.y + px(gp * k)),
                                            size: size(px(vw * k), px(1.0)),
                                        }
                                    };
                                    window.paint_quad(fill(b, rgb(accent)));
                                }
                                if let Some(pts) = &arrow_pts {
                                    let k = disp;
                                    let hs = px(9.0);
                                    for (n, (axp, ayp)) in pts.iter().enumerate() {
                                        // Endpoints in accent, the bezier
                                        // control handle dimmer + smaller.
                                        let (sz, c) = if n < 2 {
                                            (hs, rgb(accent))
                                        } else {
                                            (px(7.0), rgb(dim))
                                        };
                                        let hx = origin.x + px(axp * k);
                                        let hy = origin.y + px(ayp * k);
                                        window.paint_quad(fill(
                                            Bounds {
                                                origin: point(hx - sz / 2.0, hy - sz / 2.0),
                                                size: size(sz, sz),
                                            },
                                            c,
                                        ));
                                    }
                                }
                                // Caret while editing: at the caret offset
                                // (click/arrow positioned), else text end.
                                if editing {
                                    match caret_geom {
                                        Some((gx, gy, gh)) => {
                                            window.paint_quad(fill(
                                                Bounds {
                                                    origin: point(origin.x + px(gx * k), origin.y + px(gy * k)),
                                                    size: size(px(3.0), px(gh * k) * 0.85),
                                                },
                                                rgb(caret),
                                            ));
                                        }
                                        None => {
                                            window.paint_quad(fill(
                                                Bounds { origin: point(x0 + w + px(4.0), y0 + h * 0.15), size: size(px(3.0), h * 0.7) },
                                                rgb(caret),
                                            ));
                                        }
                                    }
                                }
                            }
                            }
                        },
                    ).size_full()),
            )
            .child(self.layer_panel(th, cx)),
            )
            .child(
                // Status bar: feedback lives here, never in the window title.
                div()
                    .flex_none()
                    .w_full()
                    .h(px(22.0))
                    .px_2()
                    .bg(rgb(th.panel))
                    .text_size(px(11.5))
                    .text_color(rgb(if self.status.is_some() { th.text } else { th.dim }))
                    .child(
                        self.status.clone().unwrap_or_else(|| {
                            "Q quote · T text · F deep-fry · ,/. blend · [ ] opacity · S slot · Ctrl+C/V copy·paste · Ctrl+Z undo · drag files in".into()
                        }),
                    ),
            )
    }
}

impl MemeView {
    /// Right-hand layer list: topmost layer first. Click row = select;
    /// eye = visibility; ▲/▼ = reorder; ✕ = delete.
    fn layer_panel(&self, th: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        // TEMPLATE SLOTS: when the open doc carries slots, a web-meme-
        // maker style fill list sits at the TOP of the sidebar. Text
        // slots jump to canvas editing; image slots are click-to-pick
        // and drop targets. EXPORT closes the loop in one click.
        let slots: Vec<(usize, String, chonk_core::SlotKind, String)> = self
            .doc
            .layers
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                l.slot.as_ref().map(|sl| {
                    (
                        i,
                        sl.name.clone(),
                        sl.kind,
                        match &l.kind {
                            LayerKind::Text { text, .. } | LayerKind::Bubble { text, .. } => {
                                text.clone()
                            }
                            _ => String::new(),
                        },
                    )
                })
            })
            .collect();
        let mut panel = div()
            .id("layer-panel")
            .flex_none()
            .w(px(PANEL_W))
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(th.panel))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                if this.track_file_drag(cx.has_active_drag()) {
                    cx.notify();
                }
            }))
            .on_file_drop_exit(cx.listener(|this, _: &FileDropEvent, _, cx| {
                if this.end_file_drag() {
                    cx.notify();
                }
            }));
        if !slots.is_empty() {
            panel = panel.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .pt_1()
                    .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                        if cx.has_active_drag() && this.clear_slot_hover() {
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(th.dim))
                            .child(format!("TEMPLATE SLOTS ({})", slots.len())),
                    )
                    .child(
                        div()
                            .id("slot-export")
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(rgb(th.accent))
                            .child("EXPORT")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.export("png", window);
                                cx.notify();
                            })),
                    ),
            );
            for (idx, name, kind, preview) in slots {
                let is_text = kind == chonk_core::SlotKind::Text;
                let hovering = self.file_hover_slot == Some(idx);
                let droppable = !is_text && self.file_drag_active;
                let mut row = div()
                    .id(SharedString::from(format!("slotrow{idx}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(if hovering {
                        rgb(th.accent)
                    } else if droppable {
                        rgb(th.dim)
                    } else {
                        rgb(th.panel)
                    })
                    .cursor_pointer()
                    .bg(if self.selected == Some(idx) {
                        rgb(th.sel)
                    } else {
                        rgb(th.panel)
                    })
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(th.accent))
                            .child(if is_text { "[T]" } else { "[I]" }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(th.text))
                            .child(name),
                    );
                if is_text {
                    let shown = if preview.trim().is_empty() {
                        "(empty — click to type)".to_string()
                    } else {
                        preview.trim().to_string()
                    };
                    row = row
                        .min_w(px(0.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_size(px(10.0))
                                .text_color(rgb(th.dim))
                                .child(shown),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.select(Some(idx));
                            this.edit_caption(window);
                            cx.notify();
                        }));
                } else {
                    row = row
                        .min_w(px(0.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_size(px(10.0))
                                .text_color(rgb(th.dim))
                                .child(if hovering {
                                    "release to fill"
                                } else if droppable {
                                    "drop here"
                                } else {
                                    "click or drop an image"
                                }),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                            this.pick_slot_image(idx, cx);
                            cx.notify();
                        }))
                        // Platform file drags synthesize MouseMove events,
                        // so hover tracking works mid-drag: light the row
                        // up when a file is over it.
                        .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                            if cx.has_active_drag() {
                                if drag_debug() {
                                    eprintln!("drag: slot row {idx} mouse_move");
                                }
                                if this.file_hover_slot != Some(idx) {
                                    this.file_hover_slot = Some(idx);
                                    cx.notify();
                                }
                            }
                        }))
                        .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                            if this.end_file_drag() {
                                cx.notify();
                            }
                            if let Some(p) = paths
                                .paths()
                                .iter()
                                .find(|p| p.is_file())
                                .map(|p| p.to_string_lossy().to_string())
                            {
                                this.fill_slot_image(idx, &p);
                            }
                            cx.notify();
                        }));
                }
                panel = panel.child(row);
            }
        }
        panel = panel.child(
            div()
                .px_2()
                .py_1()
                .text_size(px(12.0))
                .text_color(rgb(th.dim))
                .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                    if cx.has_active_drag() && this.clear_slot_hover() {
                        cx.notify();
                    }
                }))
                .child("LAYERS (top first)"),
        );
        for i in (0..self.doc.layers.len()).rev() {
            let l = &self.doc.layers[i];
            let selected = self.selected == Some(i);
            let row = div()
                .id(SharedString::from(format!("lyr{i}")))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .text_size(px(13.0))
                .text_color(if l.visible { rgb(th.text) } else { rgb(th.dim) })
                .bg(if selected { rgb(th.sel) } else { rgb(th.panel) })
                .cursor_pointer()
                .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                    if cx.has_active_drag() && this.clear_slot_hover() {
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select(Some(i));
                    this.edit_mode = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id(SharedString::from(format!("eye{i}")))
                        .cursor_pointer()
                        .text_color(rgb(if l.visible { th.text } else { th.dim }))
                        .child(if l.visible { "◉" } else { "◎" })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.snapshot();
                            if let Some(l) = this.doc.layers.get_mut(i) {
                                l.visible = !l.visible;
                                this.invalidate();
                            }
                            cx.notify();
                        })),
                )
                .child(
                    // Name shrinks with an ellipsis (min_w(0) lets the flex
                    // item go below its content width) so the row's buttons
                    // and tags never get pushed off the panel edge.
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(layer_name(l)),
                )
                .child(match &l.kind {
                    // Font size tag on captions (+ / _ adjusts the selected one).
                    LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => div()
                        .text_size(px(10.0))
                        .text_color(rgb(th.dim))
                        .child(format!(
                            "{:.0}pt",
                            self.font_sizes
                                .get(i)
                                .copied()
                                .flatten()
                                .unwrap_or(style.font_size)
                        ))
                        .into_any(),
                    _ => div().into_any(),
                })
                .child(
                    // Blend mode (, / . cycles the selected layer).
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(if l.blend == chonk_core::BlendMode::Normal {
                            th.dim
                        } else {
                            th.accent
                        }))
                        .child(l.blend.short_name()),
                )
                .child(
                    // Slot tag: this layer is a fillable template slot.
                    div()
                        .id(SharedString::from(format!("slot{i}")))
                        .cursor_pointer()
                        .text_size(px(10.0))
                        .text_color(rgb(if l.slot.is_some() {
                            th.accent
                        } else {
                            th.border
                        }))
                        .child(
                            l.slot
                                .as_ref()
                                .map(|s| format!("[{}]", s.name))
                                .unwrap_or_else(|| "[ ]".into()),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.select(Some(i));
                            this.toggle_slot();
                            cx.notify();
                        })),
                )
                .child(
                    // Opacity bar (keyboard [ / ] adjusts the selected layer).
                    div()
                        .w(px(40.0))
                        .h(px(4.0))
                        .bg(rgb(th.border))
                        .child(div().w(px(40.0 * l.opacity)).h(px(4.0)).bg(rgb(th.accent))),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("up{i}")))
                        .cursor_pointer()
                        .text_color(rgb(th.dim))
                        .child("▲")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.move_layer(i, 1);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("dn{i}")))
                        .cursor_pointer()
                        .text_color(rgb(th.dim))
                        .child("▼")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.move_layer(i, -1);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("del{i}")))
                        .cursor_pointer()
                        .text_color(rgb(th.danger))
                        .child("✕")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            // The row div has its own on_click (select row i).
                            // Letting this click bubble there re-selects the
                            // index that was just removed — the stale-index
                            // backtrace. Stop the bubble instead.
                            cx.stop_propagation();
                            if i < this.doc.layers.len() {
                                this.snapshot();
                                this.doc.layers.remove(i);
                                this.select(None);
                                this.edit_mode = false;
                                this.sync_layer_state();
                                this.invalidate();
                            }
                            cx.notify();
                        })),
                );
            panel = panel.child(row);
        }
        // Palette section: extract from the composite, click a swatch to
        // recolor the selected caption.
        panel = panel
            .child(
                div()
                    .id("extract-palette")
                    .cursor_pointer()
                    .px_2()
                    .py_1()
                    .text_size(px(12.0))
                    .text_color(rgb(th.accent))
                    .child("EXTRACT PALETTE")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(pm) = &this.last_pixmap {
                            this.palette = chonk_core::palette::extract(pm, 8);
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_1()
                    .px_2()
                    .pb_2()
                    .children(self.palette.iter().enumerate().map(|(idx, c)| {
                        let c8 = c.to_color_u8();
                        let hex = ((c8.red() as u32) << 16)
                            | ((c8.green() as u32) << 8)
                            | c8.blue() as u32;
                        div()
                            .id(SharedString::from(format!("swatch{idx}")))
                            .cursor_pointer()
                            .w(px(20.0))
                            .h(px(20.0))
                            .bg(rgb(hex))
                            .child(div().w(px(20.)).h(px(20.)).bg(rgb(hex)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.apply_swatch(idx);
                                cx.notify();
                            }))
                    })),
            );
        // --- PROPERTIES: per-kind rows for the selected layer. Every
        // arrow routes through a tagged-snapshot mutator, so click-spam
        // coalesces into one undo step and the canvas stays live.
        panel = panel.child(
            div()
                .px_2()
                .pt_2()
                .pb_1()
                .text_size(px(12.0))
                .text_color(rgb(th.dim))
                .child("PROPERTIES"),
        );
        // Arrow-specific rows: shape, shaft width, color (picker).
        if let Some(i) = self.selected {
            if let Some(l) = self.doc.layers.get(i) {
                if let LayerKind::Arrow {
                    kind, width, rgba, ..
                } = &l.kind
                {
                    panel = panel.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "shape"))
                            .child(
                                div()
                                    .id("prop-ak")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("< >")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_arrow_kind();
                                        cx.notify();
                                    })),
                            )
                            .child(pvw(
                                &th,
                                70.0,
                                match kind {
                                    chonk_core::ArrowKind::Straight => "straight",
                                    chonk_core::ArrowKind::Curved => "curved",
                                },
                            )),
                    );
                    panel = panel.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "width"))
                            .child(
                                div()
                                    .id("prop-aw-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("<")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_arrow_width(-1);
                                        cx.notify();
                                    })),
                            )
                            .child(pvw(&th, 70.0, format!("{width:.0}")))
                            .child(
                                div()
                                    .id("prop-aw-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child(">")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_arrow_width(1);
                                        cx.notify();
                                    })),
                            ),
                    );
                    panel = panel.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "color"))
                            .child(
                                pvw(
                                    &th,
                                    70.0,
                                    format!("#{:02x}{:02x}{:02x}", rgba.0, rgba.1, rgba.2),
                                )
                                .id("pick-afill")
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _, cx| {
                                        this.open_picker(PickerKind::Fill);
                                        cx.notify();
                                    },
                                )),
                            ),
                    );
                }
            }
        }
        match self.selected {
            None => {
                panel = panel.child(
                    div()
                        .px_2()
                        .pb_2()
                        .text_size(px(11.0))
                        .text_color(rgb(th.dim))
                        .child("select a layer to edit its properties"),
                );
            }
            Some(i) => {
                let l = &self.doc.layers[i];
                let textlike = matches!(l.kind, LayerKind::Text { .. } | LayerKind::Bubble { .. });
                let style = match &l.kind {
                    LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => {
                        Some(style.clone())
                    }
                    _ => None,
                };
                let kind_s = match &l.kind {
                    LayerKind::Bubble { kind, .. } => Some(match kind {
                        chonk_core::bubble::BubbleKind::Speech => "speech",
                        chonk_core::bubble::BubbleKind::Thought => "thought",
                        chonk_core::bubble::BubbleKind::Shout => "shout",
                    }),
                    _ => None,
                };
                let eff = self.font_sizes.get(i).copied().flatten();
                let mut rows = div().flex().flex_col().pb_2();
                if let Some(st) = &style {
                    // font family
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "font"))
                            .child(
                                div()
                                    .id("prop-font-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("<")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_font(-1);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pvw(&th, 110.0, format!("{} \u{25be}", st.font_family))
                                    .id("pick-font")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.open_picker(PickerKind::Font);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("prop-font-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child(">")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_font(1);
                                        cx.notify();
                                    })),
                            ),
                    );
                    // font size (effective; bubbles: the auto-fit cap)
                    let size_v = match eff {
                        Some(e) => format!("{e:.0}pt"),
                        None => format!("{:.0}pt", st.font_size),
                    };
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "size"))
                            .child(
                                div()
                                    .id("prop-size-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("-")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_font_size(1.0 / 1.15);
                                        cx.notify();
                                    })),
                            )
                            .child(pvw(&th, 46.0, size_v))
                            .child(
                                div()
                                    .id("prop-size-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("+")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_font_size(1.15);
                                        cx.notify();
                                    })),
                            ),
                    );
                    // fill color
                    let f8 = st.fill.to_color_u8();
                    let fhex =
                        ((f8.red() as u32) << 16) | ((f8.green() as u32) << 8) | f8.blue() as u32;
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "fill"))
                            .child(
                                div()
                                    .id("prop-fill-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("<")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_color(0, -1);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("pick-fill")
                                    .cursor_pointer()
                                    .w(px(12.0))
                                    .h(px(12.0))
                                    .bg(rgb(fhex))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.open_picker(PickerKind::Fill);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("prop-fill-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child(">")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_color(0, 1);
                                        cx.notify();
                                    })),
                            ),
                    );
                    // stroke color + width
                    let (shex, sw) = match st.stroke {
                        Some((c, w)) => {
                            let s8 = c.to_color_u8();
                            (
                                Some(
                                    ((s8.red() as u32) << 16)
                                        | ((s8.green() as u32) << 8)
                                        | s8.blue() as u32,
                                ),
                                w,
                            )
                        }
                        None => (None, 0.0),
                    };
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "stroke"))
                            .child(
                                div()
                                    .id("prop-stroke-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("<")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_color(1, -1);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("pick-stroke")
                                    .cursor_pointer()
                                    .flex_none()
                                    .w(px(34.0))
                                    .flex()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.open_picker(PickerKind::Stroke);
                                        cx.notify();
                                    }))
                                    .child(match shex {
                                        Some(h) => div()
                                            .w(px(12.0))
                                            .h(px(12.0))
                                            .bg(rgb(h))
                                            .child(div().w(px(12.)).h(px(12.)).bg(rgb(h))),
                                        None => div()
                                            .text_size(px(11.0))
                                            .text_color(rgb(th.dim))
                                            .child("none"),
                                    }),
                            )
                            .child(
                                div()
                                    .id("prop-stroke-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child(">")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_color(1, 1);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("prop-sw-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("-")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_stroke_width(-2.0);
                                        cx.notify();
                                    })),
                            )
                            .child(pvw(&th, 26.0, format!("{sw:.0}")))
                            .child(
                                div()
                                    .id("prop-sw-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("+")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_stroke_width(2.0);
                                        cx.notify();
                                    })),
                            ),
                    );
                    // alignment + shadow
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "align"))
                            .child(
                                div()
                                    .id("prop-align")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("< >")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_align();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pvw(
                                    &th,
                                    48.0,
                                    match st.align {
                                        chonk_core::TextAlign::Left => "left",
                                        chonk_core::TextAlign::Center => "center",
                                        chonk_core::TextAlign::Right => "right",
                                    },
                                )
                                .id("pick-align")
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _, cx| {
                                        this.open_picker(PickerKind::Align);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .id("prop-shadow")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("shadow")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.toggle_shadow();
                                        cx.notify();
                                    })),
                            )
                            .child(pv(&th, if st.shadow.is_some() { "on" } else { "off" })),
                    );
                }
                if let Some(ks) = kind_s {
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "bubble"))
                            .child(
                                div()
                                    .id("prop-bkind-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("<")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_bubble_kind(-1);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pvw(&th, 58.0, format!("{ks} \u{25be}"))
                                    .id("pick-bkind")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.open_picker(PickerKind::BubbleKind);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("prop-bkind-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child(">")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_bubble_kind(1);
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                // transform + blend rows apply to every layer kind.
                rows = rows
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "scale"))
                            .child(
                                div()
                                    .id("prop-scale-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("-")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_scale(1.0 / 1.1);
                                        cx.notify();
                                    })),
                            )
                            .child(pvw(
                                &th,
                                44.0,
                                match l.transform.scale_y {
                                    Some(sy) if (sy - l.transform.scale).abs() > 0.001 => format!(
                                        "{:.0}x{:.0}%",
                                        l.transform.scale * 100.0,
                                        sy * 100.0
                                    ),
                                    _ => format!("{:.0}%", l.transform.scale * 100.0),
                                },
                            ))
                            .child(
                                div()
                                    .id("prop-scale-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("+")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_scale(1.1);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("prop-rot-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("rot-")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_rotation(-15.0);
                                        cx.notify();
                                    })),
                            )
                            .child(pvw(
                                &th,
                                44.0,
                                format!("{:.0}deg", l.transform.rotation_deg),
                            ))
                            .child(
                                div()
                                    .id("prop-rot-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("rot+")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.adjust_rotation(15.0);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .child(pl(&th, "blend"))
                            .child(
                                div()
                                    .id("prop-blend-d")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child("<")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_blend(-1);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                pvw(&th, 66.0, format!("{} \u{25be}", l.blend.short_name()))
                                    .id("pick-blend")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.open_picker(PickerKind::Blend);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("prop-blend-i")
                                    .cursor_pointer()
                                    .text_color(rgb(th.accent))
                                    .text_size(px(11.0))
                                    .child(">")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cycle_blend(1);
                                        cx.notify();
                                    })),
                            ),
                    );
                let _ = textlike;
                panel = panel.child(rows);
                // Picker section: search + filtered options, rendered
                // under the property rows. Typing goes to the query via
                // the shared input handler (CHONK_PICKER_CTX key context);
                // Enter picks the first match, Esc or a canvas click
                // closes it.
                if let Some(pk) = &self.picker {
                    let opts = picker_options(pk.kind, &pk.query);
                    let cur = self.picker_current(pk);
                    let mut sec = div()
                        .flex()
                        .flex_col()
                        .px_2()
                        .pt_1()
                        .pb_2()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(rgb(th.dim))
                                .child(format!("PICK {} (esc closes)", kind_label(pk.kind))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .py_1()
                                .child(pl(&th, "search"))
                                .child(
                                    div()
                                        .flex_1()
                                        .px_1()
                                        .py_0p5()
                                        .bg(rgb(th.sel))
                                        .text_size(px(11.0))
                                        .text_color(rgb(th.text))
                                        .child(if pk.query.is_empty() {
                                            div().text_color(rgb(th.dim)).child("type to filter |")
                                        } else {
                                            div().child(format!("{}|", pk.query))
                                        }),
                                ),
                        );
                    let no_match = opts.is_empty();
                    for (idx, name) in opts {
                        sec = sec.child(
                            div()
                                .id(SharedString::from(format!("pickopt{idx}")))
                                .cursor_pointer()
                                .px_1()
                                .py_0p5()
                                .text_size(px(11.0))
                                .text_color(if cur == Some(idx) {
                                    rgb(th.accent)
                                } else {
                                    rgb(th.text)
                                })
                                .child(name.to_string())
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.apply_picker(idx);
                                    cx.notify();
                                })),
                        );
                    }
                    if no_match {
                        sec = sec.child(
                            div()
                                .px_1()
                                .text_size(px(11.0))
                                .text_color(rgb(th.dim))
                                .child("no match"),
                        );
                    }
                    panel = panel.child(sec);
                }
            }
        }
        panel
    }

    /// Recolor the selected caption with palette swatch `idx`.
    fn apply_swatch(&mut self, idx: usize) {
        let Some(c) = self.palette.get(idx).copied() else {
            return;
        };
        let Some(i) = self.selected else { return };
        self.snapshot();
        match self.doc.layers.get_mut(i).map(|l| &mut l.kind) {
            Some(
                chonk_core::LayerKind::Text { style, .. }
                | chonk_core::LayerKind::Bubble { style, .. },
            ) => {
                style.fill = c;
                self.invalidate();
            }
            Some(chonk_core::LayerKind::Arrow { rgba, .. }) => {
                let c8 = c.to_color_u8();
                *rgba = (c8.red(), c8.green(), c8.blue(), c8.alpha());
                self.invalidate();
            }
            _ => {}
        }
    }

    /// Nudge the selected layer's opacity by `delta` (clamped 0.05..1).
    fn adjust_opacity(&mut self, delta: f32) {
        if let Some(i) = self.selected {
            self.snapshot_tagged("opacity");
            if let Some(l) = self.doc.layers.get_mut(i) {
                l.opacity = (l.opacity + delta).clamp(0.05, 1.0);
                self.invalidate();
            }
        }
    }

    /// --- Properties panel mutators -------------------------------------
    /// Every one snapshots (tagged, so click-spam coalesces into one undo
    /// step) and invalidates. New layer kinds plug in by extending the
    /// style/transform arms below; the panel rows are kind-gated.

    fn cycle_font(&mut self, dir: i32) {
        let Some(i) = self.selected else { return };
        self.snapshot_tagged("font");
        let Some(l) = self.doc.layers.get_mut(i) else {
            return;
        };
        let style = match &mut l.kind {
            LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => style,
            _ => return,
        };
        let pos = FONTS
            .iter()
            .position(|f| *f == style.font_family)
            .unwrap_or(0);
        let n = FONTS.len() as i64;
        style.font_family = FONTS[((pos as i64 + dir as i64).rem_euclid(n)) as usize].to_string();
        self.invalidate();
    }

    /// Cycle fill/stroke through the preset swatches, advancing from the
    /// nearest current color so the first click is a small hop.
    fn cycle_color(&mut self, which: u8, dir: i32) {
        let Some(i) = self.selected else { return };
        self.snapshot_tagged(if which == 0 { "fill" } else { "stroke" });
        let Some(l) = self.doc.layers.get_mut(i) else {
            return;
        };
        let style = match &mut l.kind {
            LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => style,
            _ => return,
        };
        let cur = match which {
            0 => style.fill,
            _ => match style.stroke {
                Some((c, _)) => c,
                None => sk::Color::from_rgba8(0, 0, 0, 255),
            },
        };
        let c8 = cur.to_color_u8();
        let (cr, cg, cb) = (c8.red() as i32, c8.green() as i32, c8.blue() as i32);
        let pos = SWATCHES
            .iter()
            .enumerate()
            .min_by_key(|&(_, sw)| {
                let (r, g, b) = *sw;
                let (r, g, b) = (r as i32, g as i32, b as i32);
                (r - cr) * (r - cr) + (g - cg) * (g - cg) + (b - cb) * (b - cb)
            })
            .map(|(p, _)| p)
            .unwrap_or(0);
        let n = SWATCHES.len() as i64;
        let (r, g, b) = SWATCHES[((pos as i64 + dir as i64).rem_euclid(n)) as usize];
        let c = sk::Color::from_rgba8(r, g, b, 255);
        match which {
            0 => style.fill = c,
            _ => {
                let w = style.stroke.map(|(_, w)| w).unwrap_or(4.0);
                style.stroke = Some((c, w));
            }
        }
        self.invalidate();
    }

    fn adjust_stroke_width(&mut self, delta: f32) {
        let Some(i) = self.selected else { return };
        self.snapshot_tagged("strokew");
        let Some(l) = self.doc.layers.get_mut(i) else {
            return;
        };
        let style = match &mut l.kind {
            LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => style,
            _ => return,
        };
        let (c, w) = style
            .stroke
            .unwrap_or((sk::Color::from_rgba8(0, 0, 0, 255), 0.0));
        style.stroke = Some((c, (w + delta).clamp(0.0, 60.0)));
        self.invalidate();
    }

    fn cycle_align(&mut self) {
        let Some(i) = self.selected else { return };
        self.snapshot_tagged("align");
        let Some(l) = self.doc.layers.get_mut(i) else {
            return;
        };
        let style = match &mut l.kind {
            LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => style,
            _ => return,
        };
        style.align = match style.align {
            chonk_core::TextAlign::Left => chonk_core::TextAlign::Center,
            chonk_core::TextAlign::Center => chonk_core::TextAlign::Right,
            chonk_core::TextAlign::Right => chonk_core::TextAlign::Left,
        };
        self.invalidate();
    }

    fn toggle_shadow(&mut self) {
        let Some(i) = self.selected else { return };
        self.snapshot_tagged("shadow");
        let Some(l) = self.doc.layers.get_mut(i) else {
            return;
        };
        let style = match &mut l.kind {
            LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => style,
            _ => return,
        };
        style.shadow = match style.shadow {
            Some(_) => None,
            None => Some(chonk_core::Shadow {
                dx: 4.0,
                dy: 4.0,
                blur: 0.0,
                color: sk::Color::from_rgba8(0, 0, 0, 160),
            }),
        };
        self.invalidate();
    }

    fn cycle_bubble_kind(&mut self, dir: i32) {
        let Some(i) = self.selected else { return };
        self.snapshot_tagged("bkind");
        if let Some(LayerKind::Bubble { kind, .. }) =
            self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            let cur = *kind;
            *kind = match (cur, dir) {
                (chonk_core::bubble::BubbleKind::Speech, d) if d > 0 => {
                    chonk_core::bubble::BubbleKind::Thought
                }
                (chonk_core::bubble::BubbleKind::Speech, _) => {
                    chonk_core::bubble::BubbleKind::Shout
                }
                (chonk_core::bubble::BubbleKind::Thought, d) if d > 0 => {
                    chonk_core::bubble::BubbleKind::Shout
                }
                (chonk_core::bubble::BubbleKind::Thought, _) => {
                    chonk_core::bubble::BubbleKind::Speech
                }
                (chonk_core::bubble::BubbleKind::Shout, d) if d > 0 => {
                    chonk_core::bubble::BubbleKind::Speech
                }
                (chonk_core::bubble::BubbleKind::Shout, _) => {
                    chonk_core::bubble::BubbleKind::Thought
                }
            };
            self.invalidate();
        }
    }

    /// Click a property value: opens (or toggles closed) the picker for
    /// that property, pinned to the current selection.
    fn open_picker(&mut self, kind: PickerKind) {
        if self.picker.as_ref().is_some_and(|p| p.kind == kind) {
            self.picker = None;
            return;
        }
        let Some(layer) = self.selected else { return };
        self.picker = Some(Picker {
            kind,
            layer,
            query: String::new(),
        });
    }

    fn query_backspace(&mut self) {
        if let Some(p) = &mut self.picker {
            if let Some(end) = p.query.char_indices().next_back().map(|(i, _)| i) {
                p.query.truncate(end);
            } else {
                p.query.pop();
            }
        }
    }

    fn pick_first(&mut self) {
        if let Some(p) = &self.picker {
            if let Some((idx, _)) = picker_options(p.kind, &p.query).first() {
                let idx = *idx;
                self.apply_picker(idx);
            }
        }
    }

    /// Apply option `idx` (index into the kind's FULL option list) to the
    /// pinned layer, then close. Tagged snapshot like every other edit.
    fn apply_picker(&mut self, idx: usize) {
        let Some(p) = &self.picker else { return };
        let (kind, i) = (p.kind, p.layer);
        self.snapshot_tagged(match kind {
            PickerKind::Font => "pk-font",
            PickerKind::Align => "pk-align",
            PickerKind::Blend => "pk-blend",
            PickerKind::BubbleKind => "pk-bkind",
            PickerKind::Fill => "pk-fill",
            PickerKind::Stroke => "pk-stroke",
        });
        let Some(l) = self.doc.layers.get_mut(i) else {
            self.picker = None;
            return;
        };
        match kind {
            PickerKind::Font => {
                if let Some(st) = match &mut l.kind {
                    LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => Some(style),
                    _ => None,
                } {
                    if let Some(f) = FONTS.get(idx) {
                        st.font_family = (*f).to_string();
                    }
                }
            }
            PickerKind::Align => {
                if let Some(st) = match &mut l.kind {
                    LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => Some(style),
                    _ => None,
                } {
                    st.align = match idx {
                        0 => chonk_core::TextAlign::Left,
                        2 => chonk_core::TextAlign::Right,
                        _ => chonk_core::TextAlign::Center,
                    };
                }
            }
            PickerKind::Blend => {
                if let Some(b) = chonk_core::BlendMode::CYCLE.get(idx) {
                    l.blend = *b;
                }
            }
            PickerKind::BubbleKind => {
                if let LayerKind::Bubble { kind, .. } = &mut l.kind {
                    *kind = match idx {
                        0 => chonk_core::bubble::BubbleKind::Speech,
                        1 => chonk_core::bubble::BubbleKind::Thought,
                        2 => chonk_core::bubble::BubbleKind::Shout,
                        _ => *kind,
                    };
                }
            }
            PickerKind::Fill | PickerKind::Stroke => {
                if let Some(st) = match &mut l.kind {
                    LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => Some(style),
                    _ => None,
                } {
                    if let Some(&(r, g, b)) = SWATCHES.get(idx) {
                        let c = sk::Color::from_rgba8(r, g, b, 255);
                        if kind == PickerKind::Fill {
                            st.fill = c;
                        } else {
                            let w = st.stroke.map(|(_, w)| w).unwrap_or(4.0);
                            st.stroke = Some((c, w));
                        }
                    }
                }
            }
        }
        self.picker = None;
        self.invalidate();
    }

    /// Image slot: portal file picker on a background thread, then swap
    /// the pixmap in place (layout/transform/slot preserved).
    fn pick_slot_image(&mut self, idx: usize, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        cx.spawn(async move |_this, cx: &mut AsyncApp| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Chonk — image for slot")
                        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "bmp", "gif"])
                        .pick_file()
                })
                .await;
            let Some(p) = picked else { return };
            let _ = me.update(cx, |v, cx| {
                v.fill_slot_image(idx, &p.to_string_lossy());
                cx.notify();
            });
        })
        .detach();
    }

    /// Fill image slot of layer `idx` from `path`, scaling to the slot's
    /// display size (template::fill_image keeps layout intact).
    fn fill_slot_image(&mut self, idx: usize, path: &str) {
        let name = match self.doc.layers.get(idx).and_then(|l| l.slot.as_ref()) {
            Some(sl) => sl.name.clone(),
            None => return,
        };
        let pm = match std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| chonk_core::codecs::load_image(&b).map_err(|e| e.to_string()))
        {
            Ok(pm) => pm,
            Err(e) => {
                self.status = Some(format!("slot fill failed: {e}"));
                return;
            }
        };
        self.snapshot();
        // The slot adopts the image's aspect (display width preserved,
        // height follows) instead of stretching the photo into the old box.
        if chonk_core::template::fill_image_fit(&mut self.doc, &name, &pm) {
            self.status = Some(format!("filled slot '{name}' from {path}"));
            self.recomposite();
        } else {
            self.status = Some(format!("slot fill failed: '{name}' is not an image slot"));
        }
    }

    /// Index of the layer's current value in the kind's option list, for
    /// highlighting in the picker.
    fn picker_current(&self, p: &Picker) -> Option<usize> {
        let l = self.doc.layers.get(p.layer)?;
        let style = match &l.kind {
            LayerKind::Text { style, .. } | LayerKind::Bubble { style, .. } => Some(style),
            _ => None,
        };
        match p.kind {
            PickerKind::Font => Some(
                FONTS
                    .iter()
                    .position(|f| Some(*f) == style.map(|s| s.font_family.as_str()))?,
            ),
            PickerKind::Align => Some(match style?.align {
                chonk_core::TextAlign::Left => 0,
                chonk_core::TextAlign::Center => 1,
                chonk_core::TextAlign::Right => 2,
            }),
            PickerKind::Blend => chonk_core::BlendMode::CYCLE
                .iter()
                .position(|b| *b == l.blend),
            PickerKind::BubbleKind => match &l.kind {
                LayerKind::Bubble { kind, .. } => Some(match kind {
                    chonk_core::bubble::BubbleKind::Speech => 0,
                    chonk_core::bubble::BubbleKind::Thought => 1,
                    chonk_core::bubble::BubbleKind::Shout => 2,
                }),
                _ => None,
            },
            PickerKind::Fill | PickerKind::Stroke => {
                let st = style?;
                let c = if kind_is_fill(p.kind) {
                    st.fill
                } else {
                    st.stroke?.0
                };
                let c8 = c.to_color_u8();
                let (cr, cg, cb) = (c8.red() as i32, c8.green() as i32, c8.blue() as i32);
                SWATCHES
                    .iter()
                    .enumerate()
                    .min_by_key(|&(_, sw)| {
                        let (r, g, b) = *sw;
                        let (r, g, b) = (r as i32, g as i32, b as i32);
                        (r - cr) * (r - cr) + (g - cg) * (g - cg) + (b - cb) * (b - cb)
                    })
                    .map(|(i, _)| i)
            }
        }
    }

    fn adjust_rotation(&mut self, delta: f32) {
        if let Some(i) = self.selected {
            self.snapshot_tagged("rot");
            self.set_rotation(i, self.doc.layers[i].transform.rotation_deg + delta);
            self.invalidate();
        }
    }

    /// Set a layer's rotation, keeping its box CENTER fixed on screen.
    /// The render pivot is the layer origin (top-left), so without this
    /// compensation every rot+/rot- click swings the layer across the
    /// canvas by (R_old - R_new) * center — which reads as "rotation is
    /// broken" even when it isn't.
    fn set_rotation(&mut self, i: usize, deg: f32) {
        let (w, h) = layer_size_of(&self.doc, &mut self.renderer, i).unwrap_or((0.0, 0.0));
        let (sx, sy, old) = {
            let l = &self.doc.layers[i];
            (
                l.transform.scale,
                l.transform.sy(),
                l.transform.rotation_deg,
            )
        };
        let (cx, cy) = (w * 0.5, h * 0.5);
        // Doc-space offset of the box center under T(x,y) * S * R.
        let center_off = |deg: f32| -> (f32, f32) {
            let r = deg.to_radians();
            let (rx, ry) = (cx * r.cos() - cy * r.sin(), cx * r.sin() + cy * r.cos());
            (rx * sx, ry * sy)
        };
        let (a, b) = (center_off(old), center_off(deg));
        if let Some(l) = self.doc.layers.get_mut(i) {
            l.transform.rotation_deg = deg.rem_euclid(360.0);
            l.transform.x += a.0 - b.0;
            l.transform.y += a.1 - b.1;
        }
    }

    fn adjust_scale(&mut self, factor: f32) {
        if let Some(i) = self.selected {
            self.snapshot_tagged("scale");
            if let Some(l) = self.doc.layers.get_mut(i) {
                l.transform.scale = (l.transform.scale * factor).clamp(0.02, 50.0);
                if let Some(sy) = l.transform.scale_y {
                    l.transform.scale_y = Some((sy * factor).clamp(0.02, 50.0));
                }
                self.invalidate();
            }
        }
    }

    /// C: resize the canvas to the selected layer's pixel bounds (the layer
    /// moves to the origin and fills the canvas). Undoable.
    fn resize_canvas_to_layer(&mut self) {
        let Some(i) = self.selected else { return };
        let Some((w0, h0)) = layer_size_of(&self.doc, &mut self.renderer, i) else {
            return;
        };
        let (scale, scaley) = (
            self.doc.layers[i].transform.scale.max(0.01),
            self.doc.layers[i].transform.sy().max(0.01),
        );
        let w = (w0 * scale).round().max(1.0) as u32;
        let h = (h0 * scaley).round().max(1.0) as u32;
        self.snapshot();
        self.doc.set_size(w, h);
        if let Some(l) = self.doc.layers.get_mut(i) {
            l.transform.x = 0.0;
            l.transform.y = 0.0;
        }
        self.status = Some(format!("canvas: {w}×{h}"));
        self.invalidate();
    }

    /// Smart-text helpers. All snapshot first (one press = one undo step)
    /// and region-invalidate via layout-only metrics.

    /// L: pick fill/stroke/outline that survive the background under the
    /// selected caption.
    fn legibility_fix(&mut self) {
        let Some(i) = self.selected else { return };
        if !matches!(self.doc.layers[i].kind, LayerKind::Text { .. }) {
            return;
        }
        let old_rect = self.layer_doc_rect(i);
        let Some((fill, stroke, sw, improved)) =
            chonk_core::smart::legibility_suggestion(&mut self.renderer, &self.doc, i)
        else {
            return;
        };
        if !improved {
            self.status = Some("legibility: already good against this background".into());
            return;
        }
        // Snapshot only once we know a change will actually happen.
        self.snapshot_tagged("legibility");
        if let Some(LayerKind::Text { style, .. }) = self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            style.fill = fill;
            style.stroke = Some((stroke, sw));
            self.status = Some(format!(
                "legibility: {} outline {:.0}px",
                if fill.red() > 0.5 {
                    "light fill, dark"
                } else {
                    "dark fill, light"
                },
                sw
            ));
            self.invalidate_caption_edit(i, old_rect);
        }
    }

    /// P: move the selected caption to the clearest area of the canvas
    /// (saliency-scored), then apply the legibility pass.
    fn auto_place(&mut self) {
        let Some(i) = self.selected else { return };
        let Some((tw, th)) = self.layer_doc_rect(i).map(|r| (r.2 - r.0, r.3 - r.1)) else {
            return;
        };
        if !matches!(self.doc.layers[i].kind, LayerKind::Text { .. }) {
            return;
        }
        self.snapshot_tagged("autoplacement");
        let old_rect = self.layer_doc_rect(i);
        let Some((x, y)) =
            chonk_core::smart::best_placement(&mut self.renderer, &self.doc, i, tw, th)
        else {
            return;
        };
        if let Some(l) = self.doc.layers.get_mut(i) {
            l.transform.x = x;
            l.transform.y = y;
        }
        self.legibility_fix(); // snapshots again; two undo steps is honest
        self.invalidate_caption_edit(i, old_rect);
        self.status = Some(format!("placed at ({:.0}, {:.0})", x, y));
    }

    /// I: classic meme treatment on the selected caption — ALL CAPS,
    /// balanced wrap, size dialed to fill the canvas width, white fill +
    /// proportional black outline, top band, centered.
    fn impact_mode(&mut self) {
        let Some(i) = self.selected else { return };
        let is_text = matches!(self.doc.layers[i].kind, LayerKind::Text { .. });
        if !is_text {
            return;
        }
        self.snapshot_tagged("impact");
        let old_rect = self.layer_doc_rect(i);
        let dw = self.doc.width as f32;
        let dh = self.doc.height as f32;
        // 1) uppercase + balanced wrap at a working width.
        let (text, mut style) = match &self.doc.layers[i].kind {
            LayerKind::Text { text, style } => (text.to_uppercase(), style.clone()),
            _ => return,
        };
        style.max_width = Some(dw * 0.9);
        if let Some(w) = chonk_core::smart::balanced_wrap(&mut self.renderer.text, &text, &style) {
            self.set_caption_text(i, &w);
        } else {
            self.set_caption_text(i, &text);
        }
        // 2) auto size: largest font whose wrapped block fits 90% width and
        //    35% height (binary search on layout metrics, ~8 passes).
        let text_now = self.selected_text().unwrap_or_default().to_string();
        let mut lo = 8.0f32;
        let mut hi = 400.0f32;
        style.fill = sk::Color::from_rgba8(252, 252, 252, 255);
        style.fit_box = None;
        for _ in 0..9 {
            let mid = (lo + hi) * 0.5;
            style.font_size = mid;
            style.stroke = Some((
                sk::Color::from_rgba8(10, 10, 12, 230),
                chonk_core::smart::auto_stroke_width(mid),
            ));
            let fits = self
                .renderer
                .text
                .layout_size(&text_now, &style)
                .is_some_and(|(w, h)| w <= dw * 0.9 && h <= dh * 0.35);
            if fits {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        style.font_size = lo;
        style.stroke = Some((
            sk::Color::from_rgba8(10, 10, 12, 230),
            chonk_core::smart::auto_stroke_width(lo),
        ));
        style.align = chonk_core::TextAlign::Center;
        let (tw, _th) = self
            .renderer
            .text
            .layout_size(&text_now, &style)
            .unwrap_or((dw * 0.9, lo * 1.2));
        if let Some(l) = self.doc.layers.get_mut(i) {
            l.kind = LayerKind::Text {
                text: text_now,
                style,
            };
            l.transform.x = ((dw - tw) / 2.0).max(0.0);
            l.transform.y = (dh * 0.03).max(0.0);
            l.transform.scale = 1.0;
            l.transform.rotation_deg = 0.0;
        }
        self.invalidate_caption_edit(i, old_rect);
        self.status = Some(format!("impact mode: {:.0}pt", lo));
    }

    /// Replace a caption's text without touching anything else.
    fn set_caption_text(&mut self, i: usize, text: &str) {
        if let Some(LayerKind::Text { text: t, .. } | LayerKind::Bubble { text: t, .. }) =
            self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            *t = text.to_string();
        }
    }

    /// Nudge the selected caption's font size by a factor (clamped).
    /// Tagged snapshot: a held-key burst coalesces into one undo step.
    fn adjust_font_size(&mut self, factor: f32) {
        let Some(i) = self.selected else { return };
        let is_text = matches!(
            self.doc.layers[i].kind,
            chonk_core::LayerKind::Text { .. } | chonk_core::LayerKind::Bubble { .. }
        );
        if !is_text {
            return;
        }
        // fit_box captions ignore the requested size (auto-fit re-clamps it,
        // so +/- presses just burn in dead range and the raster jitters a
        // hair per press). The first size press releases the fit: adopt the
        // effective rendered size, drop the box, then scale normally.
        let effective = match self.doc.layers.get(i).map(|l| &l.kind) {
            Some(LayerKind::Text { text, style }) if style.fit_box.is_some() => self
                .renderer
                .text
                .render(text, style)
                .map(|rt| rt.font_size),
            _ => None,
        };
        self.snapshot_tagged("fontsize");
        let old_rect = self.layer_doc_rect(i);
        if let Some(LayerKind::Bubble { style, .. }) =
            self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            // Bubble text auto-fits to the box; font_size is its CAP.
            style.font_size = (style.font_size * factor).clamp(6.0, 2000.0);
            self.status = Some(format!("bubble size cap: {:.0} pt", style.font_size));
            self.invalidate_caption_edit(i, old_rect);
            return;
        }
        if let Some(LayerKind::Text { style, .. }) = self.doc.layers.get_mut(i).map(|l| &mut l.kind)
        {
            let released = style.fit_box.take().is_some();
            if released {
                style.font_size = effective.unwrap_or(style.font_size);
            }
            style.font_size = (style.font_size * factor).clamp(6.0, 2000.0);
            self.status = Some(if released {
                format!("fit box released: {:.0} pt", style.font_size)
            } else {
                format!("font size: {:.0} pt", style.font_size)
            });
            self.invalidate_caption_edit(i, old_rect);
        }
    }

    /// Deep-fry the selected image layer on a background thread.
    /// Each `F` walks the ladder (mild -> medium -> heavy -> ultra);
    /// the snapshot happens up front so one press = one undo step.
    fn fry_selected(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.selected else { return };
        let targets: Vec<sk::Pixmap> = match &self.doc.layers[i].kind {
            chonk_core::LayerKind::Image { pixmap } => vec![pixmap.clone()],
            chonk_core::LayerKind::AnimatedImage { image } => image.frames.clone(),
            _ => {
                self.status = Some("fry needs an image layer".into());
                return;
            }
        };
        self.snapshot();
        // Ladder position lives on the layer (undo restores it with the
        // pixels); bump it up front so rapid presses walk the ladder.
        let rung =
            (self.doc.layers[i].fry_depth as usize).min(chonk_core::fry::FRY_LADDER.len() - 1);
        self.doc.layers[i].fry_depth = self.doc.layers[i].fry_depth.saturating_add(1);
        let spec = chonk_core::fry::FRY_LADDER[rung];
        let name = chonk_core::fry::FRY_NAMES[rung];
        self.busy = true;
        self.status = Some(format!("deep-frying: {name}"));
        let me = cx.entity().downgrade();
        cx.spawn(async move |_this, cx: &mut AsyncApp| {
            let fried = cx
                .background_executor()
                .spawn(async move {
                    targets
                        .iter()
                        .map(|pm| chonk_core::fry::fry(pm, &spec))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = me.update(cx, |v, cx| {
                v.busy = false;
                if let Some(l) = v.doc.layers.get_mut(i) {
                    match &mut l.kind {
                        chonk_core::LayerKind::Image { pixmap } => {
                            if let Some(f) = fried.into_iter().next() {
                                *pixmap = f;
                            }
                        }
                        chonk_core::LayerKind::AnimatedImage { image } => {
                            image.frames = fried;
                        }
                        _ => {}
                    }
                    v.invalidate();
                    v.status = Some(format!("deep-fried: {name}"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Mark/unmark the selected layer as a template slot (S).
    /// Called from mouse-move handlers while a platform file drag may be
    /// active: stage 1 lights up when the drag enters the window, and
    /// the hover slot is re-evaluated from hit-testing every move (the
    /// parent panel clears it before child rows re-assert).
    fn track_file_drag(&mut self, dragging: bool) -> bool {
        let mut changed = false;
        if dragging != self.file_drag_active {
            self.file_drag_active = dragging;
            self.status = if dragging {
                Some("file drag: drop on the canvas, or onto a [I] slot row".into())
            } else if self
                .status
                .as_deref()
                .is_some_and(|s| s.starts_with("file drag:"))
            {
                None
            } else {
                self.status.clone()
            };
            changed = true;
        }
        changed
    }

    /// Stage-2 hover clear for regions that are NOT image-slot rows.
    /// (gpui gives no usable intra-window MouseExit, and ancestor
    /// listeners can fire after child ones, so clearing lives on the
    /// sibling regions instead of the panel container.)
    fn clear_slot_hover(&mut self) -> bool {
        self.file_hover_slot.take().is_some()
    }

    fn end_file_drag(&mut self) -> bool {
        if self.file_drag_active || self.file_hover_slot.is_some() {
            self.file_drag_active = false;
            self.file_hover_slot = None;
            if self
                .status
                .as_deref()
                .is_some_and(|s| s.starts_with("file drag:"))
            {
                self.status = None;
            }
            return true;
        }
        false
    }

    fn toggle_slot(&mut self) {
        let Some(i) = self.selected else { return };
        // SVG slots have no fill path yet — don't touch history at all.
        match self.doc.layers.get(i).map(|l| &l.kind) {
            Some(chonk_core::LayerKind::Svg { .. }) | None => return,
            _ => {}
        }
        self.snapshot();
        // First free slotN name (computed before the mutable borrow below).
        let used: Vec<String> = self
            .doc
            .layers
            .iter()
            .filter_map(|x| x.slot.as_ref().map(|s| s.name.clone()))
            .collect();
        // Native layer size for the slot box (borrow-safe: before get_mut).
        let lsize = layer_size_of(&self.doc, &mut self.renderer, i);
        if let Some(l) = self.doc.layers.get_mut(i) {
            if l.slot.is_some() {
                l.slot = None;
                l.slot_box = None;
            } else {
                let kind = match &l.kind {
                    chonk_core::LayerKind::Text { .. } | chonk_core::LayerKind::Bubble { .. } => {
                        chonk_core::SlotKind::Text
                    }
                    chonk_core::LayerKind::Image { .. }
                    | chonk_core::LayerKind::AnimatedImage { .. } => chonk_core::SlotKind::Image,
                    chonk_core::LayerKind::Svg { .. } | chonk_core::LayerKind::Arrow { .. } => {
                        return;
                    }
                };
                let mut n = 1;
                let name = loop {
                    let cand = format!("slot{n}");
                    if !used.contains(&cand) {
                        break cand;
                    }
                    n += 1;
                };
                l.slot = Some(chonk_core::Slot { name, kind });
                // Image slots remember their box so fills never drift.
                if kind == chonk_core::SlotKind::Image {
                    if let Some((w0, h0)) = lsize {
                        l.slot_box = Some((w0 * l.transform.scale, h0 * l.transform.sy()));
                    }
                }
            }
            self.invalidate();
        }
    }

    /// Cycle the selected layer's blend mode (dir = +1 / -1 through CYCLE).
    fn cycle_blend(&mut self, dir: i32) {
        if let Some(i) = self.selected {
            self.snapshot_tagged("blend");
            if let Some(l) = self.doc.layers.get_mut(i) {
                let pos = chonk_core::BlendMode::CYCLE
                    .iter()
                    .position(|b| *b == l.blend)
                    .unwrap_or(0);
                let n = chonk_core::BlendMode::CYCLE.len() as i64;
                let next = ((pos as i64 + dir as i64).rem_euclid(n)) as usize;
                l.blend = chonk_core::BlendMode::CYCLE[next];
                self.status = Some(format!("blend: {}", l.blend.short_name()));
                self.invalidate();
            }
        }
    }

    /// Swap a layer with its neighbor (dir=1 moves it up the stack).
    fn move_layer(&mut self, i: usize, dir: i32) {
        self.snapshot();
        let n = self.doc.layers.len();
        let j = if dir > 0 {
            i + 1
        } else {
            match i.checked_sub(1) {
                Some(j) => j,
                None => return,
            }
        };
        if j >= n {
            return;
        }
        self.doc.layers.swap(i, j);
        self.select(Some(j));
        self.invalidate();
    }
}

fn drag_debug() -> bool {
    std::env::var("CHONK_DRAG").is_ok()
}

fn main() {
    application().run(|cx: &mut App| {
        // CHONK_KEYS=1: log every observed keystroke + resolved action to
        // stderr (debug aid for binding mismatches; costs nothing off).
        if std::env::var("CHONK_KEYS").is_ok() {
            cx.observe_keystrokes(|ev, _window, _cx| {
                let ks = &ev.keystroke;
                eprintln!(
                    "KEY key={:?} char={:?} mods={:?} action={} ctx={:?}",
                    ks.key,
                    ks.key_char,
                    ks.modifiers,
                    ev.action.as_ref().map(|_| "resolved").unwrap_or("none"),
                    ev.context_stack,
                );
            })
            .detach();
        }
        let bounds = Bounds::centered(None, size(px(1100.0), px(900.0)), cx);
        let view = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |window, cx| {
                    window.set_window_title("Chonk".into());
                    cx.new(MemeView::new)
                },
            )
            .unwrap();
        // Optional file argument: chonk-app image.png|photo.jpg|anim.gif|art.svg
        if let Some(path) = std::env::args().nth(1) {
            let label = path.clone();
            view.update(cx, |v, _window, _cx| match load_path(&mut v.doc, &path) {
                Ok(idx) => {
                    v.select(idx);
                    v.recomposite();
                    v.status = Some(format!("loaded {}", label));
                }
                Err(e) => eprintln!("chonk: {e}"),
            })
            .ok();
            view.update(cx, |_v, window, _cx| {
                window.set_window_title(format!("Chonk — {label}").as_str());
            })
            .ok();
        }
        cx.bind_keys([
            KeyBinding::new("q", ToggleQuote, Some(CHONK_CTX)),
            KeyBinding::new("t", AddText, Some(CHONK_CTX)),
            // Speech bubble: arms click-to-place, like T for captions.
            KeyBinding::new("b", AddBubble, Some(CHONK_CTX)),
            // Point the selected bubble's tail at the nearest face.
            KeyBinding::new("a", AimAtFace, Some(CHONK_CTX)),
            KeyBinding::new("v", AddArrow, Some(CHONK_CTX)),
            KeyBinding::new("delete", DeleteLayer, Some(CHONK_CTX)),
            KeyBinding::new("backspace", DeleteLayer, Some(CHONK_CTX)),
            KeyBinding::new("up", NudgeUp, Some(CHONK_CTX)),
            KeyBinding::new("down", NudgeDown, Some(CHONK_CTX)),
            KeyBinding::new("left", NudgeLeft, Some(CHONK_CTX)),
            KeyBinding::new("right", NudgeRight, Some(CHONK_CTX)),
            KeyBinding::new("space", TogglePlay, Some(CHONK_CTX)),
            KeyBinding::new("enter", EditCaption, Some(CHONK_CTX)),
            KeyBinding::new("e", ExportPng, Some(CHONK_CTX)),
            KeyBinding::new("j", ExportJpg, Some(CHONK_CTX)),
            KeyBinding::new("w", ExportWebp, Some(CHONK_CTX)),
            KeyBinding::new("g", ExportGif, Some(CHONK_CTX)),
            KeyBinding::new("0", ResetView, Some(CHONK_CTX)),
            KeyBinding::new("ctrl-o", OpenFile, Some(CHONK_CTX)),
            KeyBinding::new("ctrl-s", SaveAs, Some(CHONK_CTX)),
            KeyBinding::new("tab", CycleUp, Some(CHONK_CTX)),
            KeyBinding::new("shift-tab", CycleDown, Some(CHONK_CTX)),
            KeyBinding::new("ctrl-t", ToggleTheme, Some(CHONK_CTX)),
            KeyBinding::new("ctrl-z", Undo, Some(CHONK_CTX)),
            KeyBinding::new("ctrl-y", Redo, Some(CHONK_CTX)),
            KeyBinding::new("ctrl-shift-z", Redo, Some(CHONK_CTX)),
            KeyBinding::new("]", OpacityUp, Some(CHONK_CTX)),
            // Font size on the selected caption. On this Wayland setup the
            // compositor folds shift into the keysym: Shift+= arrives as
            // key "+" with NO shift modifier (verified via CHONK_KEYS=1),
            // so the plain shifted-symbol spellings are the ones that match.
            KeyBinding::new("+", FontSizeUp, Some(CHONK_CTX)),
            KeyBinding::new("_", FontSizeDown, Some(CHONK_CTX)),
            // Fallbacks for backends that report physical key + shift.
            KeyBinding::new("shift-+", FontSizeUp, Some(CHONK_CTX)),
            KeyBinding::new("shift-_", FontSizeDown, Some(CHONK_CTX)),
            KeyBinding::new("shift-=", FontSizeUp, Some(CHONK_CTX)),
            KeyBinding::new("shift--", FontSizeDown, Some(CHONK_CTX)),
            KeyBinding::new("[", OpacityDown, Some(CHONK_CTX)),
            KeyBinding::new(".", BlendNext, Some(CHONK_CTX)),
            KeyBinding::new(",", BlendPrev, Some(CHONK_CTX)),
            KeyBinding::new("s", ToggleSlot, Some(CHONK_CTX)),
            // Resize canvas to the selected layer's bounds.
            KeyBinding::new("c", ResizeCanvas, Some(CHONK_CTX)),
            // Smart text: L legibility fix · P auto-place · I impact mode.
            KeyBinding::new("l", LegibilityFix, Some(CHONK_CTX)),
            KeyBinding::new("p", AutoPlace, Some(CHONK_CTX)),
            KeyBinding::new("i", ImpactMode, Some(CHONK_CTX)),
            KeyBinding::new("f", FryLayer, Some(CHONK_CTX)),
            KeyBinding::new("ctrl-c", CopyLayer, Some(CHONK_CTX)),
            KeyBinding::new("ctrl-v", Paste, Some(CHONK_CTX)),
            KeyBinding::new("escape", CancelPending, Some(CHONK_CTX)),
            KeyBinding::new("=", ZoomIn, Some(CHONK_CTX)),
            KeyBinding::new("-", ZoomOut, Some(CHONK_CTX)),
            // While editing, printable keys must NOT match any binding — they
            // flow to the EntityInputHandler instead.
            KeyBinding::new("enter", InsertNewline, Some(CHONK_EDIT_CTX)),
            KeyBinding::new("escape", FinishEdit, Some(CHONK_EDIT_CTX)),
            KeyBinding::new("backspace", DeleteChar, Some(CHONK_EDIT_CTX)),
            KeyBinding::new("left", CaretLeft, Some(CHONK_EDIT_CTX)),
            KeyBinding::new("right", CaretRight, Some(CHONK_EDIT_CTX)),
            KeyBinding::new("ctrl-v", PasteText, Some(CHONK_EDIT_CTX)),
            KeyBinding::new("ctrl-z", UndoText, Some(CHONK_EDIT_CTX)),
            KeyBinding::new("ctrl-y", RedoText, Some(CHONK_EDIT_CTX)),
            KeyBinding::new("ctrl-shift-z", RedoText, Some(CHONK_EDIT_CTX)),
            // Picker: Esc closes, Enter picks the first match, Backspace
            // edits the search query (printable keys reach the handler).
            KeyBinding::new("escape", ClosePicker, Some(CHONK_PICKER_CTX)),
            KeyBinding::new("enter", PickFirst, Some(CHONK_PICKER_CTX)),
            KeyBinding::new("backspace", QueryBackspace, Some(CHONK_PICKER_CTX)),
        ]);
        // Focus the view so its key context is live from the first frame.
        view.update(cx, |v, window, cx| window.focus(&v.focus_handle, cx))
            .ok();
        cx.activate(true);
    });
}
