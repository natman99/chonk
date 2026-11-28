// Repro for the drag "smearing" bug. Phase 1: the preview-scale full
// composite path (clean). Phase 2: the full-res dirty-region patch path the
// worker uses when zoom >= 1, with the app's box-only dirty rect — the
// bubble's tail overhang lies outside that rect.
use chonk_core::TextStyle;
use chonk_core::bubble::BubbleKind;
use chonk_core::document::Document;
use chonk_core::render::Renderer;

fn white_in(pm: &chonk_core::tiny_skia::Pixmap, x0: u32, y0: u32, x1: u32, y1: u32) -> u32 {
    let d = pm.data();
    let mut n = 0;
    for y in y0..y1.min(pm.height()) {
        for x in x0..x1.min(pm.width()) {
            let i = ((y as usize) * pm.width() as usize + x as usize) * 4;
            if d[i] > 235 && d[i + 1] > 235 && d[i + 2] > 235 {
                n += 1;
            }
        }
    }
    n
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: smear <image>");
    let bytes = std::fs::read(&path).unwrap();
    let pm = chonk_core::codecs::load_image(&bytes).unwrap();
    let mut doc = Document::new(pm.width(), pm.height());
    doc.add_image(pm);
    doc.add_bubble(
        "hi chat",
        TextStyle {
            font_family: "Noto Sans".into(),
            font_size: 120.0,
            ..Default::default()
        },
        BubbleKind::Speech,
        900.0,
        420.0,
        (1150.0, 900.0), // tail tip far outside the box (aim_bubble output)
    );
    let bl = doc.layers.len() - 1;
    doc.layers[bl].transform.x = 200.0;
    doc.layers[bl].transform.y = 300.0;
    let mut r = Renderer::new();

    // Phase 1: preview-scale full composite (what the app does at zoom<1).
    let a = r.composite_scaled(&doc, 0, 0.146);
    println!(
        "preview path, vacated box white: {}",
        white_in(&a, 20, 30, 170, 130)
    );

    // Phase 2: full-res dirty-region patch, app-style box-only rect.
    let base = r.composite_at(&doc, 0);
    let (oldx, oldy, w, h) = (200.0f32, 300.0f32, 900.0f32, 420.0f32);
    let (nx, ny) = (700.0f32, 600.0f32);
    doc.layers[bl].transform.x = nx;
    doc.layers[bl].transform.y = ny;
    let (rx, ry) = (oldx.min(nx) as u32, oldy.min(ny) as u32);
    let (rw, rh) = (
        (oldx.max(nx) + w + 2.0) as u32 - rx,
        (oldy.max(ny) + h + 2.0) as u32 - ry,
    );
    let mut c = base.clone();
    let region = r.render_region_at(&doc, rx, ry, rw, rh, 0);
    Renderer::overlay_region(&mut c, &region, rx, ry);
    c.save_png("/tmp/smear-region.png").unwrap();
    // The tail swept from (200+1150, 300+900) to (700+1150, 600+900): sample
    // the OLD tail tip neighbourhood, which the box-only rect excludes.
    println!(
        "region path (box-only rect {rw}x{rh}), old-tail white: {}",
        white_in(&c, 1100, 1000, 1500, 1300)
    );
}
