use chonk_core::document::{Background, Document, LayerKind, TextAlign, TextStyle};
use chonk_core::text::TextEngine;
use chonk_core::{Renderer, Transform, tiny_skia as sk};

fn solid(w: u32, h: u32, c: sk::Color) -> sk::Pixmap {
    let mut pm = sk::Pixmap::new(w, h).unwrap();
    pm.fill(c);
    pm
}

#[test]
fn solid_background_and_alpha_blend() {
    let mut doc = Document::new(10, 10);
    doc.background = Background::Solid(sk::Color::from_rgba8(0, 0, 255, 255));
    let idx = doc.add_image(solid(10, 10, sk::Color::from_rgba8(255, 0, 0, 128)));
    doc.layers[idx].opacity = 0.5;
    let out = Renderer::new().composite(&doc);
    let p = out.pixels()[5 * 10 + 5];
    // Layer is 50%-alpha red (premul r=128) drawn at 50% opacity over opaque blue:
    // r = 128*0.5 = 64; blue = 255 * (1 - 0.5*0.5) ≈ 191.
    assert!(
        p.red() > 55 && p.red() < 75,
        "red {} (premul over blue)",
        p.red()
    );
    assert!(p.blue() > 180 && p.blue() < 200, "blue {}", p.blue());
    assert_eq!(p.alpha(), 255);
}

#[test]
fn translate_transform_positions_layer() {
    let mut doc = Document::new(20, 20);
    let idx = doc.add_image(solid(10, 10, sk::Color::from_rgba8(255, 0, 0, 255)));
    doc.layers[idx].transform = Transform {
        x: 5.0,
        y: 5.0,
        scale: 1.0,
        scale_y: None,
        rotation_deg: 0.0,
    };
    let out = Renderer::new().composite(&doc);
    assert_eq!(out.pixels()[4 * 20 + 4].alpha(), 0, "outside must be clear");
    assert_eq!(out.pixels()[10 * 20 + 10].red(), 255, "inside must be red");
    assert_eq!(out.pixels()[10 * 20 + 10].alpha(), 255);
}

#[test]
fn scale_transform_resizes_layer() {
    let mut doc = Document::new(20, 20);
    let idx = doc.add_image(solid(10, 10, sk::Color::from_rgba8(0, 255, 0, 255)));
    doc.layers[idx].transform = Transform {
        x: 0.0,
        y: 0.0,
        scale: 0.5,
        scale_y: None,
        rotation_deg: 0.0,
    };
    let out = Renderer::new().composite(&doc);
    assert_eq!(
        out.pixels()[2 * 20 + 2].green(),
        255,
        "scaled 5x5 covers (2,2)"
    );
    assert_eq!(out.pixels()[8 * 20 + 8].alpha(), 0, "but not (8,8)");
}

#[test]
fn text_layer_renders_ink() {
    let mut doc = Document::new(400, 120);
    doc.add_text(
        "Chonk",
        TextStyle {
            font_size: 64.0,
            fill: sk::Color::from_rgba8(0, 0, 0, 255),
            ..TextStyle::default()
        },
    );
    let out = Renderer::new().composite(&doc);
    let inked = out.pixels().iter().filter(|p| p.alpha() > 128).count();
    assert!(
        inked > 1000,
        "expected substantial glyph coverage, got {inked}"
    );
}

#[test]
fn fit_box_shrinks_font() {
    let mut r = Renderer::new();
    let style = TextStyle {
        font_size: 200.0,
        max_width: Some(300.0),
        fit_box: Some((300.0, 100.0)),
        ..TextStyle::default()
    };
    let rt = r
        .text
        .render("a very long quote that will not fit at 200pt", &style)
        .unwrap();
    assert!(
        rt.font_size < 200.0,
        "fit_box must shrink: {}",
        rt.font_size
    );
    assert!(rt.pixmap.width() <= 310, "width {}", rt.pixmap.width());
    assert!(rt.pixmap.height() <= 110, "height {}", rt.pixmap.height());
}

#[test]
fn svg_triangle_rasterizes() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <polygon points="50,10 90,90 10,90" fill="rgb(255,0,0)"/></svg>"#;
    let tree = chonk_core::svg::parse(svg.as_bytes()).unwrap();
    let pm = chonk_core::svg::render(&tree);
    assert_eq!(pm.width(), 100);
    assert_eq!(pm.pixels()[50 * 100 + 50].red(), 255, "inside triangle red");
    assert_eq!(pm.pixels()[5 * 100 + 5].alpha(), 0, "corner clear");
}

#[test]
fn quote_card_builds_and_renders() {
    let mut engine = TextEngine::new();
    let spec = chonk_core::quote::QuoteSpec::new(
        "The palest ink is better than the best memory.",
        "Chinese proverb",
    );
    let doc = chonk_core::quote::quote_document(&mut engine, &spec);
    assert_eq!(doc.width, 1080);
    assert_eq!(doc.height, 1080);
    // background gradient + quote + author layers
    assert_eq!(doc.layers.len(), 2);
    let mut renderer = Renderer::new();
    std::mem::swap(&mut renderer.text, &mut engine);
    let pm = renderer.composite(&doc);
    // Non-transparent pixels everywhere (gradient bg), and the text is white:
    let center = pm.pixels()[(540 * 1080 + 540) as usize];
    assert!(center.alpha() > 200, "center pixel should be opaque");
    // Author line sits below the quote block.
    if let chonk_core::LayerKind::Text { text, .. } = &doc.layers[1].kind {
        assert!(
            text.starts_with('\u{2014}'),
            "author line should start with em dash"
        );
    } else {
        panic!("layer 1 should be text");
    }
    assert!(doc.layers[1].transform.y > doc.layers[0].transform.y);
}

#[test]
fn gif_roundtrip_and_animated_caption() {
    use chonk_core::filters::{Filter, apply_filter_animated};

    // Build a 3-frame gif: red, green, blue.
    let frames: Vec<sk::Pixmap> = [0u8, 1, 2]
        .map(|i| solid(64, 64, sk::Color::from_rgba8(i * 100, 1, 1, 255)))
        .to_vec();
    let delays = vec![80u32, 90, 100];
    let bytes = chonk_core::codecs::export_gif(&frames, &delays).unwrap();
    let mut anim = chonk_core::codecs::load_gif(&bytes).unwrap();
    assert_eq!(anim.frame_count(), 3);
    assert_eq!(anim.delays_ms, delays);

    // Grayscale baked into every frame.
    apply_filter_animated(&mut anim, Filter::Grayscale);
    for f in &anim.frames {
        let p = f.pixels()[10 * 64 + 10];
        assert_eq!(p.red(), p.green(), "frame should be gray");
        assert_eq!(p.green(), p.blue());
    }

    // Caption overlay repeats across all frames; gif content animates.
    let mut doc = Document::new(64, 64);
    doc.add_animated(anim);
    let mut renderer = Renderer::new();
    let (out_frames, out_delays) = renderer.composite_animated(&doc);
    assert_eq!(out_frames.len(), 3);
    assert_eq!(out_delays.len(), 3);
    let px = |pm: &sk::Pixmap| pm.pixels()[32 * 64 + 32];
    assert_ne!(
        px(&out_frames[0]),
        px(&out_frames[1]),
        "frames should differ"
    );
    // Re-encode must still be a valid 3-frame gif.
    let bytes2 = chonk_core::codecs::export_gif(&out_frames, &out_delays).unwrap();
    assert_eq!(
        chonk_core::codecs::load_gif(&bytes2).unwrap().frame_count(),
        3
    );
}

