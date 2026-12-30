//! Local colour key for flat backgrounds. Preserve the original blob, transform and filters.
use figcraft_color::{ImageFilters, PaintKind};
use figcraft_doc::ExportFormat;
use figcraft_render::{Pixmap, images};
use serde_json::{Value, json};
use std::collections::BTreeMap;

use crate::params::{opt_index, req_targets};
use crate::{Result, Session, bad};

const CMD: &str = "image.removeBackground";

pub(super) fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    process(s, p, false)
}

pub(super) fn fringe(s: &mut Session, p: &Value) -> Result<Value> {
    process(s, p, true)
}

fn process(s: &mut Session, p: &Value, fringe: bool) -> Result<Value> {
    let ids = req_targets(CMD, s, p)?;
    let index = opt_index(CMD, p, "index")?;
    let tolerance = match p.get("tolerance") {
        None => 0.08,
        Some(v) => v.as_f64().filter(|n| (0.0..=1.0).contains(n)).ok_or_else(|| bad(CMD, "tolerance must be between 0 and 1"))?,
    };
    let holes = match p.get("holes") {
        None => true,
        Some(v) => v.as_bool().ok_or_else(|| bad(CMD, "holes must be true or false"))?,
    };
    let doc = s.doc()?;
    // Validate and encode the whole selection before mutating any fill. Shared images only need one pass.
    let mut batches = BTreeMap::new();
    for id in ids {
        let node = doc.get(id)?;
        let slot = index.or_else(|| super::top_image_fill(node)).ok_or_else(|| bad(CMD, "Select a layer with an image fill"))?;
        let Some(PaintKind::Image(image)) = crate::cmd::lists::character_fills(node).and_then(|fills| fills.get(slot).map(|f| f.kind.clone())) else {
            return Err(bad(CMD, "Expected an image fill"));
        };
        let group = batches.entry(image.image.clone());
        let batch = match group {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let key = &image.image;
                let data = doc.images.get(key);
                if images::is_video(key, data) || images::animation(key, data, &ImageFilters::NONE, doc.color_profile).is_some() {
                    return Err(bad(CMD, "Select a still image"));
                }
                let input = images::get(key, data, &ImageFilters::NONE, doc.color_profile).ok_or_else(|| bad(CMD, "Cannot read image"))?;
                if data.is_some_and(|d| (d.width, d.height) != (input.width(), input.height())) {
                    return Err(bad(CMD, "Cannot process this image at its original resolution"));
                }
                let output = if fringe {
                    defringe(&input).ok_or_else(|| bad("image.removeWhiteFringe", "No white fringe found on transparent edges"))?
                } else {
                    clear(&input, (tolerance * 255.0).round() as u8, holes).map_err(|err| bad(CMD, err))?
                };
                let png = figcraft_render::encode_export(&output, ExportFormat::Png, doc.color_profile).map_err(|err| bad(CMD, err))?;
                e.insert((png, Vec::new()))
            }
        };
        batch.1.push((id, slot));
    }
    let doc = s.doc_mut()?;
    let mut changed = 0;
    for (bytes, layers) in batches.into_values() {
        let (key, _, _) = crate::cmd::create::add_readable_image(doc, bytes).map_err(|err| bad(CMD, err))?;
        for (id, slot) in layers {
            let node = doc.get_mut(id)?;
            crate::cmd::lists::take_character_fills(node);
            super::put_image(doc, &[id], false, Some(slot), &key)?;
            changed += 1;
        }
    }
    Ok(json!({"changed":changed}))
}

fn contrast(pixel: &[u8], matte: [u8; 3]) -> u8 {
    pixel[0].abs_diff(matte[0]).max(pixel[1].abs_diff(matte[1])).max(pixel[2].abs_diff(matte[2]))
}

