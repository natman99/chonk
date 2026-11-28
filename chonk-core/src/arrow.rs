// Meme arrows: vector strokes with a solid triangular head. Drawn with
// tiny-skia paths (like bubbles), cached like text/bubbles.
//
// Geometry lives in LAYER-LOCAL coordinates (the layer transform places
// and scales them): (x1,y1) is the tail, (x2,y2) the head tip. Curved
// arrows carry an explicit control point so the bow can be steered.

use crate::tiny_skia as sk;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ArrowKind {
    /// Straight shaft.
    Straight,
    /// Quadratic Bezier through the layer's control point.
    Curved,
}

/// Shaft stroke width from which the head size derives (heads scale
/// with the shaft so the proportions stay meme-correct).
pub fn head_len(width: f32) -> f32 {
    (width * 3.5).clamp(8.0, 80.0)
}

/// Stroke padding: half the shaft plus 1px (the head sits inside the
/// point cloud once the shaft is trimmed to the head base).
fn pad_for(width: f32) -> f32 {
    width * 0.5 + 1.0
}

/// Default control point for a fresh curved arrow: bow left of the
/// tail->head line by a quarter of its length.
pub fn default_ctrl(x1: f32, y1: f32, x2: f32, y2: f32) -> (f32, f32) {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let bow = len * 0.25;
    (
        (x1 + x2) * 0.5 - dy / len * bow,
        (y1 + y2) * 0.5 + dx / len * bow,
    )
}

fn ctrl_of(kind: ArrowKind, x1: f32, y1: f32, x2: f32, y2: f32, ctrl: (f32, f32)) -> (f32, f32) {
    match kind {
        ArrowKind::Straight => ((x1 + x2) * 0.5, (y1 + y2) * 0.5),
        ArrowKind::Curved => ctrl,
    }
}

/// Bounding box of the whole stroke (shaft, bow, head, caps), in layer
/// local coordinates: (minx, miny, w, h).
pub fn arrow_bounds(
    kind: ArrowKind,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    ctrl: (f32, f32),
    width: f32,
) -> (f32, f32, f32, f32) {
    let width = width.clamp(1.0, 200.0);
    let pad = pad_for(width);
    let (cx, cy) = ctrl_of(kind, x1, y1, x2, y2, ctrl);
    // The quadratic stays inside the control-point hull, so the three
    // points plus stroke caps bound the stroke exactly.
    let minx = x1.min(x2).min(cx) - pad;
    let miny = y1.min(y2).min(cy) - pad;
    let maxx = x1.max(x2).max(cx) + pad;
    let maxy = y1.max(y2).max(cy) + pad;
    (minx, miny, maxx - minx, maxy - miny)
}

/// Offset from the layer origin to the rendered pixmap origin. Must
/// mirror render_arrow's padding math exactly (same contract as
/// bubble_offset).
pub fn arrow_offset(
    kind: ArrowKind,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    ctrl: (f32, f32),
    width: f32,
) -> (f32, f32) {
    let (minx, miny, _, _) = arrow_bounds(kind, x1, y1, x2, y2, ctrl, width);
    (minx, miny)
}

/// Subdivide quadratic [P0,C,P1] at t, returning the FIRST piece's
/// control point and endpoint (de Casteljau).
fn quad_split(p0: (f32, f32), c: (f32, f32), p1: (f32, f32), t: f32) -> ((f32, f32), (f32, f32)) {
    let lerp = |a: (f32, f32), b: (f32, f32)| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    let q = lerp(lerp(p0, c), lerp(c, p1));
    (lerp(p0, c), q)
}

/// Render the arrow to its own pixmap. Pixmap origin sits at
/// `arrow_offset` relative to the layer origin.
pub fn render_arrow(
    kind: ArrowKind,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    ctrl: (f32, f32),
    width: f32,
    rgba: (u8, u8, u8, u8),
) -> Option<sk::Pixmap> {
    let width = width.clamp(1.0, 200.0);
    let (minx, miny, w, h) = arrow_bounds(kind, x1, y1, x2, y2, ctrl, width);
    let (w, h) = (w.ceil().max(1.0) as u32, h.ceil().max(1.0) as u32);
    let mut pm = sk::Pixmap::new(w, h)?;
    let mut paint = sk::Paint::default();
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    paint.anti_alias = true;

    // Shift local coords into pixmap space.
    let (ax, ay) = (x1 - minx, y1 - miny);
    let (bx, by) = (x2 - minx, y2 - miny);
    let (cx, cy) = {
        let (cx, cy) = ctrl_of(kind, x1, y1, x2, y2, ctrl);
        (cx - minx, cy - miny)
    };
    let hl = head_len(width);

    // Head geometry first: the shaft must STOP at the head base, or the
    // round stroke cap pokes past the tip and the shaft shows through
    // the head's sides — the classic "bad arrow" look.
    let (tdx, tdy) = (bx - cx, by - cy); // end tangent
    let tl = (tdx * tdx + tdy * tdy).sqrt().max(0.001);
    let (dx, dy) = (tdx / tl, tdy / tl);
    let (px, py) = (-dy, dx);

    // Shaft: trimmed back hl*0.9 from the tip along the path.
    let mut path = sk::PathBuilder::new();
    path.move_to(ax, ay);
    match kind {
        ArrowKind::Straight => {
            let full = (bx - ax).hypot(by - ay).max(0.001);
            let back = (hl * 0.9).min(full * 0.99);
            path.line_to(bx - dx * back, by - dy * back);
        }
        ArrowKind::Curved => {
            // Walk the curve backwards from the tip until the arc
            // length reaches the head base; subdivide there and draw
            // the front piece only.
            let p0 = (ax, ay);
            let c = (cx, cy);
            let p1 = (bx, by);
            let at = |t: f32| {
                let u = 1.0 - t;
                (
                    u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p1.0,
                    u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p1.1,
                )
            };
            let steps = 24;
            let mut t_end = 1.0f32;
            let mut acc = 0.0;
            let mut prev = p1;
            for k in 1..=steps {
                let t = 1.0 - k as f32 / steps as f32;
                let q = at(t);
                acc += (prev.0 - q.0).hypot(prev.1 - q.1);
                prev = q;
                if acc >= hl * 0.9 {
                    t_end = t;
                    break;
                }
            }
            let (sc, se) = quad_split(p0, c, p1, t_end);
            path.quad_to(sc.0, sc.1, se.0, se.1);
        }
    }
    if let Some(path) = path.finish() {
        let mut stroke = sk::Stroke::default();
        stroke.width = width;
        stroke.line_cap = sk::LineCap::Round;
        pm.stroke_path(&path, &paint, &stroke, sk::Transform::default(), None);
    }

    // Head: solid triangle, tip at (bx,by), base back along the tangent.
    let hw = hl * 0.45;
    let mut head = sk::PathBuilder::new();
    head.move_to(bx, by);
    head.line_to(bx - dx * hl + px * hw, by - dy * hl + py * hw);
    head.line_to(bx - dx * hl - px * hw, by - dy * hl - py * hw);
    head.close();
    if let Some(head) = head.finish() {
        pm.fill_path(
            &head,
            &paint,
            sk::FillRule::Winding,
            sk::Transform::default(),
            None,
        );
    }
    Some(pm)
}
