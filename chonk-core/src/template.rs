//! Template slots: fill a template document by slot name.
//!
//! A template is just a `.chonk` document whose layers carry `slot`
//! metadata. Filling produces a regular document — render/export it
//! like any other. Batch mode = fill the same template with different
//! values (or a folder of images) and export each.

use crate::document::{Document, LayerKind, SlotKind};
use crate::tiny_skia as sk;

/// Replace the text of the `Text` slot named `name`. Returns false if no
/// such slot exists (or its kind mismatches).
pub fn fill_text(doc: &mut Document, name: &str, text: &str) -> bool {
    for l in &mut doc.layers {
        if let Some(s) = &l.slot {
            if s.name == name && s.kind == SlotKind::Text {
                if let LayerKind::Text { text: t, .. } = &mut l.kind {
                    *t = text.to_string();
                    return true;
                }
            }
        }
    }
    false
}

/// Replace the image of the `Image` slot named `name`, scaling the new
/// image to the slot's current display size so the layout is preserved.
pub fn fill_image(doc: &mut Document, name: &str, image: &sk::Pixmap) -> bool {
    for l in &mut doc.layers {
        if let Some(s) = &l.slot {
            if s.name == name && s.kind == SlotKind::Image {
                if let LayerKind::Image { pixmap } = &mut l.kind {
                    let (w, h) = (pixmap.width(), pixmap.height());
                    let scaled = if (image.width(), image.height()) == (w, h) {
                        image.clone()
                    } else {
                        let mut out = match sk::Pixmap::new(w, h) {
                            Some(p) => p,
                            None => return false,
                        };
                        let mut paint = sk::PixmapPaint::default();
                        paint.quality = sk::FilterQuality::Bilinear;
                        let sc = sk::Transform::from_scale(
                            w as f32 / image.width() as f32,
                            h as f32 / image.height() as f32,
                        );
                        out.draw_pixmap(0, 0, image.as_ref(), &paint, sc, None);
                        out
                    };
                    *pixmap = scaled;
                    return true;
                }
            }
        }
    }
    false
}

/// All slot names in document order (for CLI listing / validation).
pub fn slot_names(doc: &Document) -> Vec<(String, SlotKind)> {
    doc.layers
        .iter()
        .filter_map(|l| l.slot.as_ref().map(|s| (s.name.clone(), s.kind)))
        .collect()
}

/// Like [`fill_image`] but aspect-correct: the image is scaled uniformly
/// to CONTAIN inside the slot's current display box and centered in it
/// (letterboxed on the short axis). The pixmap is stored at the image's
/// native size; scale/scale_y position it inside the box.
pub fn fill_image_fit(doc: &mut Document, name: &str, image: &sk::Pixmap) -> bool {
    for l in &mut doc.layers {
        if let Some(sl) = &l.slot {
            if sl.name == name && sl.kind == SlotKind::Image {
                if let LayerKind::Image { pixmap } = &mut l.kind {
                    let disp_w = pixmap.width() as f32 * l.transform.scale;
                    let disp_h = pixmap.height() as f32 * l.transform.sy();
                    // The STABLE slot box (falls back to the current
                    // display size for slot-less layers / old files).
                    let (bw, bh) = l.slot_box.unwrap_or((disp_w, disp_h));
                    // Box top-left = image top-left minus the centering
                    // offset the current fill introduced.
                    let bx = l.transform.x - (bw - disp_w) * 0.5;
                    let by = l.transform.y - (bh - disp_h) * 0.5;
                    *pixmap = image.clone();
                    let iw = image.width() as f32;
                    let ih = image.height() as f32;
                    let s = (bw / iw).min(bh / ih).max(0.0001);
                    l.transform.scale = s;
                    l.transform.scale_y = None;
                    // Center the contained image in the slot box.
                    l.transform.x = bx + (bw - iw * s) * 0.5;
                    l.transform.y = by + (bh - ih * s) * 0.5;
                    return true;
                }
            }
        }
    }
    false
}