// Estimate matte coverage along the inward normal. Never key white across the whole image.
fn defringe(src: &Pixmap) -> Option<Pixmap> {
    let (w, h) = (src.width() as i32, src.height() as i32);
    if i64::from(w) * i64::from(h) > 40_000_000 { return None; }
    let pixel = |x: i32, y: i32| {
        let i = ((y * w + x) * 4) as usize;
        &src.data()[i..i + 4]
    };
    let mut out = src.clone();
    let mut changed = false;
    for y in 1..h-1 {
        for x in 1..w-1 {
            let p = pixel(x,y);
            let a = f32::from(p[3]);
            if a == 0. || p[..3].iter().any(|&v| f32::from(v) < a * 0.10) { continue; }
            for (dx,dy) in [(0,1),(1,0),(0,-1),(-1,0),(1,1),(-1,-1),(1,-1),(-1,1)] {
                if pixel(x-dx,y-dy)[3] > 8 { continue; }
                let q = pixel(x+dx,y+dy);
                if q[3] < 250 { continue; }
                let base = |i:usize| f32::from(q[i])/f32::from(q[3]);
                let coverage = (0..3).filter(|&i| base(i)<0.85)
                    .map(|i| (1.-f32::from(p[i])/a)/(1.-base(i))).fold(0f32, f32::max);
                if coverage > 0.88 || (0..3).all(|i| base(i)>0.78)
                    || (0..3).any(|i| (1.-(1.-base(i))*coverage-f32::from(p[i])/a).abs()>0.09) { continue; }
                let start = ((y*w+x)*4) as usize;
                let dst = &mut out.data_mut()[start..start+4];
                let alpha = if p[3]==255 { a*coverage } else { a };
                for i in 0..3 { dst[i]=(base(i)*alpha).round() as u8; }
                dst[3]=alpha.round() as u8;
                changed = true;
                break;
            }
        }
    }
    changed.then_some(out)
}

