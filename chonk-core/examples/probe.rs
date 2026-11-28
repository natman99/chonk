use chonk_core::document::Shadow;
use chonk_core::document::TextStyle;
use chonk_core::text::TextEngine;
use chonk_core::tiny_skia as sk;

fn main() {
    let mut e = TextEngine::new();
    let style = TextStyle {
        font_family: "Anton".into(),
        font_size: 260.0,
        ..TextStyle::default()
    };
    let rt = e.render("CHONK", &style).unwrap();
    println!("pixmap: {}x{}", rt.pixmap.width(), rt.pixmap.height());
    // ink bounds of the pixmap
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for y in 0..rt.pixmap.height() {
        for x in 0..rt.pixmap.width() {
            if rt
                .pixmap
                .pixel(x, y)
                .map(|c| c.alpha() > 0)
                .unwrap_or(false)
            {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    println!("ink: x{x0}..x{x1} y{y0}..y{y1}");
    // with stroke + shadow like the quote demo
    let style2 = TextStyle {
        stroke: Some((sk::Color::BLACK, 14.0)),
        shadow: Some(Shadow {
            dx: 6.0,
            dy: 6.0,
            blur: 0.0,
            color: sk::Color::from_rgba8(0, 0, 0, 153),
        }),
        ..style.clone()
    };
    let rt2 = e.render("CHONK", &style2).unwrap();
    println!(
        "with stroke/shadow pixmap: {}x{}",
        rt2.pixmap.width(),
        rt2.pixmap.height()
    );
    // short single line vs max_width
    let style3 = TextStyle {
        max_width: Some(900.0),
        ..style.clone()
    };
    let rt3 = e.render("CHONK", &style3).unwrap();
    println!(
        "max_width 900 pixmap: {}x{}",
        rt3.pixmap.width(),
        rt3.pixmap.height()
    );
}
