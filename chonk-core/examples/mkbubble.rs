use chonk_core::bubble::BubbleKind;
use chonk_core::save::save_chonk;
use chonk_core::{Document, TextStyle};
use std::path::Path;
use tiny_skia as sk;

fn main() {
    let mut doc = Document::new(1080, 1080);
    doc.add_text(
        "when the meme opens and there are three kinds of bubble",
        TextStyle {
            font_family: "Anton".into(),
            font_size: 64.0,
            ..TextStyle::default()
        },
    );
    if let Some(l) = doc.layers.last_mut() {
        l.transform.x = 90.0;
        l.transform.y = 60.0;
    }
    doc.add_bubble(
        "speech!",
        TextStyle {
            font_family: "Noto Sans".into(),
            font_size: 48.0,
            fill: sk::Color::from_rgba8(10, 10, 12, 255),
            ..TextStyle::default()
        },
        BubbleKind::Speech,
        300.0,
        180.0,
        (90.0, 240.0),
    );
    if let Some(l) = doc.layers.last_mut() {
        l.transform.x = 120.0;
        l.transform.y = 300.0;
    }
    doc.add_bubble(
        "thought...",
        TextStyle {
            font_family: "Noto Sans".into(),
            font_size: 48.0,
            fill: sk::Color::from_rgba8(10, 10, 12, 255),
            ..TextStyle::default()
        },
        BubbleKind::Thought,
        300.0,
        180.0,
        (150.0, 260.0),
    );
    if let Some(l) = doc.layers.last_mut() {
        l.transform.x = 620.0;
        l.transform.y = 300.0;
    }
    doc.add_bubble(
        "SHOUT",
        TextStyle {
            font_family: "Archivo Black".into(),
            font_size: 48.0,
            fill: sk::Color::from_rgba8(200, 30, 30, 255),
            ..TextStyle::default()
        },
        BubbleKind::Shout,
        300.0,
        180.0,
        (150.0, 250.0),
    );
    if let Some(l) = doc.layers.last_mut() {
        l.transform.x = 390.0;
        l.transform.y = 680.0;
    }
    save_chonk(&doc, Path::new("/tmp/bubble-demo.chonk")).unwrap();
    println!("wrote /tmp/bubble-demo.chonk");
}
