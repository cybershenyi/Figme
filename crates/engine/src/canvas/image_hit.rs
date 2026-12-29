//! Exact alpha for paint and deep picks, plus a screen-space fallback for ordinary picks.

use figcraft_color::{ImageFilters, ImagePaint, ImageScaleMode};
use figcraft_doc::{Document, Node};
use figcraft_geom::Point;

/// Whether `paint` of `n` has a pixel with some alpha at local point `lp`; `None` when the image can't be decoded or its transform can't be inverted.
pub fn coverage(doc: &Document, paint: &ImagePaint, n: &Node, lp: Point) -> Option<bool> {
    sample(doc, paint, n, lp, None)
}

pub(super) fn sample(doc: &Document, paint: &ImagePaint, n: &Node, lp: Point, radius: Option<f64>) -> Option<bool> {
    // Adjustments leave alpha as it is: the unadjusted image, decoded once, answers for every
    // setting of them (asking with the paint's own decoded the image again for each).
    let pm = figcraft_render::images::get(&paint.image, doc.images.get(&paint.image), &ImageFilters::default(), doc.color_profile)?;
    let (iw, ih) = (f64::from(pm.width()), f64::from(pm.height()));
    let inv = figcraft_render::paint::image_transform(paint, iw, ih, n.width, n.height).invert()?;
    let (x, y) = (lp.x as f32, lp.y as f32);
    let (mut u, mut v) = (inv.sx * x + inv.kx * y + inv.tx, inv.ky * x + inv.sy * y + inv.ty);
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    if paint.scale_mode == ImageScaleMode::Tile {
        (u, v) = (u.rem_euclid(w), v.rem_euclid(h));
    }
    let ink = |u: f32, v: f32| (0.0..w).contains(&u) && (0.0..h).contains(&v) && pm.pixel(u as u32, v as u32).is_some_and(|c| c.alpha() > 0);
    if ink(u, v) {
        return Some(true);
    }
    let Some(radius) = radius else { return Some(false) };
    if !(0.0..w).contains(&u) || !(0.0..h).contains(&v) || paint.scale_mode == ImageScaleMode::Tile {
        return Some(false);
    }
    // Probe a disk in screen coordinates, including rotated and scaled layers.
    let world = doc.world_transform(n.id);
    if world.determinant().abs() < 1e-9 {
        return Some(false);
    }
    let back = world.inverse();
    let center = world * lp;
    for i in -3..=3 {
        for j in -3..=3 {
            if i * i + j * j > 9 || (i == 0 && j == 0) {
                continue;
            }
            let q = back * (center + figcraft_geom::Vec2::new(i as f64, j as f64) * (radius / 3.));
            if !(0.0..n.width).contains(&q.x) || !(0.0..n.height).contains(&q.y) {
                continue;
            }
            let (x, y) = (q.x as f32, q.y as f32);
            if ink(inv.sx * x + inv.kx * y + inv.tx, inv.ky * x + inv.sy * y + inv.ty) {
                return Some(true);
            }
        }
    }
    // Bounded probes on opposite sides approximate hollow silhouettes without
    // flooding a large bitmap on every pointer move. Ignore pixels cropped out.
    let ray = |dx: f32, dy: f32, length: f32| {
        let steps = (length.ceil() as usize).clamp(1, 512);
        (1..=steps).any(|i| {
            let distance = if length <= 512. { i as f32 } else { i as f32 * length / steps as f32 };
            let (du, dv) = (dx * distance, dy * distance);
            if !ink(u + du, v + dv) {
                return false;
            }
            let Some(fwd) = inv.invert() else {
                return false;
            };
            (0.0..n.width as f32).contains(&(x + fwd.sx * du + fwd.kx * dv)) && (0.0..n.height as f32).contains(&(y + fwd.ky * du + fwd.sy * dv))
        })
    };
    Some(ray(-1., 0., u) && ray(1., 0., w - u) && ray(0., -1., v) && ray(0., 1., h - v))
}
