//! Face detection: a faithful Viola-Jones cascade runner for the OpenCV
//! "tree-based gentle adaboost" XML format, over the bundled
//! frontalface_alt2 cascade (BSD-licensed, assets/haarcascade_frontalface_alt2.xml).
//!
//! Pure Rust on top of imageproc's integral image — no ONNX, no new heavy
//! deps (quick-xml is already in the tree via resvg). Semantics mirror
//! OpenCV's haar.cpp/cascadedetect.cpp: internal-node records are
//! `left right featureIdx threshold`; child >= 1 = next node index,
//! child <= 0 = leaf alpha[-child]; weights are scaled by 1/window-area
//! with rect[0]'s weight replaced by -sum0/area0; thresholds are compared
//! against value / (variance-normalized window). The bundled cascade has no
//! tilted features (no <tilted> tags in the XML), so tilted support is
//! intentionally absent.
//!
//! Runs on the render worker, never the UI thread. Feed it a downscaled
//! image (max_dim) — meme layouts have big faces; 640 is plenty.
//!
//! Quality note: Haar cascades are frontal-only. If quality disappoints
//! for meme sources, the roadmap fallback is a tiny ONNX detector (ort +
//! UltraFace ~250KB) behind this same API.

use std::sync::OnceLock;

use crate::tiny_skia as sk;
use image::{GenericImageView, ImageBuffer, Luma, imageops};
use imageproc::integral_image::integral_image;

const CASCADE_XML: &[u8] = include_bytes!("../assets/haarcascade_frontalface_alt2.xml");

/// Window edge of the training cascade (20x20).
const BASE: f32 = 20.0;
/// Scale ladder step.
const SCALE_FACTOR: f32 = 1.15;
/// Scan knobs. The defaults are the tuned operating point (see the sweep
/// comment on `Default`); they are parameters rather than constants
/// because the right trade-off depends on what the caller does with a
/// false positive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    /// Scan step in pixels at each scale. Smaller finds more (and smaller)
    /// faces, proportionally slower.
    pub stride: i32,
    /// An overlapping-window group must have MORE members than this to
    /// count as a detection (OpenCV's minNeighbors analogue) — the main
    /// false-positive control.
    pub min_neighbors: i32,
    /// Verify each face candidate with the bundled eye cascade: a face is
    /// kept only if an eye is found in its upper-middle. This is OpenCV's
    /// classic face+eye recipe and the only reliable killer of
    /// face-shaped false positives on busy patterns (floral shirts do it).
    pub verify_eyes: bool,
}

impl Default for Params {
    /// stride 4 / min_neighbors 5: swept on messi5, lena, basketball1/2
    /// and graf1/3 (OpenCV sample images, ground-truthed by eye). Keeps
    /// every real face down to ~40px in a 640px frame; the floral-shirt
    /// false positive on basketball2 needs min_neighbors >= 5.
    fn default() -> Self {
        Self {
            stride: 4,
            min_neighbors: 4,
            verify_eyes: true,
        }
    }
}

/// A detected face in the input image's pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Cascade confidence (last-stage sum): comparable between detections
    /// in one image, not calibrated across images.
    pub score: f32,
}

// ---------------------------------------------------------------- parsing

struct Feature {
    /// (x, y, w, h, weight) in training-window coordinates.
    rects: Vec<(i32, i32, i32, i32, f32)>,
}

/// One internal node of a weak-classifier tree.
struct DTreeNode {
    left: i32,
    right: i32,
    feat: usize,
    thr: f32,
}

struct Tree {
    nodes: Vec<DTreeNode>,
    leaves: Vec<f32>,
}

struct Stage {
    thr: f32,
    trees: Vec<Tree>,
}

pub struct Cascade {
    features: Vec<Feature>,
    stages: Vec<Stage>,
}

/// OpenCV FileStorage writes floats like "-1." / "2.5e-03"; Rust's parser
/// accepts "-1" but be defensive about a bare trailing dot.
fn flt(t: &str) -> Result<f32, String> {
    t.trim()
        .parse::<f32>()
        .map_err(|e| format!("bad float {t:?}: {e}"))
}

