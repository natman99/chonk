//! Smart text analysis: region statistics under a caption, legibility
//! suggestions (fill/stroke that survive any background), balanced line
//! wrapping, and saliency-based placement into the clearest canvas area.
//! Pure analysis, no ML — everything here is microseconds at meme scale.

use crate::document::{Document, LayerKind, TextStyle};
use crate::render::Renderer;
use crate::text::TextEngine;
use crate::tiny_skia as sk;

/// Luminance statistics + edge energy for a document-space rect of a pixmap.
#[derive(Clone, Copy, Debug)]
pub struct RegionStats {
    pub mean_lum: f32,
    pub lum_variance: f32,
    /// Mean absolute luminance gradient (busyness proxy).
    pub edge_energy: f32,
}

fn lum_of(p: sk::PremultipliedColorU8) -> f32 {
    // Premultiplied u8: divide by alpha to approximate straight RGB.
    let a = p.alpha().max(1) as f32 / 255.0;
    let r = p.red() as f32 / a;
    let g = p.green() as f32 / a;
    let b = p.blue() as f32 / a;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Stats for the rect (clamped to the pixmap). Steps to keep cost bounded.
pub fn region_stats(pm: &sk::Pixmap, x: u32, y: u32, w: u32, h: u32) -> RegionStats {
    let x = x.min(pm.width().saturating_sub(1));
    let y = y.min(pm.height().saturating_sub(1));
    let w = w.min(pm.width() - x).max(1);
    let h = h.min(pm.height() - y).max(1);
    let step = (((w * h) as f64).sqrt() / 96.0).max(1.0) as u32;

    let pw = pm.width() as usize;
    let mut n = 0f32;
    let mut sum = 0f64;
    let mut sum2 = 0f64;
    let mut edges = 0f64;
    let mut en = 0usize;
    let mut yy = y;
    while yy < y + h {
        let mut xx = x;
        while xx < x + w {
            let p = pm.pixels()[yy as usize * pw + xx as usize];
            let l = lum_of(p) as f64;
            sum += l;
            sum2 += l * l;
            n += 1.0;
            // Horizontal + vertical gradient at +step where available.
            if xx + step < x + w {
                let q = pm.pixels()[yy as usize * pw + (xx + step) as usize];
                edges += (lum_of(q) as f64 - l).abs();
                en += 1;
            }
            if yy + step < y + h {
                let q = pm.pixels()[(yy + step) as usize * pw + xx as usize];
                edges += (lum_of(q) as f64 - l).abs();
                en += 1;
            }
            xx += step;
        }
        yy += step;
    }
    let mean = (sum / n as f64) as f32;
    let var = (sum2 / n as f64 - sum / n as f64 * (sum / n as f64)).max(0.0) as f32;
    RegionStats {
        mean_lum: mean,
        lum_variance: var,
        edge_energy: if en > 0 {
            (edges / en as f64) as f32
        } else {
            0.0
        },
    }
}

/// Pick a fill/stroke pair that stays legible over this region: light text
/// with a dark outline on dark or busy backgrounds, dark text with a light
/// outline on bright calm ones.
pub fn suggest_colors(stats: RegionStats, font_size: f32) -> (sk::Color, sk::Color) {
    let busy = stats.edge_energy > 0.08 || stats.lum_variance > 0.02;
    if stats.mean_lum > 0.62 && !busy {
        // Bright calm background: dark text, subtle light halo.
        (
            sk::Color::from_rgba8(24, 24, 28, 255),
            sk::Color::from_rgba8(250, 250, 252, 160),
        )
    } else {
        // Classic meme: white fill, black stroke (works on everything).
        let _ = font_size;
        (
            sk::Color::from_rgba8(252, 252, 252, 255),
            sk::Color::from_rgba8(10, 10, 12, 230),
        )
    }
}

/// Stroke width that looks right for a font size (classic meme outlines
/// are ~5-6% of the cap height; fixed pixel guesses break at 300pt).
pub fn auto_stroke_width(font_size: f32) -> f32 {
    (font_size * 0.055).clamp(1.5, 24.0)
}

/// Insert explicit line breaks so wrapped lines come out near-equal width
/// (kills the orphan last line). Returns None if nothing to wrap.
pub fn balanced_wrap(engine: &mut TextEngine, text: &str, style: &TextStyle) -> Option<String> {
    let max_w = style.max_width?;
    if text.contains('\n') || !text.contains(' ') {
        return None;
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() < 2 {
        return None;
    }
    let mut no_wrap = style.clone();
    no_wrap.max_width = None;
    no_wrap.fit_box = None;
    let widths: Vec<f32> = words
        .iter()
        .map(|w| {
            engine
                .layout_size(w, &no_wrap)
                .map(|(w, _)| w)
                .unwrap_or(0.0)
        })
        .collect();
    let space = engine
        .layout_size("a a", &no_wrap)
        .map(|(w, _)| w)
        .unwrap_or(0.0)
        - engine
            .layout_size("aa", &no_wrap)
            .map(|(w, _)| w)
            .unwrap_or(0.0);

    // DP: cost = squared slack per line (last line discounted), plus a
    // per-line-break penalty so we don't shatter into one word per line.
    let n = words.len();
    let line_penalty = (max_w * max_w * 0.15) as f64;
    let mut best: Vec<f64> = vec![f64::MAX; n + 1];
    let mut cut: Vec<usize> = vec![0; n + 1];
    best[0] = 0.0;
    for i in 0..n {
        if best[i] == f64::MAX {
            continue;
        }
        let mut wlen = 0.0f32;
        for j in i..n {
            let add = widths[j] + if j > i { space } else { 0.0 };
            wlen += add;
            if wlen > max_w * 1.35 {
                break; // hopeless slack; a later line will start here instead
            }
            let slack = (max_w - wlen) as f64;
            let last = j + 1 == n;
            let cost = best[i] + line_penalty + slack * slack * if last { 0.25 } else { 1.0 };
            if cost < best[j + 1] {
                best[j + 1] = cost;
                cut[j + 1] = i;
            }
        }
    }
    // Reconstruct lines.
    let mut lines: Vec<usize> = Vec::new(); // line start indices
    let mut k = n;
    while k > 0 {
        lines.push(cut[k]);
        k = cut[k];
    }
    lines.reverse();
    if lines.len() < 2 {
        return None;
    }
    let mut out = String::new();
    for (li, &start) in lines.iter().enumerate() {
        let end = *lines.get(li + 1).unwrap_or(&n);
        if li > 0 {
            out.push('\n');
        }
        out.push_str(&words[start..end].join(" "));
    }
    Some(out)
}

/// Saliency-based placement: composite the doc WITHOUT layer `exclude`,
/// score every caption-sized rect by busyness, prefer classic meme bands
/// (top/bottom) on ties, return the top-left of the clearest spot.
pub fn best_placement(
    renderer: &mut Renderer,
    doc: &Document,
    exclude: usize,
    w: f32,
    h: f32,
) -> Option<(f32, f32)> {
    let mut probe = doc.clone();
    probe.layers.remove(exclude);
    let canvas = renderer.composite_at(&probe, 0);

    let (dw, dh) = (doc.width as f32, doc.height as f32);
    if w >= dw || h >= dh {
        return Some(((dw - w).max(0.0) / 2.0, (dh - h).max(0.0) / 2.0));
    }

    // Cell grid of busyness.
    let cols = 24u32;
    let rows = ((dh / dw * cols as f32).round() as u32).max(4);
    let cw = dw / cols as f32;
    let ch = dh / rows as f32;
    let mut busy = vec![0f32; (cols * rows) as usize];
    for cy in 0..rows {
        for cx in 0..cols {
            let s = region_stats(
                &canvas,
                (cx as f32 * cw) as u32,
                (cy as f32 * ch) as u32,
                (cw.ceil()) as u32,
                (ch.ceil()) as u32,
            );
            busy[(cy * cols + cx) as usize] = s.edge_energy * 3.0 + s.lum_variance * 6.0;
        }
    }
    // Integral image for fast rect sums.
    let mut ii = vec![0f32; (cols as usize + 1) * (rows as usize + 1)];
    let stride = cols as usize + 1;
    for cy in 0..rows as usize {
        for cx in 0..cols as usize {
            ii[(cy + 1) * stride + cx + 1] = busy[cy * cols as usize + cx]
                + ii[cy * stride + cx + 1]
                + ii[(cy + 1) * stride + cx]
                - ii[cy * stride + cx];
        }
    }
    let rect_sum = |x0: u32, y0: u32, x1: u32, y1: u32| -> f32 {
        ii[y1 as usize * stride + x1 as usize]
            - ii[y0 as usize * stride + x1 as usize]
            - ii[y1 as usize * stride + x0 as usize]
            + ii[y0 as usize * stride + x0 as usize]
    };

    // Slide the caption box in half-cell steps.
    // Half-window steps, but never zero: a caption smaller than two cells
    // would truncate to step 0 and panic step_by.
    let step_x = (cols as f32 * w / dw / 2.0).ceil().max(1.0) as usize; // cells
    let step_y = (rows as f32 * h / dh / 2.0).ceil().max(1.0) as usize;
    let cells_w = ((w / cw).ceil() as u32).min(cols);
    let cells_h = ((h / ch).ceil() as u32).min(rows);
    let total_cells = (cells_w * cells_h) as f32;

    let mut best = f32::INFINITY;
    let mut best_at = (0u32, 0u32);
    // Candidate origins: half-cell steps PLUS the flush edges (a step can
    // otherwise skip the fully-clear window hugging the right/bottom edge).
    let xs: std::collections::BTreeSet<u32> = (0..=cols - cells_w)
        .step_by(step_x as usize)
        .chain(std::iter::once(cols - cells_w))
        .collect();
    let ys: std::collections::BTreeSet<u32> = (0..=rows - cells_h)
        .step_by(step_y as usize)
        .chain(std::iter::once(rows - cells_h))
        .collect();
    for &cy in &ys {
        for &cx in &xs {
            let mean = rect_sum(cx, cy, cx + cells_w, cy + cells_h) / total_cells;
            // Band preference: classic memes sit in the top/bottom quarter.
            let center_y = (cy as f32 + cells_h as f32 / 2.0) / rows as f32;
            let band = if center_y < 0.3 || center_y > 0.7 {
                0.0
            } else {
                0.06
            };
            let score = mean + band;
            if score < best {
                best = score;
                best_at = (cx, cy);
            }
        }
    }
    // Center the caption inside its winning cell window.
    let wx = best_at.0 as f32 * cw;
    let wy = best_at.1 as f32 * ch;
    let win_w = cells_w as f32 * cw;
    let win_h = cells_h as f32 * ch;
    Some((
        (wx + (win_w - w) / 2.0).clamp(0.0, dw - w),
        (wy + (win_h - h) / 2.0).clamp(0.0, dh - h),
    ))
}

/// One-click legibility pass on a caption layer: measure what's under it,
/// suggest fill/stroke + a font-proportional outline width. Pure query —
/// the caller applies it to their own document copy.
pub fn legibility_suggestion(
    renderer: &mut Renderer,
    doc: &Document,
    layer: usize,
) -> Option<(sk::Color, sk::Color, f32, bool)> {
    let l = doc.layers.get(layer)?;
    let (text, style) = match &l.kind {
        LayerKind::Text { text, style } => (text.clone(), style.clone()),
        _ => return None,
    };
    let (tw, th) = renderer.text.layout_size(&text, &style)?;
    let s = l.transform.scale.max(0.01);
    let rot_pad = if l.transform.rotation_deg != 0.0 {
        ((tw * s) * (tw * s) + (th * s) * (th * s)).sqrt() - tw.max(th) * s
    } else {
        0.0
    };
    let x0 = (l.transform.x - rot_pad).max(0.0) as u32;
    let y0 = (l.transform.y - rot_pad).max(0.0) as u32;
    let rw = (tw * s + rot_pad * 2.0).min(doc.width as f32) as u32;
    let rh = (th * s + rot_pad * 2.0).min(doc.height as f32) as u32;

    let mut probe = doc.clone();
    probe.layers.remove(layer);
    let canvas = renderer.composite_at(&probe, 0);
    let stats = region_stats(&canvas, x0, y0, rw.max(1), rh.max(1));
    let (fill, stroke) = suggest_colors(stats, style.font_size);
    let sw = auto_stroke_width(style.font_size);

    // Only "fix" if the candidate actually beats the current colors:
    // sum of fill-vs-background and stroke-vs-background luminance
    // contrast. Without this, pressing L on an already-classic
    // white-on-any-background caption could downgrade its outline.
    let lum = |c: sk::Color| {
        0.2126 * c.red() as f32 + 0.7152 * c.green() as f32 + 0.0722 * c.blue() as f32
    };
    let score = |fill: sk::Color, stroke: Option<(sk::Color, f32)>| -> f32 {
        let f = (lum(fill) - stats.mean_lum).abs();
        let st = match stroke {
            Some((c, _)) => (lum(c) - stats.mean_lum).abs(),
            None => 0.0,
        };
        f + st
    };
    let improved = score(fill, Some((stroke, sw))) > score(style.fill, style.stroke) + 0.05;
    Some((fill, stroke, sw, improved))
}