#[test]
fn png_roundtrip() {
    let mut doc = Document::new(64, 64);
    doc.background = Background::Solid(sk::Color::from_rgba8(10, 200, 30, 255));
    let out = Renderer::new().composite(&doc);
    let bytes = chonk_core::codecs::export_png(&out).unwrap();
    let back = chonk_core::codecs::load_image(&bytes).unwrap();
    assert_eq!((back.width(), back.height()), (64, 64));
    let p = back.pixels()[32 * 64 + 32];
    assert!(p.red() < 30 && p.green() > 180 && p.blue() < 50, "{p:?}");
}

#[test]
fn jpeg_and_webp_export() {
    let mut doc = Document::new(64, 64);
    doc.background = Background::Solid(sk::Color::from_rgba8(128, 64, 192, 255));
    let out = Renderer::new().composite(&doc);
    let jpg = chonk_core::codecs::export_jpeg(&out, 90).unwrap();
    let webp = chonk_core::codecs::export_webp(&out).unwrap();
    assert!(!jpg.is_empty() && !webp.is_empty());
    let back = chonk_core::codecs::load_image(&jpg).unwrap();
    let p = back.pixels()[32 * 64 + 32];
    assert!((p.red() as i32 - 128).abs() < 12, "jpeg red {}", p.red());
}

#[test]
fn gradient_background_matches_stops() {
    let mut doc = Document::new(100, 10);
    doc.background = Background::LinearGradient {
        x1: 0.0,
        y1: 0.0,
        x2: 99.0,
        y2: 0.0,
        stops: vec![
            (0.0, sk::Color::from_rgba8(0, 0, 0, 255)),
            (1.0, sk::Color::from_rgba8(255, 255, 255, 255)),
        ],
    };
    let out = Renderer::new().composite(&doc);
    assert!(out.pixels()[5 * 100].red() < 10, "left stop black");
    assert!(out.pixels()[5 * 100 + 99].red() > 245, "right stop white");
}

#[test]
fn render_region_matches_full_composite_crop() {
    let mut doc = Document::new(100, 100);
    doc.background = Background::Solid(sk::Color::from_rgba8(10, 10, 10, 255));
    let idx = doc.add_image(solid(40, 40, sk::Color::from_rgba8(255, 0, 0, 255)));
    doc.layers[idx].transform = Transform {
        x: 20.0,
        y: 20.0,
        ..Default::default()
    };
    let mut r = Renderer::new();
    let full = r.composite(&doc);
    let region = r.render_region(&doc, 10, 10, 60, 60);
    assert_eq!((region.width(), region.height()), (60, 60));
    for y in 0..60 {
        for x in 0..60 {
            assert_eq!(
                region.pixels()[y * 60 + x],
                full.pixels()[(y + 10) * 100 + (x + 10)],
                "region pixel ({x},{y}) differs from full crop"
            );
        }
    }
}

#[test]
fn blur_filter_reduces_contrast() {
    let pm = solid(64, 64, sk::Color::from_rgba8(255, 0, 0, 255));
    let mut half = solid(64, 64, sk::Color::TRANSPARENT);
    for y in 0..32 {
        for x in 0..64 {
            half.pixels_mut()[(y * 64 + x) as usize] =
                sk::PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
        }
    }
    let blurred = chonk_core::filters::blur_pixmap(&half, 8.0);
    // Hard edge at y=31/32 must become a gradient.
    assert!(blurred.pixels()[31 * 64 + 32].alpha() < 255);
    assert!(blurred.pixels()[32 * 64 + 32].alpha() > 0);
    let _ = pm;
}

#[test]
fn composite_scaled_preview() {
    use chonk_core::render::Renderer;
    let mut doc = Document::new(200, 100);
    doc.background =
        chonk_core::document::Background::Solid(sk::Color::from_rgba8(10, 200, 10, 255));
    let mut r = Renderer::new();
    let pm = r.composite_scaled(&doc, 0, 0.5);
    assert_eq!((pm.width(), pm.height()), (100, 50));
    let c = pm.pixels()[25 * 100 + 50];
    assert!(c.red() < 30 && c.green() > 180, "bg downsampled: {c:?}");
    // scale >= 1 falls through to full resolution.
    let full = r.composite_scaled(&doc, 0, 1.0);
    assert_eq!((full.width(), full.height()), (200, 100));
}

#[test]
fn chonk_roundtrip() {
    use chonk_core::save;
    let mut doc = Document::new(120, 80);
    doc.background = chonk_core::document::Background::LinearGradient {
        x1: 0.0,
        y1: 0.0,
        x2: 120.0,
        y2: 80.0,
        stops: vec![
            (0.0, sk::Color::from_rgba8(20, 20, 40, 255)),
            (1.0, sk::Color::from_rgba8(200, 60, 20, 255)),
        ],
    };
    doc.add_image(solid(40, 30, sk::Color::from_rgba8(0, 255, 0, 255)));
    doc.add_text(
        "hello chonk",
        TextStyle {
            font_family: "Noto Sans".into(),
            font_size: 24.0,
            fill: sk::Color::from_rgba8(255, 255, 0, 255),
            stroke: Some((sk::Color::from_rgba8(0, 0, 0, 255), 3.0)),
            shadow: Some(chonk_core::document::Shadow {
                dx: 2.0,
                dy: 2.0,
                blur: 0.0,
                color: sk::Color::from_rgba8(0, 0, 0, 128),
            }),
            align: chonk_core::document::TextAlign::Center,
            max_width: Some(100.0),
            fit_box: None,
        },
    );
    doc.layers[1].opacity = 0.5;
    doc.layers[1].visible = false;

    let json = save::to_json(&doc).expect("serialize");
    let doc2 = save::from_json(&json).expect("deserialize");
    assert_eq!(doc2.width, 120);
    assert_eq!(doc2.layers.len(), 2);
    assert!(!doc2.layers[1].visible);
    assert!((doc2.layers[1].opacity - 0.5).abs() < f32::EPSILON);

    // Composite both and compare pixels: the roundtrip must be lossless
    // at the raster level (PNG is lossless; colors go through u8).
    let mut r = chonk_core::render::Renderer::new();
    let a = r.composite_at(&doc, 0);
    let b = r.composite_at(&doc2, 0);
    assert_eq!(a.pixels(), b.pixels(), "roundtrip composite differs");
}