/// The enclosing named section of the path stack, if any.
fn section(path: &[String]) -> Option<&str> {
    path.iter()
        .find(|p| p.as_str() == "features" || p.as_str() == "stages")
        .map(|p| p.as_str())
}

impl Cascade {
    fn parse(xml: &str) -> Result<Cascade, String> {
        use quick_xml::events::Event;
        use quick_xml::reader::Reader;

        let mut rd = Reader::from_str(xml);
        rd.config_mut().trim_text(true);

        let mut features: Vec<Feature> = Vec::new();
        let mut stages: Vec<Stage> = Vec::new();

        let mut path: Vec<String> = Vec::new();
        // Feature accumulation (inside <features>).
        let mut cur_rects: Vec<(i32, i32, i32, i32, f32)> = Vec::new();
        // Stage accumulation (inside <stages>).
        let mut stage_thr: f32 = 0.0;
        let mut trees: Vec<Tree> = Vec::new();
        // Tree accumulation (inside <weakClassifiers>).
        let mut nodes: Vec<DTreeNode> = Vec::new();
        let mut leaves: Vec<f32> = Vec::new();

        loop {
            match rd.read_event().map_err(|e| e.to_string())? {
                Event::Start(e) => {
                    path.push(String::from_utf8_lossy(e.name().as_ref()).into_owned());
                }
                Event::Text(e) => {
                    let t = e.decode().map_err(|e| e.to_string())?;
                    let t = t.trim();
                    if t.is_empty() {
                        continue;
                    }
                    let leaf = path.last().map(String::as_str).unwrap_or("");
                    match (section(&path), leaf) {
                        (Some("features"), "_") => {
                            let toks: Vec<&str> = t.split_whitespace().collect();
                            if toks.len() != 5 {
                                return Err(format!("feature rect too short: {t:?}"));
                            }
                            cur_rects.push((
                                toks[0].parse().map_err(|_| "rect x")?,
                                toks[1].parse().map_err(|_| "rect y")?,
                                toks[2].parse().map_err(|_| "rect w")?,
                                toks[3].parse().map_err(|_| "rect h")?,
                                flt(toks[4])?,
                            ));
                        }
                        (Some("stages"), "stageThreshold") => stage_thr = flt(t)?,
                        (Some("stages"), "internalNodes") => {
                            let toks: Vec<&str> = t.split_whitespace().collect();
                            if !toks.len().is_multiple_of(4) {
                                return Err(format!("internalNodes not a multiple of 4: {t:?}"));
                            }
                            for c in toks.chunks(4) {
                                nodes.push(DTreeNode {
                                    left: c[0].parse().map_err(|_| "node left")?,
                                    right: c[1].parse().map_err(|_| "node right")?,
                                    feat: c[2].parse().map_err(|_| "node feat")?,
                                    thr: flt(c[3])?,
                                });
                            }
                        }
                        (Some("stages"), "leafValues") => {
                            for tok in t.split_whitespace() {
                                leaves.push(flt(tok)?);
                            }
                        }
                        _ => {}
                    }
                }
                Event::End(e) => {
                    let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                    path.pop();
                    if name == "_" {
                        match path.last().map(String::as_str) {
                            Some("features") => {
                                if !cur_rects.is_empty() {
                                    features.push(Feature {
                                        rects: std::mem::take(&mut cur_rects),
                                    });
                                }
                            }
                            Some("weakClassifiers") => {
                                trees.push(Tree {
                                    nodes: std::mem::take(&mut nodes),
                                    leaves: std::mem::take(&mut leaves),
                                });
                            }
                            Some("stages") => {
                                stages.push(Stage {
                                    thr: stage_thr,
                                    trees: std::mem::take(&mut trees),
                                });
                                stage_thr = 0.0;
                            }
                            _ => {}
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if stages.is_empty() || features.is_empty() {
            return Err("cascade has no stages/features".into());
        }
        for st in &stages {
            for t in &st.trees {
                if t.leaves.is_empty() {
                    return Err("tree without leaves".into());
                }
                for n in &t.nodes {
                    if n.feat >= features.len() {
                        return Err(format!("feature index {} out of range", n.feat));
                    }
                    if n.left > 0 && (n.left as usize) >= t.nodes.len() {
                        return Err("node left index out of range".into());
                    }
                    if n.right > 0 && (n.right as usize) >= t.nodes.len() {
                        return Err("node right index out of range".into());
                    }
                }
            }
        }
        Ok(Cascade { features, stages })
    }
}

fn cascade() -> &'static Cascade {
    static C: OnceLock<Cascade> = OnceLock::new();
    C.get_or_init(|| {
        Cascade::parse(std::str::from_utf8(CASCADE_XML).expect("cascade xml is utf-8"))
            .expect("bundled cascade parses")
    })
}

/// Bundled eye cascade (OpenCV `haarcascade_eye.xml`, BSD): stump-based
/// 20x20 frontal-eye detector, used to verify face candidates.
const EYE_XML: &[u8] = include_bytes!("../assets/haarcascade_eye.xml");

fn eye_cascade() -> &'static Cascade {
    static E: OnceLock<Cascade> = OnceLock::new();
    E.get_or_init(|| {
        Cascade::parse(std::str::from_utf8(EYE_XML).expect("eye cascade xml is utf-8"))
            .expect("bundled eye cascade parses")
    })
}

/// (features, stages, trees-per-stage) — diagnostic for parser checks.
pub fn cascade_stats() -> (usize, usize, Vec<usize>) {
    let c = cascade();
    (
        c.features.len(),
        c.stages.len(),
        c.stages.iter().map(|s| s.trees.len()).collect(),
    )
}

// ---------------------------------------------------------------- scaling

/// A feature pre-scaled to one detection scale: rects relative to the
/// window origin, weights normalized per OpenCV's icvCreateIntHaarClassifier.
struct ScaledFeature {
    rects: Vec<(i32, i32, i32, i32, f32)>,
}

fn scale_features(c: &Cascade, s: f32, inv_win_area: f32) -> Vec<ScaledFeature> {
    c.features
        .iter()
        .map(|feat| {
            let mut rects: Vec<(i32, i32, i32, i32, f32)> = feat
                .rects
                .iter()
                .map(|&(x, y, w, h, wt)| {
                    (
                        (x as f32 * s).round() as i32,
                        (y as f32 * s).round() as i32,
                        (w as f32 * s).round().max(1.0) as i32,
                        (h as f32 * s).round().max(1.0) as i32,
                        wt * inv_win_area,
                    )
                })
                .collect();
            // rect[0].weight = -sum0/area0 (OpenCV, unconditional).
            if rects.len() >= 2 {
                let area0 = (rects[0].2 * rects[0].3) as f32;
                let sum0: f32 = rects[1..].iter().map(|r| r.4 * (r.2 * r.3) as f32).sum();
                if area0 > 0.0 {
                    rects[0].4 = -sum0 / area0;
                }
            }
            ScaledFeature { rects }
        })
        .collect()
}

// ---------------------------------------------------------------- scanning

type SumImg = ImageBuffer<Luma<u32>, Vec<u32>>;

/// Rect sums over [x, x+w) x [y, y+h) from integral images of size (W+1, H+1).
/// The pairwise-positive ordering matters: `a - b - c + d` underflows (debug
/// panic, release wrap) when `c` exceeds the running difference.
#[inline]
fn rect_sum32(img: &SumImg, x: i32, y: i32, w: i32, h: i32) -> u32 {
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x + w) as usize, (y + h) as usize);
    let sw = img.width() as usize;
    let raw = img.as_raw();
    let a = raw[y1 * sw + x1] as u64;
    let b = raw[y0 * sw + x1] as u64;
    let c = raw[y1 * sw + x0] as u64;
    let d = raw[y0 * sw + x0] as u64;
    ((a + d) - (b + c)) as u32
}

#[inline]
fn rect_sum64(raw: &[u64], sw: usize, x: i32, y: i32, w: i32, h: i32) -> u64 {
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x + w) as usize, (y + h) as usize);
    let a = raw[y1 * sw + x1];
    let b = raw[y0 * sw + x1];
    let c = raw[y1 * sw + x0];
    let d = raw[y0 * sw + x0];
    (a + d) - (b + c)
}

