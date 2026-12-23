use image::RgbaImage;
use std::collections::VecDeque;

// Chamfer-like distance in image pixels to the nearest sample of the other class.
pub fn distance(mask: &[bool], w: usize, inside: bool) -> Vec<i32> {
    let h = mask.len() / w;
    let mut d: Vec<_> = mask.iter().map(|&m| if m == inside { 100000 } else { 0 }).collect();
    for i in 0..d.len() {
        if i % w > 0 {
            d[i] = d[i].min(d[i - 1] + 3)
        }
        if i >= w {
            d[i] = d[i].min(d[i - w] + 3);
            if i % w > 0 {
                d[i] = d[i].min(d[i - w - 1] + 4)
            }
            if i % w + 1 < w {
                d[i] = d[i].min(d[i - w + 1] + 4)
            }
        }
    }
    for i in (0..d.len()).rev() {
        if i % w + 1 < w {
            d[i] = d[i].min(d[i + 1] + 3)
        }
        if i / w + 1 < h {
            d[i] = d[i].min(d[i + w] + 3);
            if i % w > 0 {
                d[i] = d[i].min(d[i + w - 1] + 4)
            }
            if i % w + 1 < w {
                d[i] = d[i].min(d[i + w + 1] + 4)
            }
        }
    }
    d
}

pub fn weights(mask: &[bool], w: usize, edge: f32, deep: f32, strict: bool, band: f32) -> Vec<u8> {
    let inside = distance(mask, w, true);
    let outside = distance(mask, w, false);
    let radius = band * edge / 100.;
    let inward = deep * (*inside.iter().max().unwrap_or(&0)).min(3000) as f32 / 600.;
    (0..mask.len())
        .map(|i| {
            if !mask[i] && strict {
                return 0;
            }
            let depth = (inside[i] - outside[i]) as f32 / 3.;
            let shift = if strict { 0. } else { radius * 1.8 };
            let u = ((depth + shift) / (radius + inward).max(1.)).clamp(0., 1.);
            (255. * u * u * (3. - 2. * u)).round() as u8
        })
        .collect()
}

// Fill from the boundary. Compare the known pixels surrounding each hole
// against patches in the original, never sampling from the object being removed.
pub fn heal(src: &RgbaImage, mask: &[bool]) -> Result<RgbaImage, String> {
    let (w, h) = (src.width() as usize, src.height() as usize);
    let d = distance(mask, w, true);
    let mut out = src.clone();
    let mut known: Vec<_> = mask.iter().map(|b| !*b).collect();
    let mut queue: VecDeque<usize> = (0..mask.len()).filter(|&i| d[i] == 3).collect();
    if queue.is_empty() {
        return Err("请留出可供取样的背景".into());
    }
    let mut offsets = vec![0isize; mask.len()];
    let mut seed = 14879u32;
    let count = mask.iter().filter(|v| **v).count();
    let radius = if count > 50000 { 4 } else { 2 };
    let valid = |x: i32, y: i32| x >= 0 && y >= 0 && x < w as i32 && y < h as i32;
    while let Some(i) = queue.pop_front() {
        if known[i] {
            continue;
        }
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        let mut best = f64::MAX;
        let mut from = None;
        let mut score = |j: usize| {
            if j >= mask.len() || mask[j] || src.as_raw()[4 * j + 3] < 10 {
                return;
            }
            let (a, b) = ((j % w) as i32, (j / w) as i32);
            let mut loss = 0i32;
            let mut n = 0;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    if !valid(x + dx, y + dy) || !valid(a + dx, b + dy) {
                        continue;
                    }
                    let t = (y + dy) as usize * w + (x + dx) as usize;
                    if !known[t] {
                        continue;
                    }
                    let s = (b + dy) as usize * w + (a + dx) as usize;
                    if mask[s] {
                        loss += 100;
                        continue;
                    }
                    for c in 0..3 {
                        loss += out.as_raw()[4 * t + c].abs_diff(src.as_raw()[4 * s + c]) as i32;
                    }
                    n += 1;
                }
            }
            let value = loss as f64 / n.max(1) as f64 + 0.015 * ((a - x).abs() + (b - y).abs()) as f64 + if n == 0 { 500. } else { 0. };
            if value < best {
                best = value;
                from = Some(j);
            }
        };
        for (dx, dy) in [(1, 0), (-1, 0), (0, -1), (0, 1)] {
            if valid(x + dx, y + dy) {
                let t = (y + dy) as usize * w + (x + dx) as usize;
                if known[t] {
                    score((t as isize + offsets[t]) as usize);
                    score((i as isize + offsets[t]) as usize);
                }
            }
        }
        for k in 0..24 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let r = 6 + (d[i] / 3) * 2 + (k / 6) * 8;
            let a = x + (seed & 65535) as i32 % (2 * r + 1) - r;
            let b = y + (seed >> 16) as i32 % (2 * r + 1) - r;
            if valid(a, b) {
                score(b as usize * w + a as usize)
            }
        }
        let Some(j) = from else { continue };
        let (a, b) = ((j % w) as i32, (j / w) as i32);
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if !valid(x + dx, y + dy) || !valid(a + dx, b + dy) {
                    continue;
                }
                let t = (y + dy) as usize * w + (x + dx) as usize;
                let s = (b + dy) as usize * w + (a + dx) as usize;
                if known[t] || mask[s] || src.as_raw()[4 * s + 3] < 10 {
                    continue;
                }
                out.as_mut()[4 * t..4 * t + 3].copy_from_slice(&src.as_raw()[4 * s..4 * s + 3]);
                known[t] = true;
                offsets[t] = s as isize - t as isize;
                for (xx, yy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    if valid(x + dx + xx, y + dy + yy) {
                        let next = (y + dy + yy) as usize * w + (x + dx + xx) as usize;
                        if !known[next] {
                            queue.push_back(next)
                        }
                    }
                }
            }
        }
    }
    if known.iter().enumerate().any(|(i, k)| !*k && src.as_raw()[4 * i + 3] > 0) {
        return Err("背景样本不足，试试缩小选区".into());
    }
    Ok(out)
}

