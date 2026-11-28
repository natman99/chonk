// Render speech bubbles with the tail pointing in 8 directions, to see
// which directions clip the body.
use chonk_core::TextStyle;
use chonk_core::bubble::BubbleKind;
use chonk_core::document::Document;
use chonk_core::render::Renderer;
use chonk_core::tiny_skia as sk;

fn main() {
    let rot: f32 = std::env::args()
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    let out = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "/tmp/tail-dirs.png".to_string());
    let mut doc = Document::new(1400, 1200);
    doc.background =
        chonk_core::document::Background::Solid(sk::Color::from_rgba8(200, 210, 230, 255));
    let dirs: [(f32, f32); 8] = [
        (0.0, -1.0),
        (1.0, -1.0),
        (1.0, 0.0),
        (1.0, 1.0),
        (0.0, 1.0),
        (-1.0, 1.0),
        (-1.0, 0.0),
        (-1.0, -1.0),
    ];
    let style = TextStyle {
        font_family: "Noto Sans".into(),
        font_size: 60.0,
        fill: sk::Color::from_rgba8(0, 0, 0, 255),
        ..TextStyle::default()
    };
    for (i, (dx, dy)) in dirs.iter().enumerate() {
        let (col, row) = (i % 4, i / 4);
        let bx = 120.0 + col as f32 * 330.0;
        let by = 150.0 + row as f32 * 500.0;
        doc.add_bubble(
            "hi",
            style.clone(),
            BubbleKind::Speech,
            200.0,
            140.0,
            (100.0 + dx * 190.0, 70.0 + dy * 190.0),
        );
        let l = doc.layers.last_mut().unwrap();
        l.transform.x = bx;
        l.transform.y = by;
        l.transform.rotation_deg = rot;
    }
    let mut r = Renderer::new();
    let pm = r.composite_at(&doc, 0);
    pm.save_png(&out).unwrap();
    println!("wrote {out} (rot={rot})");
}