#[test]
fn palette_extraction_finds_dominant() {
    use chonk_core::palette;
    // 3/4 green, 1/4 magenta: the dominant palette color must be green.
    let mut pm = solid(64, 64, sk::Color::TRANSPARENT);
    for y in 0..64 {
        for x in 0..64 {
            let c = if x < 48 {
                sk::Color::from_rgba8(0, 200, 0, 255)
            } else {
                sk::Color::from_rgba8(220, 0, 220, 255)
            };
            let c8 = c.to_color_u8();
            pm.pixels_mut()[y * 64 + x] =
                sk::PremultipliedColorU8::from_rgba(c8.red(), c8.green(), c8.blue(), 255).unwrap();
        }
    }
    let pal = palette::extract(&pm, 4);
    assert!(!pal.is_empty());
    let u8 = |c: sk::Color| {
        (
            (c.red() * 255.0) as u8,
            (c.green() * 255.0) as u8,
            (c.blue() * 255.0) as u8,
        )
    };
    let (gr, gg, gb) = u8(pal[0]);
    let dom = pal[0];
    assert!(
        gg > 150 && gr < 100,
        "dominant should be green, got {dom:?}"
    );
    let _ = gb;
    assert!(
        pal.iter().any(|c| {
            let (r, _, b) = u8(*c);
            r > 150 && b > 150
        }),
        "magenta bucket present"
    );
    // best_contrast against a dark bg picks a bright color.
    let bg = sk::Color::from_rgba8(10, 10, 10, 255);
    let best = palette::best_contrast(&pal, bg).unwrap();
    let (br, bg2, _) = u8(best);
    assert!(bg2 > 150 || br > 150);
}

#[test]
fn template_slots_roundtrip_and_fill() {
    use chonk_core::template;
    use chonk_core::{LayerKind, Slot, SlotKind, TextStyle};
    let mut doc = Document::new(300, 200);
    doc.add_image(solid(300, 200, sk::Color::from_rgba8(30, 30, 30, 255)));
    let t = doc.add_text("placeholder", TextStyle::default());
    t.slot = Some(Slot {
        name: "caption".into(),
        kind: SlotKind::Text,
    });
    let img_idx = doc.add_image(solid(100, 80, sk::Color::from_rgba8(255, 0, 0, 255)));
    doc.layers[img_idx].slot = Some(Slot {
        name: "avatar".into(),
        kind: SlotKind::Image,
    });

    // Slots survive a .chonk roundtrip.
    let text = chonk_core::save::to_json(&doc).unwrap();
    let mut doc2 = chonk_core::save::from_json(&text).unwrap();
    assert_eq!(template::slot_names(&doc2).len(), 2);

    // Fill by name.
    assert!(template::fill_text(&mut doc2, "caption", "real words"));
    assert!(template::fill_image(
        &mut doc2,
        "avatar",
        &solid(50, 40, sk::Color::from_rgba8(0, 255, 0, 255))
    ));
    assert!(!template::fill_text(&mut doc2, "nope", "x"));
    // Image slot kept its display size (scaled, not swapped raw).
    for l in &doc2.layers {
        if let (Some(s), LayerKind::Image { pixmap }) = (&l.slot, &l.kind) {
            if s.name == "avatar" {
                assert_eq!((pixmap.width(), pixmap.height()), (100, 80));
                // Scaled, not clipped: bottom-right corner must be green.
                let p = pixmap.pixels()[79 * 100 + 99];
                assert!(
                    p.green() > 150,
                    "fill must scale to the slot box, corner={p:?}"
                );
            }
        }
    }
    // Renders fine.
    let pm = chonk_core::render::Renderer::new().composite(&doc2);
    assert_eq!(pm.width(), 300);
}

#[test]
fn deep_fry_changes_pixels_and_keeps_size() {
    use chonk_core::fry::{self, FRY_HEAVY, FRY_LADDER};
    // A gradient so JPEG blocking has real signal to chew on.
    let mut pm = sk::Pixmap::new(128, 128).unwrap();
    for y in 0..128usize {
        for x in 0..128usize {
            let c = sk::Color::from_rgba8((x * 2) as u8, (y * 2) as u8, ((x + y) * 2) as u8, 255);
            let c8 = c.to_color_u8();
            pm.pixels_mut()[y * 128 + x] =
                sk::PremultipliedColorU8::from_rgba(c8.red(), c8.green(), c8.blue(), 255).unwrap();
        }
    }
    let fried = fry::fry(&pm, &FRY_HEAVY);
    assert_eq!((fried.width(), fried.height()), (128, 128));
    // Deterministic.
    let fried2 = fry::fry(&pm, &FRY_HEAVY);
    assert_eq!(fried.pixels(), fried2.pixels());
    // Actually fried: at least one pixel moved.
    assert_ne!(fried.pixels(), pm.pixels());
    assert_eq!(FRY_LADDER.len(), 4);
}

#[test]
fn fry_depth_survives_roundtrip() {
    let mut doc = Document::new(64, 64);
    doc.add_image(solid(64, 64, sk::Color::from_rgba8(10, 20, 30, 255)));
    doc.layers[0].fry_depth = 3;
    let text = chonk_core::save::to_json(&doc).unwrap();
    let doc2 = chonk_core::save::from_json(&text).unwrap();
    assert_eq!(doc2.layers[0].fry_depth, 3);
    assert_eq!(doc.layers[0].fry_depth, 3);
}

#[test]
#[ignore] // perf breakdown: cargo test --release --test engine text_edit_perf -- --ignored --nocapture
fn text_edit_perf_breakdown() {
    use chonk_core::text::TextEngine;
    use chonk_core::{Document, Renderer, TextStyle};
    let base = "when the meme opens in a single frame";
    for &size in &[72.0f32, 150.0, 300.0] {
        let style = TextStyle {
            font_family: "Noto Sans".into(),
            font_size: size,
            max_width: Some(900.0),
            ..TextStyle::default()
        };
        // 1) Text raster on cache-miss (each keystroke changes the string).
        let mut eng = TextEngine::new();
        let t0 = std::time::Instant::now();
        let reps = 30;
        for i in 0..reps {
            let t = format!("{base} {}", &("x".repeat(i % 12)));
            let _ = eng.render(&t, &style);
        }
        let raster = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        // 2) Caret geometry (runs per keystroke + per frame while editing).
        let t0 = std::time::Instant::now();
        for i in 0..reps {
            let t = format!("{base} {}", &("x".repeat(i % 12)));
            let _ = eng.caret_geometry(&t, &style, t.len().saturating_sub(1));
        }
        let caret = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        // 3) Full composite (preview scale 1.0 and 0.5) of a doc with this caption.
        let mut doc = Document::new(1080, 1080);
        doc.add_text(base, style.clone());
        let mut r = Renderer::new();
        let t0 = std::time::Instant::now();
        for _ in 0..reps {
            let _ = r.composite_at(&doc, 0);
        }
        let comp1 = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        let t0 = std::time::Instant::now();
        for _ in 0..reps {
            let _ = r.composite_scaled(&doc, 0, 0.5);
        }
        let comp05 = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        println!(
            "size={size:>4}: raster={raster:.2}ms caret={caret:.2}ms composite1.0={comp1:.2}ms composite0.5={comp05:.2}ms"
        );
    }
}

