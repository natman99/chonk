// Meme arrows: vector strokes with a solid triangular head. Drawn with
// tiny-skia paths (like bubbles), cached like text/bubbles.
//
// Geometry lives in LAYER-LOCAL coordinates (the layer transform places
// and scales them): (x1,y1) is the tail, (x2,y2) the head tip.

use crate::tiny_skia as sk;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ArrowKind {
    /// Straight shaft.
    Straight,
    /// Quadratic bow: control point offset perpendicular from the mid,
    /// so the arrow curves around whatever it points past.
    Curved,
}

/// Shaft stroke width from which the head size derives (heads scale
/// with the shaft so the proportions stay meme-correct).
pub fn head_len(width: f32) -> f32 {
    (width * 3.5).clamp(8.0, 80.0)
}

/// Stroke padding: half the shaft plus head overshoot plus 1px.
fn pad_for(width: f32) -> f32 {
    width * 0.5 + head_len(width) + 1.0
}

/// Control point of the curved variant (mid + perpendicular bow).
fn ctrl(kind: ArrowKind, x1: f32, y1: f32, x2: f32, y2: f32) -> (f32, f32) {
    match kind {
        ArrowKind::Straight => ((x1 + x2) * 0.5, (y1 + y2) * 0.5),
        ArrowKind::Curved => {
            let (dx, dy) = (x2 - x1, y2 - y1);
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            // Bow to the left of the tail->head direction.
            let bow = len * 0.25;
            ((x1 + x2) * 0.5 - dy / len * bow, (y1 + y2) * 0.5 + dx / len * bow)
        }
    }
}

/// Bounding box of the whole stroke (shaft, bow, head, caps), in layer
/// local coordinates: (minx, miny, w, h).
pub fn arrow_bounds(kind: ArrowKind, x1: f32, y1: f32, x2: f32, y2: f32, width: f32) -> (f32, f32, f32, f32) {
    let width = width.clamp(1.0, 200.0);
    let pad = pad_for(width);
    let (cx, cy) = ctrl(kind, x1, y1, x2, y2);
    // The curve's extremum is at most at the control point's pull; the
    // head overshoots backwards along the shaft. Sample generously.
    let hl = head_len(width);
    let ang = (y2 - cy).atan2(x2 - cx);
    let bx = x2 - ang.cos() * hl;
    let by = y2 - ang.sin() * hl;
    let minx = x1.min(x2).min(cx).min(bx) - pad;
    let miny = y1.min(y2).min(cy).min(by) - pad;
    let maxx = x1.max(x2).max(cx).max(bx) + pad;
    let maxy = y1.max(y2).max(cy).max(by) + pad;
    (minx, miny, maxx - minx, maxy - miny)
}

/// Offset from the layer origin to the rendered pixmap origin. Must
/// mirror render_arrow's padding math exactly (same contract as
/// bubble_offset).
pub fn arrow_offset(kind: ArrowKind, x1: f32, y1: f32, x2: f32, y2: f32, width: f32) -> (f32, f32) {
    let (minx, miny, _, _) = arrow_bounds(kind, x1, y1, x2, y2, width);
    (minx, miny)
}

/// Render the arrow to its own pixmap. Pixmap origin sits at
/// `arrow_offset` relative to the layer origin.
pub fn render_arrow(
    kind: ArrowKind,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    width: f32,
    rgba: (u8, u8, u8, u8),
) -> Option<sk::Pixmap> {
    let width = width.clamp(1.0, 200.0);
    let (minx, miny, w, h) = arrow_bounds(kind, x1, y1, x2, y2, width);
    let (w, h) = (w.ceil().max(1.0) as u32, h.ceil().max(1.0) as u32);
    let mut pm = sk::Pixmap::new(w, h)?;
    let mut paint = sk::Paint::default();
    paint.set_color_rgba8(rgba.0, rgba.1, rgba.2, rgba.3);
    paint.anti_alias = true;

    // Shift local coords into pixmap space.
    let (ax, ay) = (x1 - minx, y1 - miny);
    let (bx, by) = (x2 - minx, y2 - miny);
    let (cx, cy) = {
        let (cx, cy) = ctrl(kind, x1, y1, x2, y2);
        (cx - minx, cy - miny)
    };

    // Shaft.
    let mut path = sk::PathBuilder::new();
    path.move_to(ax, ay);
    match kind {
        ArrowKind::Straight => path.line_to(bx, by),
        ArrowKind::Curved => path.quad_to(cx, cy, bx, by),
    }
    if let Some(path) = path.finish() {
        let mut stroke = sk::Stroke::default();
        stroke.width = width;
        stroke.line_cap = sk::LineCap::Round;
        pm.stroke_path(&path, &paint, &stroke, sk::Transform::default(), None);
    }

    // Head: solid triangle at the tip, oriented along the end tangent
    // (for the curve, the tangent from the control point).
    let hl = head_len(width);
    let hw = hl * 0.45;
    let ang = (by - cy).atan2(bx - cx);
    let (dx, dy) = (ang.cos(), ang.sin());
    let (px, py) = (-dy, dx);
    let mut head = sk::PathBuilder::new();
    head.move_to(bx, by);
    head.line_to(bx - dx * hl + px * hw, by - dy * hl + py * hw);
    head.line_to(bx - dx * hl - px * hw, by - dy * hl - py * hw);
    head.close();
    if let Some(head) = head.finish() {
        pm.fill_path(&head, &paint, sk::FillRule::Winding, sk::Transform::default(), None);
    }
    Some(pm)
}
