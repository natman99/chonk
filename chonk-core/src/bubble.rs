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
    let w = w.max(20.0);
    let h = h.max(20.0);
    let stroke_w = (w.min(h) * 0.03).clamp(2.0, 10.0);
    let pad = stroke_w + 1.0;
    (tail.0.min(0.0) - pad, tail.1.min(0.0) - pad)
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
) -> Option<(TextStyle, std::sync::Arc<crate::text::RenderedText>, f32, f32)> {
    let w = w.max(20.0);
    let h = h.max(20.0);
    let stroke_w = (w.min(h) * 0.03).clamp(2.0, 10.0);
    // Starbursts have deep spikes: text must clear a much bigger margin
    // than the smooth-edged kinds or it collides with the outline.
    let inset = w.min(h) * match kind {
        BubbleKind::Shout => 0.30,
        BubbleKind::Thought => 0.18,
        BubbleKind::Speech => 0.12,
    } + stroke_w;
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
    let pad = stroke_w + 1.0;

    // Tail extent widens the pixmap; keep the box at a known offset.
    let minx = (tail.0.min(0.0)) - pad;
    let miny = (tail.1.min(0.0)) - pad;
    let maxx = w.max(tail.0) + pad;
    let maxy = h.max(tail.1) + pad + stroke_w;
    let pw = maxx.ceil().max(1.0) as u32;
    let ph = maxy.ceil().max(1.0) as u32;
    let mut pm = sk::Pixmap::new(pw, ph)?;
    let ox = -minx;
    let oy = -miny;

    let mut body = sk::PathBuilder::new();
    match kind {
        BubbleKind::Speech => {
            let r = (w.min(h) * 0.18).min(40.0);
            rounded_rect(&mut body, 0.0, 0.0, w, h, r);
            // Triangle tail from the bottom edge toward the tail tip.
            let bx = w * 0.30;
            body.move_to(bx, h - r * 0.5);
            body.line_to(tail.0, tail.1);
            body.line_to(bx + w * 0.18, h - r * 0.5);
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
            let bx = w * 0.32;
            body.move_to(bx, h * 0.82);
            body.line_to(tail.0, tail.1);
            body.line_to(bx + w * 0.10, h * 0.86);
            body.close();
        }
    }
    let body = body.finish()?;

    let mut paint = sk::Paint::default();
    paint.set_color_rgba8(255, 255, 255, 245);
    pm.fill_path(&body, &paint, sk::FillRule::Winding, sk::Transform::from_translate(ox, oy), None);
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