#[test]
#[ignore] // perf breakdown #2: realistic edit doc (photo + big caption)
fn text_edit_perf_realistic() {
    use chonk_core::{Document, Renderer, TextStyle};
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 300.0,
        max_width: Some(900.0),
        ..TextStyle::default()
    };
    let mut doc = Document::new(1080, 1080);
    // Photo-like noisy layer (worst case for blit/encode-free composite).
    let mut photo = sk::Pixmap::new(1080, 1080).unwrap();
    let mut seed: u32 = 1;
    for px in photo.pixels_mut().iter_mut() {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *px = sk::PremultipliedColorU8::from_rgba(
            (seed >> 16) as u8,
            (seed >> 8) as u8,
            seed as u8,
            255,
        )
        .unwrap();
    }
    doc.add_image(photo);
    doc.add_text("when the meme opens in a single frame", style.clone());
    let mut r = Renderer::new();
    let reps = 20;
    // Keystroke simulation: text changes -> raster miss + full composite.
    let t0 = std::time::Instant::now();
    for i in 0..reps {
        doc.layers[1].kind = chonk_core::LayerKind::Text {
            text: format!("when the meme opens {}", "x".repeat(i % 10)),
            style: style.clone(),
        };
        let _ = r.composite_at(&doc, 0);
    }
    let keystroke_full = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
    // doc.clone() cost (every keystroke ships a clone to the worker).
    let t0 = std::time::Instant::now();
    for _ in 0..reps {
        let _c = doc.clone();
    }
    let doc_clone = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
    // Cache growth: how many entries after the keystroke burst?
    println!("keystroke_full={keystroke_full:.2}ms doc_clone={doc_clone:.2}ms");
}

#[test]
#[ignore] // perf breakdown #3: fit_box auto-fit captions (quote text)
fn text_edit_perf_fitbox() {
    use chonk_core::TextStyle;
    use chonk_core::text::TextEngine;
    let base = "when the meme opens in a single frame";
    for &size in &[72.0f32, 300.0] {
        let style = TextStyle {
            font_family: "Noto Sans".into(),
            font_size: size,
            max_width: Some(900.0),
            fit_box: Some((1000.0, 500.0)),
            ..TextStyle::default()
        };
        let mut eng = TextEngine::new();
        let reps = 30;
        let t0 = std::time::Instant::now();
        for i in 0..reps {
            let t = format!("{base} {}", "x".repeat(i % 12));
            let _ = eng.render(&t, &style);
        }
        let raster = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        println!("fitbox size={size:>4}: raster={raster:.2}ms");
    }
}

#[test]
#[ignore] // perf breakdown #4: region vs full composite for a text edit
fn text_edit_perf_region() {
    use chonk_core::{Document, Renderer, TextStyle};
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 300.0,
        max_width: Some(900.0),
        ..TextStyle::default()
    };
    let mut doc = Document::new(1080, 1080);
    let mut photo = sk::Pixmap::new(1080, 1080).unwrap();
    let mut seed: u32 = 1;
    for px in photo.pixels_mut().iter_mut() {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *px = sk::PremultipliedColorU8::from_rgba(
            (seed >> 16) as u8,
            (seed >> 8) as u8,
            seed as u8,
            255,
        )
        .unwrap();
    }
    doc.add_image(photo);
    doc.add_text("when the meme opens in a single frame", style.clone());
    let mut r = Renderer::new();
    let reps = 20;
    let t0 = std::time::Instant::now();
    for i in 0..reps {
        doc.layers[1].kind = chonk_core::LayerKind::Text {
            text: format!("when the meme opens {}", "x".repeat(i % 10)),
            style: style.clone(),
        };
        let _ = r.composite_at(&doc, 0);
    }
    let full = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
    // Region = caption bbox union (900x~700 at font 300) — what the app now sends.
    let t0 = std::time::Instant::now();
    for i in 0..reps {
        doc.layers[1].kind = chonk_core::LayerKind::Text {
            text: format!("when the meme opens {}", "x".repeat(i % 10)),
            style: style.clone(),
        };
        let _ = r.render_region_at(&doc, 0, 300, 910, 710, 0);
    }
    let region = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
    println!("full={full:.2}ms region={region:.2}ms");
}

#[test]
#[ignore] // perf breakdown #5: layout_size vs raster for big text
fn layout_size_perf() {
    use chonk_core::TextStyle;
    use chonk_core::text::TextEngine;
    let big = "when the meme editor lays out a really long caption that wraps across many lines of a large font size and keeps going and going and going further still to stress the layout path completely";
    for &size in &[72.0f32, 300.0] {
        let style = TextStyle {
            font_family: "Noto Sans".into(),
            font_size: size,
            max_width: Some(900.0),
            ..TextStyle::default()
        };
        let mut eng = TextEngine::new();
        let reps = 50;
        let t0 = std::time::Instant::now();
        for i in 0..reps {
            let t = format!("{big} {}", "x".repeat(i % 10));
            let _ = eng.layout_size(&t, &style);
        }
        let lay = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        let t0 = std::time::Instant::now();
        for i in 0..reps {
            let t = format!("{big} {}", "x".repeat(i % 10));
            let _ = eng.render(&t, &style);
        }
        let ras = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        println!("size={size:>4}: layout={lay:.3}ms raster={ras:.2}ms");
    }
}

