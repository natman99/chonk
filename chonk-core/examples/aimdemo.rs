// Headless demo of face-aware bubble placement: load an image, detect
// faces, drop a bubble dead-center on the biggest face, then let
// bubble::aim_bubble dodge the face and point the tail at it. This is the
// exact pipeline the app runs on B / A, minus the window.
use chonk_core::bubble::{BubbleKind, aim_bubble};
use chonk_core::face::detect_faces_pixmap;
use chonk_core::{Document, Renderer, TextStyle};
use tiny_skia as sk;

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: aimdemo <image> [out.png]");
    let out = std::env::args().nth(2).unwrap_or_else(|| {
        format!(
            "{}-aim.png",
            path.rsplit_once('.').map_or(path.as_str(), |s| s.0)
        )
    });
    let bytes = std::fs::read(&path).expect("read input");
    let pm = chonk_core::codecs::load_image(&bytes).expect("decode input");
    let (iw, ih) = (pm.width(), pm.height());

    let mut doc = Document::new(iw, ih);
    doc.add_image(pm.clone());

    let faces = detect_faces_pixmap(&pm, 640);
    for f in &faces {
        println!(
            "face: x={:.0} y={:.0} w={:.0} h={:.0} score={:.1}",
            f.x, f.y, f.w, f.h, f.score
        );
    }
    let Some(f) = faces
        .iter()
        .max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)))
    else {
        eprintln!("no faces found");
        return;
    };

    let bw = (iw as f32 * 0.4).clamp(160.0, 900.0);
    let bh = (ih as f32 * 0.25).clamp(120.0, 600.0);
    doc.add_bubble(
        "he's got it",
        TextStyle {
            font_family: "Noto Sans".into(),
            font_size: 48.0,
            fill: sk::Color::from_rgba8(10, 10, 12, 255),
            ..TextStyle::default()
        },
        BubbleKind::Speech,
        bw,
        bh,
        (bw * 0.30, bh * 1.35),
    );
    let bi = doc.layers.len() - 1;
    // Worst case: the user drops the bubble right on the face.
    if let Some(l) = doc.layers.get_mut(bi) {
        l.transform.x = f.x + f.w * 0.5 - bw * 0.5;
        l.transform.y = f.y + f.h * 0.5 - bh * 0.5;
    }
    let rects: Vec<(f32, f32, f32, f32)> = faces.iter().map(|r| (r.x, r.y, r.w, r.h)).collect();
    let l = &doc.layers[bi];
    if let Some((nx, ny, tail)) = aim_bubble(
        l.transform.x,
        l.transform.y,
        bw,
        bh,
        &rects,
        iw as f32,
        ih as f32,
    ) {
        let l = doc.layers.get_mut(bi).unwrap();
        l.transform.x = nx;
        l.transform.y = ny;
        if let chonk_core::LayerKind::Bubble { tail: t, .. } = &mut l.kind {
            *t = tail;
        }
        println!(
            "bubble: body=({nx:.0},{ny:.0}) tail=({:.0},{:.0})",
            tail.0, tail.1
        );
    }

    let mut r = Renderer::new();
    let pix = r.composite(&doc);
    pix.save_png(&out).expect("write png");
    println!("wrote {out}");
}
