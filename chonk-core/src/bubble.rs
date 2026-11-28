//! Speech/thought/shout bubbles: vector shape + auto-fit text inside.
//! Drawn with tiny-skia paths (no images), cached like text.

use crate::document::TextStyle;
use crate::text::TextEngine;
use crate::tiny_skia as sk;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum BubbleKind {
    /// Rounded rect + solid triangle tail (classic speech).
    Speech,
    /// Cloud ellipse + three diminishing circles toward the tail.
    Thought,
    /// Jagged starburst + sharp spike tail (angry/loud).
    Shout,
}

/// A rendered bubble: pixmap plus the offset from the bubble BOX origin to
/// the pixmap origin (the tail can stick out past the box).
pub struct RenderedBubble {
    pub pixmap: sk::Pixmap,
    pub off: (f32, f32),
}

/// Offset from the bubble BOX origin to the rendered pixmap origin
/// (the tail can stick out past the box). Must mirror render_bubble's
/// padding math exactly.
pub fn bubble_offset(_kind: BubbleKind, w: f32, h: f32, tail: (f32, f32)) -> (f32, f32) {
    let (minx, miny, _, _) = bubble_sprite_rect(w, h, tail);
    (minx, miny)
}

/// The bubble's painted extent in BOX coordinates: (minx, miny, w, h).
/// The box plus the tail overhang and the stroke pad — i.e. exactly the
/// pixmap `render_bubble` allocates. Anything that computes a dirty region
/// for a moving bubble must use this: the tail usually sticks out past the
/// box (aim_bubble points it at a face), and a box-only rect leaves the
/// vacated tail painted on the canvas (drag "smearing").
pub fn bubble_sprite_rect(w: f32, h: f32, tail: (f32, f32)) -> (f32, f32, f32, f32) {
    let w = w.max(20.0);
    let h = h.max(20.0);
    let stroke_w = (w.min(h) * 0.03).clamp(2.0, 10.0);
    let pad = stroke_w + 1.0;
    let minx = tail.0.min(0.0) - pad;
    let miny = tail.1.min(0.0) - pad;
    let maxx = w.max(tail.0) + pad;
    let maxy = h.max(tail.1) + pad + stroke_w;
    (minx, miny, maxx - minx, maxy - miny)
}

/// Shared between render_bubble and the UI (caret placement): the inner
/// text style (auto-fit to the box) plus the fitted block and where it
/// sits inside the box.
pub fn inner_text_layout(
    engine: &mut TextEngine,
    kind: BubbleKind,
    text: &str,
    style: &TextStyle,
    w: f32,
    h: f32,
) -> Option<(
    TextStyle,
    std::sync::Arc<crate::text::RenderedText>,
    f32,
    f32,
)> {
    let w = w.max(20.0);
    let h = h.max(20.0);
    let stroke_w = (w.min(h) * 0.03).clamp(2.0, 10.0);
    // Starbursts have deep spikes: text must clear a much bigger margin
    // than the smooth-edged kinds or it collides with the outline.
    let inset = w.min(h)
        * match kind {
            BubbleKind::Shout => 0.30,
            BubbleKind::Thought => 0.18,
            BubbleKind::Speech => 0.12,
        }
        + stroke_w;
    let iw = (w - inset * 2.0).max(10.0);
    let ih = (h - inset * 2.0).max(10.0);
    let tstyle = TextStyle {
        max_width: Some(iw),
        fit_box: Some((iw, ih)),
        // The style's font_size acts as a CAP for bubble text: the fit
        // search starts there instead of an unbounded 2000pt.
        font_size: style.font_size.min(2000.0).max(6.0),
        align: crate::document::TextAlign::Center,
        ..style.clone()
    };
    let rt = engine.render(text, &tstyle)?;
    let tx = inset + (iw - rt.pixmap.width() as f32) * 0.5;
    let ty = inset + (ih - rt.pixmap.height() as f32) * 0.5;
    Some((tstyle, rt, tx, ty))
}