#[test]
fn smart_text_contrast_placement_wrap() {
    use chonk_core::smart::{balanced_wrap, best_placement, region_stats, suggest_colors};
    use chonk_core::text::TextEngine;
    use chonk_core::{Document, LayerKind, Renderer, TextStyle};

    // --- contrast: dark busy bg -> light fill; bright calm -> dark fill.
    let mut dark = sk::Pixmap::new(200, 200).unwrap();
    let mut seed = 7u32;
    for p in dark.pixels_mut().iter_mut() {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *p = sk::PremultipliedColorU8::from_rgba(20, 20, (seed >> 24) as u8, 255).unwrap();
    }
    let s_dark = region_stats(&dark, 0, 0, 200, 200);
    let (fill, _) = suggest_colors(s_dark, 72.0);
    assert!(fill.red() > 0.5, "dark busy bg needs light fill");

    let mut bright = sk::Pixmap::new(200, 200).unwrap();
    for p in bright.pixels_mut().iter_mut() {
        *p = sk::PremultipliedColorU8::from_rgba(245, 245, 240, 255).unwrap();
    }
    let s_bright = region_stats(&bright, 0, 0, 200, 200);
    let (fill2, _) = suggest_colors(s_bright, 72.0);
    assert!(fill2.red() < 0.2, "bright calm bg needs dark fill");
    assert!(
        s_bright.edge_energy < s_dark.edge_energy,
        "busy > calm edges"
    );

    // --- placement: busy left half, flat right half -> caption lands right.
    let mut doc = Document::new(1080, 1080);
    let mut photo = sk::Pixmap::new(1080, 1080).unwrap();
    let mut seed = 1u32;
    for (i, p) in photo.pixels_mut().iter_mut().enumerate() {
        let x = (i % 1080) as u32;
        if x < 540 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *p = sk::PremultipliedColorU8::from_rgba(
                (seed >> 16) as u8,
                (seed >> 8) as u8,
                seed as u8,
                255,
            )
            .unwrap();
        } else {
            *p = sk::PremultipliedColorU8::from_rgba(40, 40, 44, 255).unwrap();
        }
    }
    doc.add_image(photo);
    doc.add_text("caption to place", TextStyle::default());
    let mut r = Renderer::new();
    let (x, y) = best_placement(&mut r, &doc, 1, 500.0, 200.0).unwrap();
    assert!(
        x > 540.0,
        "caption should land on the flat right half, got x={x}"
    );
    assert!(y + 200.0 <= 1080.0);

    // Regression: a caption smaller than two grid cells used to truncate
    // the half-window step to 0 and panic step_by.
    let (sx, sy) = best_placement(&mut r, &doc, 1, 30.0, 20.0).unwrap();
    assert!(sx >= 0.0 && sy >= 0.0);

    // --- balanced wrap: lines come out near-equal width.
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 60.0,
        max_width: Some(400.0),
        ..TextStyle::default()
    };
    let mut eng = TextEngine::new();
    let text = "the quick brown fox jumps over the very laziest dog in town today";
    let wrapped = balanced_wrap(&mut eng, text, &style).expect("should wrap");
    assert!(wrapped.contains('\n'), "expected line breaks");
    let mut no_wrap = style.clone();
    no_wrap.max_width = None;
    let widths: Vec<f32> = wrapped
        .lines()
        .map(|l| eng.layout_size(l, &no_wrap).unwrap().0)
        .collect();
    let maxw = widths.iter().fold(0.0f32, |a, &b| a.max(b));
    let minw = widths.iter().fold(f32::MAX, |a, &b| a.min(b));
    assert!(
        minw > maxw * 0.6,
        "lines unbalanced: {widths:?} (max {maxw}, min {minw})"
    );
    // Word content preserved.
    assert_eq!(
        wrapped.split_whitespace().collect::<Vec<_>>().len(),
        text.split_whitespace().count()
    );
    let _ = LayerKind::Text {
        text: String::new(),
        style,
    };
}

#[test]
fn media_layer_placement() {
    // New media enters above older media but below existing captions.
    let mut doc = Document::new(100, 100);
    let i1 = doc.add_image(solid(10, 10, sk::Color::TRANSPARENT));
    doc.add_text("cap", TextStyle::default());
    let i2 = doc.add_image(solid(10, 10, sk::Color::TRANSPARENT));
    assert_eq!(i1, 0);
    assert_eq!(i2, 1);
    assert!(matches!(doc.layers[2].kind, LayerKind::Text { .. }));
    // With no text at all, media stacks newest-on-top.
    let i3 = doc.add_image(solid(10, 10, sk::Color::TRANSPARENT));
    assert_eq!(i3, 2);
    assert!(matches!(doc.layers[3].kind, LayerKind::Text { .. }));
}

#[test]
fn bubble_render_and_roundtrip() {
    use chonk_core::bubble::BubbleKind;
    let mut doc = Document::new(800, 600);
    doc.background = Background::Solid(sk::Color::from_rgba8(30, 30, 40, 255));
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 48.0,
        fill: sk::Color::from_rgba8(0, 0, 0, 255),
        ..TextStyle::default()
    };
    doc.add_bubble(
        "hello there",
        style.clone(),
        BubbleKind::Speech,
        400.0,
        200.0,
        (120.0, 300.0),
    );
    doc.add_bubble(
        "hmm",
        style.clone(),
        BubbleKind::Thought,
        200.0,
        160.0,
        (60.0, 260.0),
    );
    doc.add_bubble("NO", style, BubbleKind::Shout, 260.0, 180.0, (80.0, 280.0));
    let out = Renderer::new().composite(&doc);
    // White bubble body must appear over the dark background.
    let white = (0..out.width())
        .step_by(7)
        .filter(|x| {
            (0..out.height()).step_by(7).any(|y| {
                let p = out.pixel(*x, y).unwrap();
                p.red() > 240 && p.green() > 240 && p.blue() > 240
            })
        })
        .count();
    assert!(
        white > 50,
        "expected white bubble pixels, got {white} sample columns"
    );

    // .chonk roundtrip preserves bubble geometry.
    let path = std::path::Path::new("/tmp/chonk-bubble-test.chonk");
    chonk_core::save::save_chonk(&doc, path).unwrap();
    let doc2 = chonk_core::save::load_chonk(path).unwrap();
    assert_eq!(doc2.layers.len(), 3);
    match &doc2.layers[0].kind {
        LayerKind::Bubble {
            text,
            kind,
            w,
            h,
            tail,
            ..
        } => {
            assert_eq!(text, "hello there");
            assert_eq!(*kind, BubbleKind::Speech);
            assert_eq!((*w, *h), (400.0, 200.0));
            assert_eq!(*tail, (120.0, 300.0));
        }
        _ => panic!("bubble lost in roundtrip"),
    }
}

#[test]
fn image_slot_fill_adopts_aspect() {
    use chonk_core::{Slot, SlotKind, template};
    let mut doc = Document::new(1000, 1000);
    let old = sk::Pixmap::new(900, 700).unwrap();
    doc.add_image(old.clone());
    doc.layers[0].slot = Some(Slot {
        name: "photo".into(),
        kind: SlotKind::Image,
    });
    // A tall portrait into a wide slot: CONTAIN-fit, centered, aspect kept.
    // Box 900x700, image 400x800 -> scale 0.875 (height-limited),
    // display 350x700, centered horizontally: x = 0 + (900-350)/2.
    let tall = sk::Pixmap::new(400, 800).unwrap();
    assert!(template::fill_image_fit(&mut doc, "photo", &tall));
    let l = &doc.layers[0];
    assert!((l.transform.scale - 0.875).abs() < 0.001, "contain scale");
    assert_eq!(l.transform.scale_y, None, "uniform after fit");
    assert!((l.transform.x - 275.0).abs() < 0.01, "centered in slot box");
    assert!((l.transform.y - 0.0).abs() < 0.01, "height fills box");
    if let chonk_core::LayerKind::Image { pixmap } = &l.kind {
        assert_eq!((pixmap.width(), pixmap.height()), (400, 800));
    } else {
        panic!("not an image");
    }
    // The slot box is STABLE: a second fill fits the original 900x700
    // box, not the letterboxed 350x700 the portrait left behind.
    doc.layers[0].slot_box = Some((900.0, 700.0));
    let wide = sk::Pixmap::new(800, 400).unwrap();
    assert!(template::fill_image_fit(&mut doc, "photo", &wide));
    let l = &doc.layers[0];
    assert!(
        (l.transform.scale - 1.125).abs() < 0.001,
        "fits original box"
    );
    // Roundtrip keeps the non-uniform case too.
    doc.layers[0].transform.scale_y = Some(3.0);
    let path = std::env::temp_dir().join("chonk-scale-y-test.chonk");
    chonk_core::save::save_chonk(&doc, &path).unwrap();
    let back = chonk_core::save::load_chonk(&path).unwrap();
    std::fs::remove_file(&path).ok();
    assert_eq!(back.layers[0].transform.scale_y, Some(3.0));
    assert_eq!(back.layers[0].slot_box, Some((900.0, 700.0)));
}