// Fit small translations and scale drift on unchanged pixels; ignore weak matches.
pub fn align(src: &RgbaImage, raw: &RgbaImage, dist: &[i32], band: i32) -> RgbaImage {
    let (w, h) = src.dimensions();
    let placed = image::imageops::resize(raw, w, h, image::imageops::FilterType::Triangle);
    let step = (w.max(h) / 96).max(1) as usize;
    let samples: Vec<_> = (0..h)
        .step_by(step)
        .flat_map(|y| (0..w).step_by(step).map(move |x| (x, y)))
        .filter(|&(x, y)| dist[(x + y * w) as usize] > band * 9 && src[(x, y)][3] > 220)
        .collect();
    let map = |x: u32, y: u32, (dx, dy, k): (i32, i32, i32)| {
        let u = x as i32 + dx + ((x as i32 - w as i32 / 2) * k) / 100;
        let v = y as i32 + dy + ((y as i32 - h as i32 / 2) * k) / 100;
        (u as u32, v as u32)
    };
    let mut best = (0, 0, 0);
    if samples.len() >= 48 {
        let loss = |params| {
            samples
                .iter()
                .map(|&(x, y)| {
                    let (u, v) = map(x, y, params);
                    if u >= w || v >= h {
                        return 48;
                    }
                    (0..3).map(|c| src[(x, y)][c].abs_diff(placed[(u, v)][c]) as u32).sum::<u32>().min(120)
                })
                .sum::<u32>()
        };
        let start = loss(best);
        let mut score = start;
        for k in [0, -2, 2, -1, 1] {
            for dy in -5..=5 {
                for dx in -5..=5 {
                    let l = loss((dx, dy, k));
                    if l < score {
                        score = l;
                        best = (dx, dy, k)
                    }
                }
            }
        }
        if score * 10 >= start * 9 {
            best = (0, 0, 0)
        }
    }
    let mut delta = [0i64; 3];
    let mut n = 0;
    let mut aligned = src.clone();
    for (x, y, p) in aligned.enumerate_pixels_mut() {
        let (u, v) = map(x, y, best);
        if u >= w || v >= h {
            continue;
        }
        let q = placed[(u, v)];
        if q[3] == 0 {
            continue;
        }
        let d = dist[(x + y * w) as usize];
        if p[3] > 220 && d > 9 * band && d <= 9 * band + 3 * band.max(8) {
            for c in 0..3 {
                delta[c] += p[c] as i64 - q[c] as i64;
            }
            n += 1;
        }
        p.0[..3].copy_from_slice(&q.0[..3]);
    }
    if n > 32 {
        for p in aligned.pixels_mut() {
            for c in 0..3 {
                p[c] = (p[c] as i64 + (delta[c] / n).clamp(-32, 32)).clamp(0, 255) as u8;
            }
        }
    }
    aligned
}
