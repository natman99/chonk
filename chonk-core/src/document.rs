use tiny_skia as sk;

/// Placement of a layer on the canvas: rotate, then scale, then translate
/// (scale/rotation are about the layer's own origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    /// Independent vertical scale (free-aspect image resize). `None` =
    /// uniform with `scale`.
    pub scale_y: Option<f32>,
    pub rotation_deg: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            scale: 1.0,
            scale_y: None,
            rotation_deg: 0.0,
        }
    }
}

impl Transform {
    /// Effective vertical scale.
    pub fn sy(&self) -> f32 {
        self.scale_y.unwrap_or(self.scale)
    }

    pub fn to_skia(&self) -> sk::Transform {
        let t = sk::Transform::from_translate(self.x, self.y);
        let t = t.pre_scale(self.scale, self.sy());
        if self.rotation_deg != 0.0 {
            // tiny-skia's pre_rotate takes DEGREES (its own docs say so).
            // Passing to_radians() made every rotation ~57x too small:
            // rot=90 produced a 1.57-degree matrix, so bubbles/text
            // looked unrotated no matter how far the panel was clicked.
            t.pre_rotate(self.rotation_deg)
        } else {
            t
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Background {
    Transparent,
    Solid(sk::Color),
    /// Linear gradient in canvas pixel coordinates (quote-card backgrounds).
    LinearGradient {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        stops: Vec<(f32, sk::Color)>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub dx: f32,
    pub dy: f32,
    /// Blur radius in pixels (0 = hard offset shadow).
    pub blur: f32,
    pub color: sk::Color,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub font_family: String,
    pub font_size: f32,
    pub fill: sk::Color,
    /// (color, stroke width)
    pub stroke: Option<(sk::Color, f32)>,
    pub shadow: Option<Shadow>,
    pub align: TextAlign,
    /// Wrap box width; `None` disables wrapping.
    pub max_width: Option<f32>,
    /// Auto-fit: shrink the font size until the text fits this box (quote cards).
    pub fit_box: Option<(f32, f32)>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            font_size: 32.0,
            fill: sk::Color::from_rgba8(0, 0, 0, 255),
            stroke: None,
            shadow: None,
            align: TextAlign::Center,
            max_width: None,
            fit_box: None,
        }
    }
}

/// Animated raster source (GIF): premultiplied frames + per-frame delays.
#[derive(Clone, Debug)]
pub struct AnimatedImage {
    pub frames: Vec<sk::Pixmap>,
    pub delays_ms: Vec<u32>,
}

impl AnimatedImage {
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn frame(&self, index: usize) -> &sk::Pixmap {
        &self.frames[index % self.frames.len()]
    }
}

#[derive(Clone, Debug)]
pub enum LayerKind {
    Image {
        pixmap: sk::Pixmap,
    },
    AnimatedImage {
        image: AnimatedImage,
    },
    Svg {
        tree: usvg::Tree,
    },
    Text {
        text: String,
        style: TextStyle,
    },
    /// Speech/thought/shout bubble: vector shape with auto-fit text.
    /// Box is (w, h) at (x, y); tail tip in box coordinates.
    Bubble {
        text: String,
        style: TextStyle,
        kind: crate::bubble::BubbleKind,
        w: f32,
        h: f32,
        tail: (f32, f32),
    },
    /// Meme arrow: vector stroke + solid head. Points are layer-local;
    /// (x1,y1) tail, (x2,y2) head tip. rgba is the stroke color.
    Arrow {
        kind: crate::arrow::ArrowKind,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        /// Bezier control point (Curved only; draggable in the UI).
        ctrl: (f32, f32),
        width: f32,
        rgba: (u8, u8, u8, u8),
    },
}

/// Porter-Duff separable blend modes for layer compositing.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    pub fn to_skia(self) -> sk::BlendMode {
        match self {
            BlendMode::Normal => sk::BlendMode::SourceOver,
            BlendMode::Multiply => sk::BlendMode::Multiply,
            BlendMode::Screen => sk::BlendMode::Screen,
            BlendMode::Overlay => sk::BlendMode::Overlay,
            BlendMode::Darken => sk::BlendMode::Darken,
            BlendMode::Lighten => sk::BlendMode::Lighten,
            BlendMode::ColorDodge => sk::BlendMode::ColorDodge,
            BlendMode::ColorBurn => sk::BlendMode::ColorBurn,
            BlendMode::HardLight => sk::BlendMode::HardLight,
            BlendMode::SoftLight => sk::BlendMode::SoftLight,
            BlendMode::Difference => sk::BlendMode::Difference,
            BlendMode::Exclusion => sk::BlendMode::Exclusion,
            BlendMode::Hue => sk::BlendMode::Hue,
            BlendMode::Saturation => sk::BlendMode::Saturation,
            BlendMode::Color => sk::BlendMode::Color,
            BlendMode::Luminosity => sk::BlendMode::Luminosity,
        }
    }