#[test]
fn arrow_render_and_roundtrip() {
    use chonk_core::{ArrowKind, arrow};
    let mut doc = Document::new(800, 600);
    doc.add_arrow(
        ArrowKind::Straight,
        (50.0, 50.0),
        (400.0, 300.0),
        10.0,
        (220, 38, 38, 255),
    );
    doc.add_arrow(
        ArrowKind::Curved,
        (600.0, 100.0),
        (200.0, 500.0),
        14.0,
        (245, 245, 245, 255),
    );
    let mut r = chonk_core::Renderer::new();
    let out = r.composite(&doc);

    // Regression: the shaft must NOT poke past the head tip. One px
    // beyond the tip along the shaft direction stays transparent.
    let out2 = {
        let mut d2 = Document::new(800, 600);
        d2.add_arrow(
            ArrowKind::Straight,
            (100.0, 300.0),
            (400.0, 300.0),
            10.0,
            (220, 38, 38, 255),
        );
        r.composite(&d2)
    };
    // Head interior (5px back from the tip) is red; one px past the tip
    // is clear (the old round shaft cap used to bleed through here).
    let c = out2.pixel(395, 300).expect("pixel");
    assert!(
        c.red() > 150 && c.green() < 90,
        "head interior is red: {c:?}"
    );
    assert!(
        out2.pixel(402, 300).is_none_or(|c| c.alpha() == 0),
        "nothing past the tip"
    );
    // Offset contract mirrors bounds.
    let dc = arrow::default_ctrl(50.0, 50.0, 400.0, 300.0);
    let (minx, miny, w, h) =
        arrow::arrow_bounds(ArrowKind::Straight, 50.0, 50.0, 400.0, 300.0, dc, 10.0);
    let off = arrow::arrow_offset(ArrowKind::Straight, 50.0, 50.0, 400.0, 300.0, dc, 10.0);
    assert!((off.0 - minx).abs() < 0.01 && (off.1 - miny).abs() < 0.01);
    assert!(w > 350.0 && h > 250.0);
    // .chonk roundtrip.
    let path = std::env::temp_dir().join("chonk-arrow-test.chonk");
    chonk_core::save::save_chonk(&doc, &path).unwrap();
    let back = chonk_core::save::load_chonk(&path).unwrap();
    assert_eq!(back.layers.len(), 2);
    if let LayerKind::Arrow {
        kind,
        x2,
        width,
        rgba,
        ..
    } = &back.layers[1].kind
    {
        assert_eq!(*kind, ArrowKind::Curved);
        assert!((*x2 - 200.0).abs() < 0.01);
        assert!((*width - 14.0).abs() < 0.01);
        assert_eq!(*rgba, (245, 245, 245, 255));
    } else {
        panic!("arrow lost");
    }
    std::fs::remove_file(&path).ok();
}

// ---------------------------------------------------------------- faces

/// Draw a cartoon face (license-free fixture) with the proportions the
/// Haar cascade responds to: face oval, dark brow/eye band, mouth.
fn synthetic_face(w: u32, h: u32) -> image::DynamicImage {
    use chonk_core::tiny_skia as sk;
    let mut pm = sk::Pixmap::new(w, h).unwrap();
    pm.fill(sk::Color::from_rgba8(150, 150, 150, 255));
    let (cx, cy, r) = (w as f32 * 0.5, h as f32 * 0.5, (w.min(h) as f32) * 0.33);
    let mut b = sk::PathBuilder::new();
    b.push_oval(sk::Rect::from_xywh(cx - r, cy - r * 1.3, r * 2.0, r * 2.6).unwrap());
    let p = b.finish().unwrap();
    let mut paint = sk::Paint::default();
    paint.set_color_rgba8(225, 200, 175, 255);
    pm.fill_path(
        &p,
        &paint,
        sk::FillRule::Winding,
        sk::Transform::default(),
        None,
    );
    let mut b2 = sk::PathBuilder::new();
    b2.push_rect(sk::Rect::from_xywh(cx - r * 0.7, cy - r * 0.35, r * 1.4, r * 0.22).unwrap());
    b2.push_oval(sk::Rect::from_xywh(cx - r * 0.55, cy - r * 0.28, r * 0.3, r * 0.2).unwrap());
    b2.push_oval(sk::Rect::from_xywh(cx + r * 0.25, cy - r * 0.28, r * 0.3, r * 0.2).unwrap());
    if let Some(p2) = b2.finish() {
        let mut dp = sk::Paint::default();
        dp.set_color_rgba8(40, 35, 30, 255);
        pm.fill_path(
            &p2,
            &dp,
            sk::FillRule::Winding,
            sk::Transform::default(),
            None,
        );
    }
    let mut b3 = sk::PathBuilder::new();
    b3.push_rect(sk::Rect::from_xywh(cx - r * 0.3, cy + r * 0.5, r * 0.6, r * 0.12).unwrap());
    if let Some(p3) = b3.finish() {
        let mut dp = sk::Paint::default();
        dp.set_color_rgba8(90, 50, 45, 255);
        pm.fill_path(
            &p3,
            &dp,
            sk::FillRule::Winding,
            sk::Transform::default(),
            None,
        );
    }
    let buf = image::RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec()).unwrap();
    image::DynamicImage::ImageRgba8(buf)
}

#[test]
fn tail_base_anchors_on_the_exit_edge() {
    let (w, h, r) = (300.0f32, 200.0, 36.0);
    // Tip above the box: base on the TOP edge, not spiking through the body.
    let (b1, b2) = chonk_core::bubble::tail_base(w, h, r, (150.0, -60.0), w * 0.18);
    assert!(
        b1.1 < h * 0.5 && b2.1 < h * 0.5,
        "upward tail base not on top edge: {b1:?} {b2:?}"
    );
    // Tip below: the classic bottom edge.
    let (b1, b2) = chonk_core::bubble::tail_base(w, h, r, (90.0, 270.0), w * 0.18);
    assert!(
        b1.1 > h * 0.5 && b2.1 > h * 0.5,
        "downward tail base not on bottom edge"
    );
    // Tip to the left: left edge.
    let (b1, b2) = chonk_core::bubble::tail_base(w, h, r, (-60.0, 100.0), w * 0.18);
    assert!(
        b1.0 < w * 0.5 && b2.0 < w * 0.5,
        "leftward tail base not on left edge"
    );
}