/// Walk one weak-classifier tree at window origin (wx, wy).
#[inline]
fn eval_tree(tree: &Tree, sf: &[ScaledFeature], sum: &SumImg, wx: i32, wy: i32, vnf: f32) -> f32 {
    let mut idx = 0usize;
    loop {
        let n = &tree.nodes[idx];
        let mut val = 0.0f32;
        for &(rx, ry, rw, rh, w) in sf[n.feat].rects.iter() {
            val += rect_sum32(sum, wx + rx, wy + ry, rw, rh) as f32 * w;
        }
        let next = if val < n.thr * vnf { n.left } else { n.right };
        if next <= 0 {
            return tree.leaves[(-next) as usize];
        }
        idx = next as usize;
    }
}

/// Feature rects can reach one pixel past the scaled window (rounding +
/// the max(1) clamp), so integrals are built over a replicated border,
/// mirroring OpenCV's padded sum images.
const PAD: i32 = 2;

fn pad_gray(gray: &ImageBuffer<Luma<u8>, Vec<u8>>) -> ImageBuffer<Luma<u8>, Vec<u8>> {
    let (w, h) = (gray.width() as i32, gray.height() as i32);
    let (pw, ph) = ((w + 2 * PAD) as u32, (h + 2 * PAD) as u32);
    let mut out = ImageBuffer::new(pw, ph);
    for y in 0..ph {
        for x in 0..pw {
            let sx = (x as i32 - PAD).clamp(0, w - 1) as u32;
            let sy = (y as i32 - PAD).clamp(0, h - 1) as u32;
            out[(x, y)] = gray[(sx, sy)];
        }
    }
    out
}

