use chonk_core::save::save_chonk;
use chonk_core::{Document, TextStyle};
use std::path::Path;
use tiny_skia as sk;

fn main() {
    let mut doc = Document::new(1080, 1080);
    // Image slot: grey placeholder.
    let mut pm = sk::Pixmap::new(900, 700).unwrap();
    pm.fill(sk::Color::from_rgba8(180, 180, 190, 255));
    let idx = doc.add_image(pm);
    if let Some(l) = doc.layers.get_mut(idx) {
        l.transform.x = 90.0;
        l.transform.y = 220.0;
        l.slot = Some(chonk_core::Slot {
            name: "photo".into(),
            kind: chonk_core::SlotKind::Image,
        });
    }
    // Text slot: the classic top caption.
    doc.add_text(
        "top text here",
        TextStyle {
            font_family: "Anton".into(),
            font_size: 88.0,
            ..TextStyle::default()
        },
    );
    if let Some(l) = doc.layers.last_mut() {
        l.transform.x = 90.0;
        l.transform.y = 60.0;
        l.slot = Some(chonk_core::Slot {
            name: "caption".into(),
            kind: chonk_core::SlotKind::Text,
        });
    }
    save_chonk(&doc, Path::new("/tmp/template-demo.chonk")).unwrap();
    println!("wrote /tmp/template-demo.chonk");
}
