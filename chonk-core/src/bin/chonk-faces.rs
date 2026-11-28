//! chonk-faces: run the face cascade over an image, print detections,
//! optionally draw boxes. Diagnostic for tuning the detector.
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let draw = args.iter().any(|a| a == "--draw");
    let max_dim = args
        .iter()
        .find_map(|a| a.strip_prefix("--dim="))
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(640);
    let path = match args.iter().find(|a| !a.starts_with("--")) {
        Some(p) => p.clone(),
        None => {
            eprintln!("usage: chonk-faces <image> [--dim=N] [--stride=N] [--minn=N] [--draw]");
            return ExitCode::FAILURE;
        }
    };
    let img = match image::open(std::path::Path::new(&path)) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("load failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let t0 = std::time::Instant::now();
    if args.iter().any(|a| a == "--stats") {
        let (nf, ns, trees) = chonk_core::face::cascade_stats();
        println!("cascade: {nf} features, {ns} stages, trees/stage = {trees:?}");
        return ExitCode::SUCCESS;
    }
    if let Some(spec) = args.iter().find_map(|a| a.strip_prefix("--eyes=")) {
        // Eye-cascade diagnostic: --eyes=x,y,w,h[,maxsize[,stride]]
        let nums: Vec<i32> = spec
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        if nums.len() < 4 {
            eprintln!("--eyes=x,y,w,h[,maxsize[,stride]]");
            return ExitCode::FAILURE;
        }
        let maxsize = nums.get(4).copied().unwrap_or(200);
        let stride = nums.get(5).copied().unwrap_or(4);
        let hits = chonk_core::face::eye_candidates(
            &img,
            (nums[0], nums[1], nums[2], nums[3]),
            20,
            maxsize,
            stride,
        );
        println!("{} eye candidate(s)", hits.len());
        for (x, y, w, s) in hits.iter().take(20) {
            println!("  x={x} y={y} w={w} score={s:.2}");
        }
        return ExitCode::SUCCESS;
    }
    if let Some(spec) = args.iter().find_map(|a| a.strip_prefix("--probe=")) {
        let nums: Vec<i32> = spec
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        if nums.len() != 3 {
            eprintln!("--probe=x,y,size");
            return ExitCode::FAILURE;
        }
        for (i, (sum, thr)) in chonk_core::face::probe_window(&img, nums[0], nums[1], nums[2])
            .iter()
            .enumerate()
        {
            println!(
                "stage {:2}: sum {sum:9.4}  thr {thr:9.4}  {}",
                i + 1,
                if sum >= thr { "PASS" } else { "fail" }
            );
        }
        return ExitCode::SUCCESS;
    }
    let mut params = chonk_core::face::Params::default();
    if let Some(v) = args
        .iter()
        .find_map(|a| a.strip_prefix("--stride="))
        .and_then(|v| v.parse::<i32>().ok())
    {
        params.stride = v;
    }
    if let Some(v) = args
        .iter()
        .find_map(|a| a.strip_prefix("--minn="))
        .and_then(|v| v.parse::<i32>().ok())
    {
        params.min_neighbors = v;
    }
    if args.iter().any(|a| a == "--no-eyes") {
        params.verify_eyes = false;
    }
    let faces = chonk_core::face::detect_faces_with(&img, max_dim, &params);
    let ms = t0.elapsed().as_millis();
    println!("{} face(s) in {ms} ms (dim={max_dim})", faces.len());
    for f in &faces {
        println!(
            "  x={:.0} y={:.0} w={:.0} h={:.0} score={:.2}",
            f.x, f.y, f.w, f.h, f.score
        );
    }
    if draw {
        let mut rgb = img.to_rgba8();
        for f in &faces {
            let (x0, y0) = (f.x as u32, f.y as u32);
            let (x1, y1) = ((f.x + f.w) as u32, (f.y + f.h) as u32);
            for x in x0..x1.min(rgb.width()) {
                for y in [y0, y1.saturating_sub(1)] {
                    if y < rgb.height() {
                        rgb[(x, y)] = image::Rgba([255, 0, 0, 255]);
                    }
                }
            }
            for y in y0..y1.min(rgb.height()) {
                for x in [x0, x1.saturating_sub(1)] {
                    if x < rgb.width() {
                        rgb[(x, y)] = image::Rgba([255, 0, 0, 255]);
                    }
                }
            }
        }
        let out = format!("{path}-faces.png");
        if let Err(e) = rgb.save(&out) {
            eprintln!("save failed: {e}");
            return ExitCode::FAILURE;
        }
        println!("wrote {out}");
    }
    ExitCode::SUCCESS
}