/// Squared-sum integral image (W+1, H+1) as a flat u64 vec (u32 overflows
/// past ~4M bright pixels).
fn squared_integral(gray: &ImageBuffer<Luma<u8>, Vec<u8>>) -> Vec<u64> {
    let (w, h) = (gray.width() as usize, gray.height() as usize);
    let sw = w + 1;
    let mut acc = vec![0u64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0u64;
        for x in 0..w {
            let v = gray.as_raw()[y * w + x] as u64;
            row += v * v;
            // acc[y+1][x+1] = acc[y][x+1] + rowsum(row y, cols 0..=x)
            acc[(x + 1) + (y + 1) * sw] = row + acc[(x + 1) + y * sw];
        }
    }
    acc
}

/// Diagnostic: evaluate one specific window (input-image coordinates, no
/// downscaling) and return (stage_sum, stage_threshold) per stage.
pub fn probe_window(img: &image::DynamicImage, px0: i32, py0: i32, size: i32) -> Vec<(f32, f32)> {
    let c = cascade();
    let gray = pad_gray(&img.to_luma8());
    let sum = integral_image::<_, u32>(&gray);
    let sq = squared_integral(&gray);
    let sq_w = (gray.width() as i32 + 1) as usize;
    let (px, py) = (px0 + PAD, py0 + PAD);
    let s = size as f32 / BASE;
    let inv_win_area = 1.0 / (size * size) as f32;
    let sf = scale_features(c, s, inv_win_area);

    let win_sum = rect_sum32(&sum, px, py, size, size) as f64;
    let mean = win_sum * inv_win_area as f64;
    let sq_sum = rect_sum64(&sq, sq_w, px, py, size, size) as f64;
    let var = sq_sum * inv_win_area as f64 - mean * mean;
    let vnf = if var >= 0.0 { var.sqrt() as f32 } else { 1.0 };

    c.stages
        .iter()
        .map(|stage| {
            let mut stage_sum = 0.0f32;
            for tree in stage.trees.iter() {
                stage_sum += eval_tree(tree, &sf, &sum, px, py, vnf);
            }
            (stage_sum, stage.thr)
        })
        .collect()
}