#[test]
fn aim_bubble_points_at_face_and_dodges_it() {
    let faces = [(400.0f32, 400.0, 200.0, 200.0)];
    // Bubble placed right on top of the face.
    let (bx, by, tail) =
        chonk_core::bubble::aim_bubble(350.0, 350.0, 300.0, 200.0, &faces, 1000.0, 1000.0).unwrap();
    // Body no longer overlaps the face rect.
    let ox = (bx + 300.0).min(600.0) - bx.max(400.0);
    let oy = (by + 200.0).min(600.0) - by.max(400.0);
    assert!(ox <= 0.0 || oy <= 0.0, "body still covers the face");
    // Body stays inside the canvas.
    assert!(bx >= 0.0 && by >= 0.0 && bx + 300.0 <= 1000.0 && by + 200.0 <= 1000.0);
    // Tail sticks out of the box...
    assert!(
        tail.0 < 0.0 || tail.0 > 300.0 || tail.1 < 0.0 || tail.1 > 200.0,
        "tail tip inside the body box: {tail:?}"
    );
    // ...and points toward the face center.
    let bc = (bx + 150.0, by + 100.0);
    let tip = (bx + tail.0, by + tail.1);
    let d = (tip.0 - bc.0, tip.1 - bc.1);
    let f = (500.0 - bc.0, 500.0 - bc.1);
    assert!(
        d.0 * f.0 + d.1 * f.1 > 0.0,
        "tail points away from the face"
    );
}

#[test]
fn aim_bubble_does_not_move_a_clear_bubble() {
    let faces = [(100.0f32, 100.0, 80.0, 80.0)];
    // Already clear of the face: the body must not move, only the tail.
    let (bx, by, tail) =
        chonk_core::bubble::aim_bubble(600.0, 600.0, 200.0, 100.0, &faces, 1000.0, 1000.0).unwrap();
    assert_eq!((bx, by), (600.0, 600.0));
    let bc = (bx + 100.0, by + 50.0);
    let tip = (bx + tail.0, by + tail.1);
    let d = (tip.0 - bc.0, tip.1 - bc.1);
    let f = (140.0 - bc.0, 140.0 - bc.1);
    assert!(
        d.0 * f.0 + d.1 * f.1 > 0.0,
        "tail points away from the face"
    );
}

#[test]
fn aim_bubble_without_faces_is_none() {
    assert!(chonk_core::bubble::aim_bubble(10.0, 10.0, 100.0, 100.0, &[], 500.0, 500.0).is_none());
}

#[test]
fn cascade_parses_completely() {
    // The bundled OpenCV cascade: 20 stages, 2094 features, every stage
    // populated. A parser regression shows up here before it shows up
    // as "detects nothing".
    let (features, stages, trees) = chonk_core::face::cascade_stats();
    assert_eq!(stages, 20);
    assert_eq!(features, 2094);
    assert_eq!(trees.len(), 20);
    assert!(trees.iter().all(|&t| t > 0));
}

#[test]
fn detects_synthetic_face() {
    // Small on purpose: the scan runs in debug profile under `cargo test`.
    // Eyes off: this fixture tests the FACE cascade; the drawn cartoon
    // eyes are not photo-like enough for the eye cascade (see
    // eye_verification_rejects_face_without_detectable_eyes).
    let img = synthetic_face(160, 160);
    let p = chonk_core::face::Params {
        verify_eyes: false,
        ..Default::default()
    };
    let faces = chonk_core::face::detect_faces_with(&img, 640, &p);
    assert!(!faces.is_empty(), "cascade must find the drawn face");
    let f = &faces[0];
    let cx = f.x + f.w * 0.5;
    let cy = f.y + f.h * 0.5;
    assert!((cx - 80.0).abs() < 40.0, "face center x out of range: {cx}");
    assert!((cy - 80.0).abs() < 45.0, "face center y out of range: {cy}");
}

#[test]
fn eye_verification_rejects_face_without_detectable_eyes() {
    // The same cartoon face, big enough for the eye cascade to apply
    // (>= EYE_VERIFY_MIN), with default params: the face cascade fires
    // but no photo-like eyes are found, so the candidate is dropped.
    // This is what kills face-shaped false positives on busy patterns.
    let img = synthetic_face(160, 160);
    let faces = chonk_core::face::detect_faces(&img, 640);
    assert!(
        faces.is_empty(),
        "eye verification should reject the cartoon face: {faces:?}"
    );
}

#[test]
fn no_faces_on_flat_or_structured_non_faces() {
    use chonk_core::tiny_skia as sk;
    // Flat gray: zero variance everywhere.
    let flat_buf = image::RgbaImage::from_pixel(160, 160, image::Rgba([150, 150, 150, 255]));
    let flat = image::DynamicImage::ImageRgba8(flat_buf);
    assert!(
        chonk_core::face::detect_faces(&flat, 640).is_empty(),
        "flat gray must yield nothing"
    );
    // Checkerboard: strong edges, no face structure.
    let mut pm = sk::Pixmap::new(160, 160).unwrap();
    for y in 0..160 / 20 {
        for x in 0..160 / 20 {
            let c = if (x + y) % 2 == 0 {
                sk::Color::from_rgba8(30, 30, 30, 255)
            } else {
                sk::Color::from_rgba8(230, 230, 230, 255)
            };
            let mut b = sk::PathBuilder::new();
            b.push_rect(sk::Rect::from_xywh((x * 20) as f32, (y * 20) as f32, 20.0, 20.0).unwrap());
            if let Some(p) = b.finish() {
                let mut paint = sk::Paint::default();
                paint.set_color(c);
                pm.fill_path(
                    &p,
                    &paint,
                    sk::FillRule::Winding,
                    sk::Transform::default(),
                    None,
                );
            }
        }
    }
    let buf = image::RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec()).unwrap();
    let board = image::DynamicImage::ImageRgba8(buf);
    assert!(
        chonk_core::face::detect_faces(&board, 640).is_empty(),
        "checkerboard must yield nothing"
    );
}