/// Render a bubble of box size (w, h) with its tail tip at (tx, ty) in box
/// coordinates. Text is auto-fit into the box with generous padding.
pub fn render_bubble(
    engine: &mut TextEngine,
    text: &str,
    style: &TextStyle,
    kind: BubbleKind,
    w: f32,
    h: f32,
    tail: (f32, f32),
) -> Option<sk::Pixmap> {
    let w = w.max(20.0);
    let h = h.max(20.0);
    let stroke_w = (w.min(h) * 0.03).clamp(2.0, 10.0);

    // Tail extent widens the pixmap; keep the box at a known offset.
    let (minx, miny, sw, sh) = bubble_sprite_rect(w, h, tail);
    let (maxx, maxy) = (minx + sw, miny + sh);
    let (minx, miny, sw, sh) = bubble_sprite_rect(w, h, tail);
    // The pixmap spans box coords [minx,maxx] x [miny,maxy], so its size is
    // the sprite EXTENT, not the max corner: sizing it by maxx/maxy drops
    // exactly the tail's negative overhang, chopping the body on the side
    // opposite the tail (visible for up/left tails; down-right tails have
    // no overhang, which is why the default looked fine).
    let pw = sw.ceil().max(1.0) as u32;
    let ph = sh.ceil().max(1.0) as u32;
    let mut pm = sk::Pixmap::new(pw, ph)?;
    let ox = -minx;
    let oy = -miny;

    let mut body = sk::PathBuilder::new();
    match kind {
        BubbleKind::Speech => {
            let r = (w.min(h) * 0.18).min(40.0);
            rounded_rect(&mut body, 0.0, 0.0, w, h, r);
            // Triangle tail, base on the edge the tip exits through.
            let (b1, b2) = tail_base(w, h, r, tail, w * 0.18);
            body.move_to(b1.0, b1.1);
            body.line_to(tail.0, tail.1);
            body.line_to(b2.0, b2.1);
            body.close();
        }
        BubbleKind::Thought => {
            ellipse(&mut body, w * 0.5, h * 0.5, w * 0.5, h * 0.5);
        }
        BubbleKind::Shout => {
            // Starburst: alternate outer/inner radii around the box.
            let cx = w * 0.5;
            let cy = h * 0.5;
            let spikes = 14;
            for i in 0..spikes * 2 {
                let a = std::f32::consts::PI * 2.0 * i as f32 / (spikes * 2) as f32;
                let outer = i % 2 == 0;
                let rx = w * 0.5 * if outer { 1.0 } else { 0.78 };
                let ry = h * 0.5 * if outer { 1.0 } else { 0.78 };
                let (px, py) = (cx + a.cos() * rx, cy + a.sin() * ry);
                if i == 0 {
                    body.move_to(px, py);
                } else {
                    body.line_to(px, py);
                }
            }
            body.close();
            // Sharp spike tail.
            let (b1, b2) = tail_base(w, h, 0.0, tail, w * 0.10);
            body.move_to(b1.0, b1.1);
            body.line_to(tail.0, tail.1);
            body.line_to(b2.0, b2.1);
            body.close();
        }
    }
    let body = body.finish()?;

    let mut paint = sk::Paint::default();
    paint.set_color_rgba8(255, 255, 255, 245);
    pm.fill_path(
        &body,
        &paint,
        sk::FillRule::Winding,
        sk::Transform::from_translate(ox, oy),
        None,
    );
    let mut spaint = sk::Paint::default();
    spaint.set_color_rgba8(10, 10, 12, 255);
    spaint.anti_alias = true;
    pm.stroke_path(
        &body,
        &spaint,
        &sk::Stroke {
            width: stroke_w,
            miter_limit: 6.0,
            line_cap: sk::LineCap::Round,
            line_join: sk::LineJoin::Round,
            dash: None,
        },
        sk::Transform::from_translate(ox, oy),
        None,
    );

    // Thought tails: three diminishing circles toward the tip.
    if kind == BubbleKind::Thought {
        let ex = w * 0.35; // rim anchor on the ellipse
        let ey = h * 0.86;
        for i in 0..3 {
            let t = 0.35 + 0.30 * i as f32;
            let (px, py) = (ex + (tail.0 - ex) * t, ey + (tail.1 - ey) * t);
            let r = (stroke_w * (3.2 - 0.9 * i as f32)).max(2.0);
            let mut c = sk::PathBuilder::new();
            ellipse(&mut c, px, py, r, r);
            if let Some(cp) = c.finish() {
                pm.fill_path(
                    &cp,
                    &paint,
                    sk::FillRule::Winding,
                    sk::Transform::from_translate(ox, oy),
                    None,
                );
                pm.stroke_path(
                    &cp,
                    &spaint,
                    &sk::Stroke {
                        width: stroke_w * 0.8,
                        miter_limit: 4.0,
                        line_cap: sk::LineCap::Round,
                        line_join: sk::LineJoin::Round,
                        dash: None,
                    },
                    sk::Transform::from_translate(ox, oy),
                    None,
                );
            }
        }
    }

    // Text inside, auto-fit with padding (shared layout with the UI caret).
    if let Some((_tstyle, rt, tx, ty)) = inner_text_layout(engine, kind, text, style, w, h) {
        pm.draw_pixmap(
            (tx - rt.block_offset.0 + ox) as i32,
            (ty - rt.block_offset.1 + oy) as i32,
            rt.pixmap.as_ref(),
            &sk::PixmapPaint::default(),
            sk::Transform::default(),
            None,
        );
    }
    Some(pm)
}

fn rounded_rect(pb: &mut sk::PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let r = r.min(w * 0.5).min(h * 0.5);
    pb.move_to(x + r, y);
    pb.cubic_to(x + w - r, y, x + w, y + r, x + w, y + r);
    pb.cubic_to(x + w, y + h - r, x + w - r, y + h, x + w - r, y + h);
    pb.cubic_to(x + r, y + h, x, y + h - r, x, y + h - r);
    pb.cubic_to(x, y + r, x + r, y, x + r, y);
    pb.close();
}