/// Detect frontal faces directly on premultiplied RGBA8 bytes — the entry
/// point for callers that hold raw pixels, not `image` types. Faces are in
/// image pixel coordinates.
pub fn detect_faces_rgba(width: u32, height: u32, rgba: &[u8], max_dim: u32) -> Vec<Face> {
    detect_faces_rgba_with(width, height, rgba, max_dim, &Params::default())
}

/// RGBA8 bytes with explicit scan parameters.
pub fn detect_faces_rgba_with(
    width: u32,
    height: u32,
    rgba: &[u8],
    max_dim: u32,
    p: &Params,
) -> Vec<Face> {
    let Some(buf) = image::RgbaImage::from_raw(width, height, rgba.to_vec()) else {
        return Vec::new();
    };
    detect_faces_with(&image::DynamicImage::ImageRgba8(buf), max_dim, p)
}

/// Detect frontal faces directly on a tiny-skia pixmap (premultiplied
/// RGBA8) — the entry point for callers that hold pixmaps, not `image`
/// types. Faces are in pixmap pixel coordinates.
pub fn detect_faces_pixmap(pm: &sk::Pixmap, max_dim: u32) -> Vec<Face> {
    detect_faces_rgba(pm.width(), pm.height(), pm.data(), max_dim)
}

/// Detect frontal faces with the default scan parameters. Detection runs
/// at most `max_dim` on the long edge; returned faces are in the INPUT
/// image's coordinates.
pub fn detect_faces(img: &image::DynamicImage, max_dim: u32) -> Vec<Face> {
    detect_faces_with(img, max_dim, &Params::default())
}

/// Detect frontal faces with explicit scan parameters.
pub fn detect_faces_with(img: &image::DynamicImage, max_dim: u32, p: &Params) -> Vec<Face> {
    let (iw, ih) = img.dimensions();
    if iw < (BASE * 2.0) as u32 || ih < (BASE * 2.0) as u32 {
        return Vec::new();
    }

    // Downscale for speed; faces in memes are large.
    let down = (max_dim.max(64) as f32 / (iw.max(ih) as f32)).min(1.0);
    let full = img.to_luma8();
    let gray = if down < 1.0 {
        let w = ((iw as f32 * down).round() as u32).max((BASE * 2.0) as u32);
        let h = ((ih as f32 * down).round() as u32).max((BASE * 2.0) as u32);
        imageops::resize(&full, w, h, imageops::FilterType::Triangle)
    } else {
        full.clone()
    };
    let (fw, fh) = (gray.width() as i32, gray.height() as i32);
    let gray = pad_gray(&gray);
    let sum = integral_image::<_, u32>(&gray);
    let sq = squared_integral(&gray);
    let scan = Scan {
        sum: &sum,
        sq: &sq,
        sq_w: (gray.width() as i32 + 1) as usize,
        fw,
        fh,
    };

    let cands = scan.candidates(cascade(), (0, 0, fw, fh), BASE as i32, fw.min(fh), p.stride);
    let back = 1.0 / down;
    let mut faces: Vec<Face> = group(&cands, p.min_neighbors)
        .into_iter()
        .map(|(x, y, w, h, score)| Face {
            x: x * back,
            y: y * back,
            w: w * back,
            h: h * back,
            score,
        })
        .collect();

    if p.verify_eyes {
        let eyes = eye_cascade();
        // OpenCV's face+eye recipe verifies eyes in the ORIGINAL image,
        // cropped to the face rect. Verifying on the preview downscale
        // fails twice over: the eye cascade's features need detail the
        // downscale throws away, and the face boxes here are in original
        // pixels, so on a downscaled scan the ROI is off-scale (or empty).
        faces.retain(|f| {
            // Below ~4 eye windows the cascade can't resolve the eyes at
            // native resolution either: trust the face cascade alone.
            if f.w < EYE_VERIFY_MIN {
                return true;
            }
            let pad_px = (f.w * 0.1).max(4.0) as i32;
            let x0 = (f.x as i32 - pad_px).max(0);
            let y0 = (f.y as i32 - pad_px).max(0);
            let x1 = (f.x as i32 + f.w as i32 + pad_px).min(iw as i32);
            let y1 = (f.y as i32 + f.h as i32 + pad_px).min(ih as i32);
            let (cw, ch) = (x1 - x0, y1 - y0);
            if cw < (BASE * 2.0) as i32 || ch < (BASE * 2.0) as i32 {
                return true;
            }
            let crop = imageops::crop_imm(&full, x0 as u32, y0 as u32, cw as u32, ch as u32).to_image();
            let cp = pad_gray(&crop);
            let csum = integral_image::<_, u32>(&cp);
            let csq = squared_integral(&cp);
            let cscan = Scan {
                sum: &csum,
                sq: &csq,
                sq_w: (cp.width() as i32 + 1) as usize,
                fw: cw,
                fh: ch,
            };
            // Eyes live in the upper part of the face box.
            let roi = (0, 0, cw, (ch as f32 * 0.8) as i32);
            let lo = BASE as i32;
            let hi = (cw as f32 * 0.45).max(lo as f32 + 1.0) as i32;
            let stride = (cw as f32 / 64.0).clamp(4.0, 16.0) as i32;
            let ec = cscan.candidates(eyes, roi, lo, hi, stride);
            // min_neighbors 0: a lone passing window counts as a group —
            // the face path's neighbor merging is for dedup, the wrong
            // question here. Then: a frontal face shows TWO eyes, and
            // requiring both is what rejects badge/crest false positives
            // (one big eye-shaped blob is not a face). Small faces often
            // only resolve one eye, so there the bar stays at one.
            let groups = group(&ec, 0).len();
            let need = if f.w >= TWO_EYE_MIN { 2 } else { 1 };
            if std::env::var("CHONK_FACE_DEBUG").is_ok() {
                eprintln!(
                    "verify face x={} y={} w={} crop={cw}x{ch} eye_cands={} groups={groups} need={need}",
                    f.x as i32, f.y as i32, f.w as i32, ec.len()
                );
            }
            groups >= need
        });
    }

    faces.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    faces
}