#[test]
fn dirty_region_patch_covers_bubble_tail_overhang() {
    // Drag smearing: the worker patches the previous canvas over the dirty
    // rect. A bubble's tail usually hangs OUTSIDE its box (aim_bubble points
    // it at a face), so a box-only rect leaves the vacated tail painted.
    use chonk_core::bubble::{BubbleKind, bubble_sprite_rect};
    let mut doc = Document::new(800, 600);
    doc.background = Background::Solid(sk::Color::from_rgba8(20, 20, 20, 255));
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 40.0,
        fill: sk::Color::from_rgba8(0, 0, 0, 255),
        ..TextStyle::default()
    };
    doc.add_bubble(
        "hi",
        style,
        BubbleKind::Speech,
        200.0,
        120.0,
        (300.0, 350.0),
    );
    let bl = doc.layers.len() - 1;
    doc.layers[bl].transform.x = 100.0;
    doc.layers[bl].transform.y = 80.0;

    let mut r = Renderer::new();
    let base = r.composite_at(&doc, 0);
    let is_bubble = |pm: &sk::Pixmap, x: u32, y: u32| -> bool {
        let p = pm.pixels()[(y as usize) * pm.width() as usize + x as usize];
        p.red() > 200 && p.green() > 200 && p.blue() > 200
    };
    // A painted pixel OUTSIDE the box (box = 100..300 x 80..200) can only be
    // the tail: find one to probe with.
    let probe = (300u32..420)
        .flat_map(|x| (210u32..440).map(move |y| (x, y)))
        .find(|(x, y)| is_bubble(&base, *x, *y))
        .expect("tail should be painted outside the box before the move");

    // Move the bubble right; the tail sweeps through (400,430).
    doc.layers[bl].transform.x = 400.0;
    let sprite = |x: f32, y: f32| {
        let (mx, my, mw, mh) = bubble_sprite_rect(200.0, 120.0, (300.0, 350.0));
        (x + mx, y + my, x + mx + mw, y + my + mh)
    };
    let patch = |r: &mut Renderer, base: &sk::Pixmap, rect: (f32, f32, f32, f32)| -> sk::Pixmap {
        let x0 = rect.0.max(0.0) as u32;
        let y0 = rect.1.max(0.0) as u32;
        let w = (rect.2.max(x0 as f32 + 1.0)) as u32 - x0;
        let h = (rect.3.max(y0 as f32 + 1.0)) as u32 - y0;
        let mut c = base.clone();
        let region = r.render_region_at(&doc, x0, y0, w, h, 0);
        Renderer::overlay_region(&mut c, &region, x0, y0);
        c
    };

    // Box-only rect (the bug): the vacated tail survives.
    let box_only = patch(&mut r, &base, (100.0, 80.0, 400.0 + 200.0, 80.0 + 120.0));
    assert!(
        is_bubble(&box_only, probe.0, probe.1),
        "box-only rect must reproduce the smear (guards the fix's premise)"
    );

    // Sprite rect at both positions (the fix): clean.
    let a = sprite(100.0, 80.0);
    let b = sprite(400.0, 80.0);
    let union = (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3));
    let fixed = patch(&mut r, &base, union);
    assert!(
        !is_bubble(&fixed, probe.0, probe.1),
        "vacated tail must be background after a sprite-rect patch"
    );
    assert!(
        (300u32..720)
            .flat_map(|x| (210u32..440).map(move |y| (x, y)))
            .any(|(x, y)| is_bubble(&fixed, x, y)),
        "the tail must still be painted at its NEW position"
    );
}

#[test]
fn bubble_body_survives_every_tail_direction() {
    // The sprite pixmap must cover the whole bubble_sprite_rect, not just
    // up to the tail's max corner: sizing it by the corner drops the
    // tail's negative overhang, chopping the body on the side OPPOSITE
    // the tail (an up-tail bubble lost most of its body; down-right tails
    // have no overhang, which is why the default looked fine).
    use chonk_core::bubble::BubbleKind;
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 40.0,
        fill: sk::Color::from_rgba8(0, 0, 0, 255),
        ..TextStyle::default()
    };
    let (w, h) = (200.0f32, 140.0f32);
    for (dx, dy) in [
        (0.0f32, -1.0),
        (1.0, -1.0),
        (1.0, 0.0),
        (1.0, 1.0),
        (0.0, 1.0),
        (-1.0, 1.0),
        (-1.0, 0.0),
        (-1.0, -1.0),
    ] {
        let mut doc = Document::new(900, 900);
        doc.background = Background::Solid(sk::Color::from_rgba8(20, 20, 20, 255));
        let tail = (100.0 + dx * 190.0, 70.0 + dy * 190.0);
        doc.add_bubble("hi", style.clone(), BubbleKind::Speech, w, h, tail);
        let l = doc.layers.last_mut().unwrap();
        l.transform.x = 350.0;
        l.transform.y = 350.0;
        let mut r = Renderer::new();
        let pm = r.composite_at(&doc, 0);
        let body_px = pm
            .data()
            .chunks(4)
            .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
            .count() as f32;
        // The body is a wobbly comic blob, so probe coverage rather than
        // exact corners: a chopped body loses far more than this.
        assert!(
            body_px > 0.55 * w * h,
            "tail ({dx},{dy}): only {body_px:.0} px painted (body area {})",
            w * h
        );
    }
}

#[test]
fn rotated_bubble_pivots_on_its_box_origin() {
    // The sprite offset (bubble tail overhang) must be applied in the
    // layer's LOCAL space. Adding it in doc space instead displaced the
    // body by (I - R) * offset once rotation actually worked — visible as
    // the bubble jumping sideways when rotated.
    use chonk_core::bubble::BubbleKind;
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 40.0,
        fill: sk::Color::from_rgba8(0, 0, 0, 255),
        ..TextStyle::default()
    };
    let bbox = |rot: f32| -> (i32, i32, i32, i32) {
        let mut doc = Document::new(900, 900);
        doc.background = Background::Solid(sk::Color::from_rgba8(20, 20, 20, 255));
        doc.add_bubble(
            "hi",
            style.clone(),
            BubbleKind::Speech,
            200.0,
            140.0,
            (100.0, -160.0),
        );
        let l = doc.layers.last_mut().unwrap();
        l.transform.x = 350.0;
        l.transform.y = 450.0;
        l.transform.rotation_deg = rot;
        let mut r = Renderer::new();
        let pm = r.composite_at(&doc, 0);
        let (mut mnx, mut mxx, mut mny, mut mxy) = (i32::MAX, 0, i32::MAX, 0);
        for (i, p) in pm.data().chunks(4).enumerate() {
            if p[0] > 200 && p[1] > 200 && p[2] > 200 {
                let (x, y) = (i as i32 % pm.width() as i32, i as i32 / pm.width() as i32);
                mnx = mnx.min(x);
                mxx = mxx.max(x);
                mny = mny.min(y);
                mxy = mxy.max(y);
            }
        }
        (mnx, mny, mxx, mxy)
    };
    let (x0, y0, x1, y1) = bbox(0.0);
    let (a0, b0, a1, b1) = bbox(180.0);
    // Mirroring the rot=0 bbox about the box origin (350,450) must give
    // the rot=180 bbox (a couple of px of antialiasing slack).
    let (e0, f0, e1, f1) = (
        350 - (x1 - 350),
        450 - (y1 - 450),
        350 - (x0 - 350),
        450 - (y0 - 450),
    );
    assert!(
        (a0 - e0).abs() <= 3
            && (b0 - f0).abs() <= 3
            && (a1 - e1).abs() <= 3
            && (b1 - f1).abs() <= 3,
        "rot=180 bbox ({a0},{b0})-({a1},{b1}) != mirrored ({e0},{f0})-({e1},{f1})"
    );
}

#[test]
fn transform_rotation_is_in_degrees() {
    // tiny-skia's pre_rotate takes degrees. Passing to_radians() made every
    // rotation ~57x too small (rot=90 rendered as 1.57 degrees), so the
    // panel's rot+/rot- appeared to do nothing.
    let t = chonk_core::document::Transform {
        x: 0.0,
        y: 0.0,
        scale: 1.0,
        scale_y: None,
        rotation_deg: 90.0,
    };
    let s = t.to_skia();
    assert!(
        (s.kx + 1.0).abs() < 1e-3,
        "kx should be -1 for 90deg, got {}",
        s.kx
    );
    assert!(
        (s.ky - 1.0).abs() < 1e-3,
        "ky should be +1 for 90deg, got {}",
        s.ky
    );
    let t45 = chonk_core::document::Transform {
        rotation_deg: 45.0,
        ..t.clone()
    };
    let s45 = t45.to_skia();
    assert!(
        (s45.kx + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3,
        "45deg kx = {}",
        s45.kx
    );
}