fn ellipse(pb: &mut sk::PathBuilder, cx: f32, cy: f32, rx: f32, ry: f32) {
    // Four-arc cubic approximation (kappa).
    let k = 0.5523;
    pb.move_to(cx + rx, cy);
    pb.cubic_to(cx + rx, cy + ry * k, cx + rx * k, cy + ry, cx, cy + ry);
    pb.cubic_to(cx - rx * k, cy + ry, cx - rx, cy + ry * k, cx - rx, cy);
    pb.cubic_to(cx - rx, cy - ry * k, cx - rx * k, cy - ry, cx, cy - ry);
    pb.cubic_to(cx + rx * k, cy - ry, cx + rx, cy - ry * k, cx + rx, cy);
    pb.close();
}

/// The tail's triangular base: anchored on whichever box edge the tip
/// exits through, inset slightly so it merges with the outline. Anchoring
/// on the exit edge is what keeps an upward or sideways tail from spiking
/// through the body. `span` is the base width along that edge.
pub fn tail_base(w: f32, h: f32, r: f32, tail: (f32, f32), span: f32) -> ((f32, f32), (f32, f32)) {
    let (cx, cy) = (w * 0.5, h * 0.5);
    let (dx, dy) = (tail.0 - cx, tail.1 - cy);
    let span = span.max(6.0);
    if dx.abs() < 1e-6 && dy.abs() < 1e-6 {
        let bx = w * 0.30;
        return ((bx, h - r * 0.5), (bx + span, h - r * 0.5));
    }
    // Ray from the box center toward the tip: which edge does it cross?
    let tx = if dx.abs() > 1e-6 {
        cx / dx.abs()
    } else {
        f32::MAX
    };
    let ty = if dy.abs() > 1e-6 {
        cy / dy.abs()
    } else {
        f32::MAX
    };
    if ty <= tx {
        let ex = cx + dx * ty;
        let y = if dy > 0.0 { h - r * 0.5 } else { r * 0.5 };
        let lo = (ex - span * 0.5).clamp(r, (w - r - span).max(r));
        ((lo, y), (lo + span, y))
    } else {
        let ey = cy + dy * tx;
        let x = if dx > 0.0 { w - r * 0.5 } else { r * 0.5 };
        let lo = (ey - span * 0.5).clamp(r, (h - r - span).max(r));
        ((x, lo), (x, lo + span))
    }
}

/// Smart bubble placement around faces. Given a candidate body at (bx, by)
/// of size (bw, bh) and face rects (x, y, w, h) in the SAME coordinate
/// space, return the body position plus the box-local tail tip so that:
///
/// * the tail points at the NEAREST face center (out through the body
///   border, extended toward but never past the face center), and
/// * the body never covers the face: if it overlaps, it is pushed out
///   along the face rect's smallest penetration, then clamped into the
///   canvas.
///
/// Returns None when there are no faces (caller keeps its own default).
pub fn aim_bubble(
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
    faces: &[(f32, f32, f32, f32)],
    canvas_w: f32,
    canvas_h: f32,
) -> Option<(f32, f32, (f32, f32))> {
    let (bw, bh) = (bw.max(20.0), bh.max(20.0));
    let nearest = faces.iter().min_by(|a, b| {
        let d = |r: &(f32, f32, f32, f32)| {
            let px = r.0 + r.2 * 0.5 - (bx + bw * 0.5);
            let py = r.1 + r.3 * 0.5 - (by + bh * 0.5);
            px * px + py * py
        };
        d(a).total_cmp(&d(b))
    })?;
    let (fx, fy, fw, fh) = *nearest;
    let fc = (fx + fw * 0.5, fy + fh * 0.5);
    let (mut bx, mut by) = (bx, by);
    // Push the body out of the face rect along its smallest penetration.
    let ox = (bx + bw).min(fx + fw) - bx.max(fx);
    let oy = (by + bh).min(fy + fh) - by.max(fy);
    if ox > 0.0 && oy > 0.0 {
        if ox < oy {
            if bx + bw * 0.5 < fc.0 {
                bx -= ox;
            } else {
                bx += ox;
            }
        } else if by + bh * 0.5 < fc.1 {
            by -= oy;
        } else {
            by += oy;
        }
        bx = bx.clamp(0.0, (canvas_w - bw).max(0.0));
        by = by.clamp(0.0, (canvas_h - bh).max(0.0));
    }
    // Tail: ray from the body center toward the face center, out through
    // the box border, extended toward (but not past) the face center.
    let bc = (bx + bw * 0.5, by + bh * 0.5);
    let (dx, dy) = (fc.0 - bc.0, fc.1 - bc.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return Some((bx, by, (bw * 0.5, bh * 1.35)));
    }
    let (ux, uy) = (dx / len, dy / len);
    let tx = if ux.abs() > 1e-6 {
        (bw * 0.5) / ux.abs()
    } else {
        f32::MAX
    };
    let ty = if uy.abs() > 1e-6 {
        (bh * 0.5) / uy.abs()
    } else {
        f32::MAX
    };
    let ext = (bw.min(bh) * 0.35).clamp(24.0, 260.0);
    let reach = (tx.min(ty) + ext).min(len);
    // Tail tips are box-ORIGIN relative (render_bubble's convention).
    Some((bx, by, (bw * 0.5 + ux * reach, bh * 0.5 + uy * reach)))
}