fn clear(src: &Pixmap, limit: u8, holes: bool) -> std::result::Result<Pixmap, &'static str> {
    let (w, h) = (src.width() as usize, src.height() as usize);
    let count = w * h;
    if w < 3 || h < 3 || count > 40_000_000 {
        return Err("Use an image at least 3 × 3 and at most 40 megapixels");
    }
    let pixel = |i: usize| &src.data()[4 * i..4 * i + 4];
    let border = (0..w).chain(count - w..count).chain((1..h - 1).flat_map(|y| [y * w, y * w + w - 1]));
    // Ignore clipped corners. Existing alpha is never increased or used as a matte sample.
    let mut hist = [[0usize; 256]; 3];
    let mut samples = 0;
    for i in border.clone().filter(|&i| pixel(i)[3] == 255) {
        for c in 0..3 {
            hist[c][pixel(i)[c] as usize] += 1;
        }
        samples += 1;
    }
    if samples < w + h - 2 {
        return Err("The image already has transparent edges");
    }
    let matte = hist.map(|bins| {
        let mut n = 0;
        bins.iter()
            .position(|v| {
                n += *v;
                n > samples / 2
            })
            .unwrap_or(0) as u8
    });
    let near = |i: usize, t: u8| pixel(i)[3] == 255 && contrast(pixel(i), matte) <= t;
    if border.clone().filter(|&i| near(i, limit.clamp(4, 36))).count() * 5 < samples * 4 {
        return Err("No uniform background detected around the image");
    }
    let neighbors = |i: usize| {
        [
            if i % w == 0 { i } else { i - 1 },
            if i % w == w - 1 { i } else { i + 1 },
            i.checked_sub(w).unwrap_or(i),
            if i + w >= count { i } else { i + w },
        ]
    };
    let mut erase = vec![false; count];
    if holes {
        for (i, flag) in erase.iter_mut().enumerate() {
            *flag = near(i, limit);
        }
    } else {
        let mut stack = Vec::new();
        for seed in border {
            if erase[seed] || !near(seed, limit) {
                continue;
            }
            erase[seed] = true;
            stack.push(seed as u32);
            while let Some(next) = stack.pop() {
                for i in neighbors(next as usize) {
                    if !erase[i] && near(i, limit) {
                        erase[i] = true;
                        stack.push(i as u32);
                    }
                }
            }
        }
    }
    if !erase.iter().any(|e| *e) || !erase.iter().enumerate().any(|(i, e)| !*e && pixel(i)[3] > 0) {
        return Err("No distinct foreground found. Try a lower tolerance");
    }
    let mut out = src.clone();
    for (i, dst) in out.data_mut().chunks_exact_mut(4).enumerate() {
        if erase[i] {
            dst.fill(0);
            continue;
        }
        if dst[3] != 255 || !neighbors(i).iter().any(|&j| erase[j]) {
            continue;
        }
        // Unmix antialiasing only when an adjacent solid colour explains all three channels.
        let strength = contrast(dst, matte);
        let mut best = 255u8;
        for j in neighbors(i) {
            let ink = pixel(j);
            let span = contrast(ink, matte);
            if ink[3] != 255 || span <= strength.saturating_add(5) {
                continue;
            }
            let alpha = f32::from(strength) / f32::from(span);
            if (0..3).all(|c| {
                let prediction = f32::from(ink[c]) * alpha + f32::from(matte[c]) * (1. - alpha);
                (prediction - f32::from(dst[c])).abs() <= 4.
            }) {
                best = best.min((255. * alpha).round() as u8);
            }
        }
        if best < 255 {
            for c in 0..3 {
                let remnant = (u16::from(matte[c]) * u16::from(255 - best) + 127) / 255;
                dst[c] = dst[c].saturating_sub(remnant as u8).min(best);
            }
            dst[3] = best;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn swatch() -> Pixmap {
        let mut pix = Pixmap::new(9, 9).unwrap();
        pix.data_mut().fill(255);
        for i in 0..81 {
            let x = i % 9;
            let y = i / 9;
            if (2..7).contains(&x) && (2..7).contains(&y) && i != 40 {
                pix.data_mut()[4 * i..4 * i + 3].fill(0);
            }
        }
        pix.data_mut()[4 * 13..4 * 14].copy_from_slice(&[128, 128, 128, 255]);
        pix.data_mut()[4 * 10..4 * 11].copy_from_slice(&[51, 0, 0, 51]);
        pix
    }

    #[test]
    fn preserves_original_alpha_and_unmixes_the_border_without_a_white_halo() {
        let input = swatch();
        let cut = clear(&input, 12, true).unwrap();
        assert_eq!(&cut.data()[40..44], &[51, 0, 0, 51]);
        assert_eq!(&cut.data()[52..56], &[0, 0, 0, 127]);
        assert_eq!(cut.data()[163], 0);
        assert_eq!(clear(&input, 12, false).unwrap().data()[163], 255);
        assert_eq!(cut.data()[3], 0);
    }

    #[test]
    fn refuses_empty_and_multicoloured_edges() {
        let mut pix = swatch();
        pix.data_mut().fill(255);
        assert!(clear(&pix, 16, true).is_err());
        for pixel in pix.data_mut()[..4 * 36].chunks_exact_mut(4) {
            pixel[0] = 0;
        }
        assert!(clear(&pix, 16, true).is_err());
    }

    #[test]
    fn replacing_a_fill_is_one_undo_step_and_keeps_the_original_available() {
        let mut session = Session::new();
        let data = base64::engine::general_purpose::STANDARD.encode(figcraft_render::encode_png(&swatch()).unwrap());
        let id = session.execute("file.import", &json!({"data":data,"name":"badge.png"})).unwrap()["id"].clone();
        let get = |s: &mut Session| s.execute("image.data", &json!({"ids":[id]})).unwrap()["image"].clone();
        let original = get(&mut session);
        assert!(session.execute(CMD, &json!({"ids":[id],"tolerance":2})).is_err());
        assert_eq!(get(&mut session), original);
        session.execute(CMD, &json!({"ids":[id]})).unwrap();
        assert_ne!(get(&mut session), original);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(get(&mut session), original);
    }
}
