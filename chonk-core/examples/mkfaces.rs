//! Three synthetic faces at different scales on one canvas — recall probe.
use chonk_core::tiny_skia as sk;

fn draw_face(pm: &mut sk::Pixmap, cx: f32, cy: f32, r: f32) {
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
}

fn main() {
    let mut pm = sk::Pixmap::new(900, 400).unwrap();
    pm.fill(sk::Color::from_rgba8(150, 150, 150, 255));
    let centers = [
        (150.0f32, 200.0f32, 100.0f32),
        (450.0, 200.0, 60.0),
        (700.0, 200.0, 30.0),
    ];
    for &(cx, cy, r) in &centers {
        draw_face(&mut pm, cx, cy, r);
    }
    let buf = image::RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec()).unwrap();
    let img = image::DynamicImage::ImageRgba8(buf);
    let faces = chonk_core::face::detect_faces(&img, 640);
    println!("{} face(s) detected (3 drawn: r=100,60,30)", faces.len());
    for f in &faces {
        println!(
            "  x={:.0} y={:.0} w={:.0} score={:.1}",
            f.x, f.y, f.w, f.score
        );
    }
    for &(cx, _, _) in &centers {
        let hit = faces.iter().any(|f| (f.x + f.w * 0.5 - cx).abs() < 60.0);
        println!(
            "  face at cx={cx:.0}: {}",
            if hit { "FOUND" } else { "MISS" }
        );
    }
}