/// Below this face width the eye cascade can't resolve the eyes (its
/// window is 20px), so eye verification is skipped.
const EYE_VERIFY_MIN: f32 = 80.0;

/// At or above this face width (image px) a face must show TWO eye
/// groups; below it, one is enough (turned/small faces resolve one eye).
const TWO_EYE_MIN: f32 = 150.0;

/// Diagnostic: run the EYE cascade over `roi` (image coords) and return
/// grouped candidates as (x, y, size, score). Used to tune the
/// verification scan; not part of the detection API.
pub fn eye_candidates(
    img: &image::DynamicImage,
    roi: (i32, i32, i32, i32),
    min_size: i32,
    max_size: i32,
    stride: i32,
) -> Vec<(i32, i32, i32, f32)> {
    let gray = pad_gray(&img.to_luma8());
    let sum = integral_image::<_, u32>(&gray);
    let sq = squared_integral(&gray);
    let sq_w = (gray.width() as i32 + 1) as usize;
    let (fw, fh) = (img.width() as i32, img.height() as i32);
    let scan = Scan {
        sum: &sum,
        sq: &sq,
        sq_w,
        fw,
        fh,
    };
    let cands = scan.candidates(eye_cascade(), roi, min_size, max_size, stride);
    group(&cands, 1)
        .into_iter()
        .map(|(x, y, w, _n, score)| (x as i32, y as i32, w as i32, score))
        .collect()
}

/// The integral images over the padded grayscale: the shared substrate
/// every cascade scan reads.
struct Scan<'a> {
    sum: &'a SumImg,
    sq: &'a [u64],
    sq_w: usize,
    fw: i32,
    fh: i32,
}