    /// Cycle order for the `,` / `.` keys.
    pub const CYCLE: [BlendMode; 16] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ];

    pub fn short_name(self) -> &'static str {
        match self {
            BlendMode::Normal => "normal",
            BlendMode::Multiply => "multiply",
            BlendMode::Screen => "screen",
            BlendMode::Overlay => "overlay",
            BlendMode::Darken => "darken",
            BlendMode::Lighten => "lighten",
            BlendMode::ColorDodge => "dodge",
            BlendMode::ColorBurn => "burn",
            BlendMode::HardLight => "hardlight",
            BlendMode::SoftLight => "softlight",
            BlendMode::Difference => "diff",
            BlendMode::Exclusion => "excl",
            BlendMode::Hue => "hue",
            BlendMode::Saturation => "sat",
            BlendMode::Color => "color",
            BlendMode::Luminosity => "lum",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub kind: LayerKind,
    pub transform: Transform,
    pub opacity: f32,
    pub visible: bool,
    pub blend: BlendMode,
    /// Template slot: fillable by name (see template.rs). A document
    /// with slots is a template; filling one produces a meme.
    pub slot: Option<Slot>,
    /// How many deep-fry rungs have been applied (F uses rung = depth,
    /// clamped to the ladder). Lives on the layer so undo/redo and
    /// .chonk roundtrips keep the ladder position honest.
    pub fry_depth: u8,
    /// Stable display-space box (w, h in canvas px) for an image slot.
    /// Set when a slot is marked and follows corner-handle resizes, so
    /// slot fills always fit the SAME box regardless of what image last
    /// occupied it. `None` = use the layer's current display size.
    pub slot_box: Option<(f32, f32)>,
}

/// A named, fillable slot in a template document.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub name: String,
    pub kind: SlotKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SlotKind {
    /// Fill with a string (replaces the caption text).
    Text,
    /// Fill with an image (scaled to the slot's current display box).
    Image,
}

impl Layer {
    pub fn new(kind: LayerKind) -> Self {
        Self {
            kind,
            transform: Transform::default(),
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            slot: None,
            fry_depth: 0,
            slot_box: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    pub width: u32,
    pub height: u32,
    pub background: Background,
    pub layers: Vec<Layer>,
}

impl Document {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            background: Background::Transparent,
            layers: Vec::new(),
        }
    }

    pub fn add_layer(&mut self, kind: LayerKind) -> &mut Layer {
        self.layers.push(Layer::new(kind));
        self.layers.last_mut().unwrap()
    }

    /// Media layers enter above any existing media but below text:
    /// newest photo on top of older photos, captions stay readable.
    /// Returns the landing index.
    pub fn add_layer_media(&mut self, kind: LayerKind) -> usize {
        let top_media = self
            .layers
            .iter()
            .rposition(|l| !matches!(l.kind, LayerKind::Text { .. }));
        let bottom_text = self
            .layers
            .iter()
            .position(|l| matches!(l.kind, LayerKind::Text { .. }));
        let idx = match top_media {
            Some(t) => t + 1,
            None => 0,
        };
        let idx = match bottom_text {
            Some(b) => idx.min(b),
            None => idx,
        };
        self.layers.insert(idx, Layer::new(kind));
        idx
    }

    pub fn add_image(&mut self, pixmap: sk::Pixmap) -> usize {
        self.add_layer_media(LayerKind::Image { pixmap })
    }

    pub fn add_animated(&mut self, image: AnimatedImage) -> usize {
        self.add_layer_media(LayerKind::AnimatedImage { image })
    }

    pub fn add_svg(&mut self, tree: usvg::Tree) -> usize {
        self.add_layer_media(LayerKind::Svg { tree })
    }

    pub fn add_text(&mut self, text: impl Into<String>, style: TextStyle) -> &mut Layer {
        self.add_layer(LayerKind::Text {
            text: text.into(),
            style,
        })
    }

    /// Speech bubble at box (x, y, w, h) with the tail tip in box coords.
    pub fn add_bubble(
        &mut self,
        text: impl Into<String>,
        style: TextStyle,
        kind: crate::bubble::BubbleKind,
        w: f32,
        h: f32,
        tail: (f32, f32),
    ) -> &mut Layer {
        self.add_layer(LayerKind::Bubble {
            text: text.into(),
            style,
            kind,
            w,
            h,
            tail,
        })
    }

    /// Add a meme arrow (tail -> head tip, layer-local coords).
    pub fn add_arrow(
        &mut self,
        kind: crate::arrow::ArrowKind,
        (x1, y1): (f32, f32),
        (x2, y2): (f32, f32),
        width: f32,
        rgba: (u8, u8, u8, u8),
    ) -> &mut Layer {
        let ctrl = crate::arrow::default_ctrl(x1, y1, x2, y2);
        self.add_layer(LayerKind::Arrow {
            kind,
            x1,
            y1,
            x2,
            y2,
            ctrl,
            width,
            rgba,
        })
    }

    /// Resize the canvas, clamping every layer back into bounds.
    pub fn set_size(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        for l in &mut self.layers {
            l.transform.x = l.transform.x.clamp(0.0, self.width as f32);
            l.transform.y = l.transform.y.clamp(0.0, self.height as f32);
        }
    }
}
