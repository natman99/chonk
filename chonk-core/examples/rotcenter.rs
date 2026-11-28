// Visual check: an up-tail bubble at rot 0/45/90/180 with the app-side
// center-pivot compensation (mirrors MemeView::set_rotation). Before the
// fix the sprite offset was added in doc space, so each click flung the
// body across the canvas instead of rotating it in place.
use chonk_core::TextStyle;
use chonk_core::bubble::BubbleKind;
use chonk_core::document::{Background, Document};
use chonk_core::render::Renderer;
use chonk_core::tiny_skia as sk;

fn main() {
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 40.0,
        fill: sk::Color::from_rgba8(0, 0, 0, 255),
        ..TextStyle::default()
    };
    let mut doc = Document::new(1200, 400);
    doc.background = Background::Solid(sk::Color::from_rgba8(235, 235, 235, 255));
    for (k, deg) in [0.0f32, 45.0, 90.0, 180.0].iter().enumerate() {
        doc.add_bubble(
            "hi",
            style.clone(),
            BubbleKind::Speech,
            200.0,
            140.0,
            (100.0, -160.0),
        );
        let l = doc.layers.last_mut().unwrap();
        // Keep the box CENTER fixed at (100 + 250k, 200) across rotation,
        // the way MemeView::set_rotation does.
        let (cx, cy) = (100.0f32 + 250.0 * k as f32, 200.0f32);
        let center_off = |deg: f32| -> (f32, f32) {
            let r = deg.to_radians();
            (
                100.0 * r.cos() - 70.0 * r.sin(),
                100.0 * r.sin() + 70.0 * r.cos(),
            )
        };
        let (a, b) = (center_off(0.0), center_off(*deg));
        l.transform.x = cx - (b.0 - a.0);
        l.transform.y = cy - (b.1 - a.1);
        l.transform.rotation_deg = *deg;
    }
    let mut r = Renderer::new();
    r.composite_at(&doc, 0)
        .save_png("/tmp/rot-center.png")
        .unwrap();
    println!("saved /tmp/rot-center.png");
}