impl Scan<'_> {
    /// Scan `c` over `roi` (unpadded image coordinates) with window sizes
    /// from `min_size` up to `max_size`. Returns (x, y, size, score)
    /// candidate windows.
    fn candidates(
        &self,
        c: &Cascade,
        roi: (i32, i32, i32, i32),
        min_size: i32,
        max_size: i32,
        stride: i32,
    ) -> Vec<(i32, i32, i32, f32)> {
        let (rx0, ry0, rx1, ry1) = roi;
        let stride = stride.max(1);
        let cap = max_size.min(self.fw).min(self.fh);
        let mut out = Vec::new();
        let mut s = (min_size as f32 / BASE).max(1.0);
        while BASE * s <= cap as f32 {
            let ww = (BASE * s).round() as i32;
            if ww > (rx1 - rx0).min(ry1 - ry0) {
                break;
            }
            let inv_win_area = 1.0 / (ww * ww) as f32;
            let sf = scale_features(c, s, inv_win_area);

            let mut y = ry0;
            while y + ww <= ry1 {
                let mut x = rx0;
                while x + ww <= rx1 {
                    // Padded-integral coordinates.
                    let (px, py) = (x + PAD, y + PAD);
                    // Per-window variance normalization (OpenCV haar.cpp).
                    let win_sum = rect_sum32(self.sum, px, py, ww, ww) as f64;
                    let mean = win_sum * inv_win_area as f64;
                    let sq_sum = rect_sum64(self.sq, self.sq_w, px, py, ww, ww) as f64;
                    let var = sq_sum * inv_win_area as f64 - mean * mean;
                    let vnf = if var >= 0.0 { var.sqrt() as f32 } else { 1.0 };

                    let mut score = 0.0f32;
                    let mut pass = true;
                    for stage in c.stages.iter() {
                        let mut stage_sum = 0.0f32;
                        for tree in stage.trees.iter() {
                            stage_sum += eval_tree(tree, &sf, self.sum, px, py, vnf);
                        }
                        score = stage_sum;
                        if stage_sum < stage.thr {
                            pass = false;
                            break;
                        }
                    }
                    if pass {
                        out.push((x, y, ww, score));
                    }
                    x += stride;
                }
                y += stride;
            }
            s *= SCALE_FACTOR;
        }
        out
    }
}

/// OpenCV-style candidate grouping (groupRects3): overlapping windows
/// union into one detection, and groups of `min_neighbors` or fewer
/// members are rejected. This is what kills single-window false
/// positives. Returns (x, y, w, h, score) averaged over the group.
fn group(cands: &[(i32, i32, i32, f32)], min_neighbors: i32) -> Vec<(f32, f32, f32, f32, f32)> {
    const EPS: f32 = 0.3;
    let n = cands.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut Vec<usize>, i: usize) -> usize {
        if p[i] == i {
            return i;
        }
        let pi = p[i];
        let r = find(p, pi);
        p[i] = r;
        r
    }
    for i in 0..n {
        for j in i + 1..n {
            let (a, b) = (cands[i], cands[j]);
            let x1 = a.0.max(b.0);
            let y1 = a.1.max(b.1);
            let x2 = (a.0 + a.2).min(b.0 + b.2);
            let y2 = (a.1 + a.2).min(b.1 + b.2);
            let inter = (x2 - x1).max(0) * (y2 - y1).max(0);
            let smaller = (a.2 * a.2).min(b.2 * b.2) as f32;
            if inter as f32 >= EPS * smaller {
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                parent[ri] = rj;
            }
        }
    }
    let mut groups: std::collections::HashMap<usize, Vec<usize>> = std::collections::HashMap::new();
    for i in 0..n {
        groups.entry(find(&mut parent, i)).or_default().push(i);
    }
    groups
        .values()
        .filter(|g| g.len() > min_neighbors as usize)
        .map(|g| {
            let k = g.len() as f32;
            let (mut x, mut y, mut sz, mut score) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for &i in g {
                x += cands[i].0 as f32;
                y += cands[i].1 as f32;
                sz += cands[i].2 as f32;
                score += cands[i].3;
            }
            (x / k, y / k, sz / k, sz / k, score / k)
        })
        .collect()
}
