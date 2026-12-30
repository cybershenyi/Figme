//! Smooth an existing network without changing point indices, junctions or region loops.
use figcraft_doc::{HandleMirroring, VectorNetwork};
use figcraft_geom::kurbo::ParamCurve;
use figcraft_geom::{Point, Vec2};

/// A swept disk avoids gaps when the pointer moves quickly.
pub(super) fn stroke(net: &mut VectorNetwork, a: Point, b: Point, radius: f64) -> bool {
    let motion = b - a;
    let weight = |q: Point| {
        let t = ((q - a).dot(motion) / motion.hypot2().max(1e-12)).clamp(0., 1.);
        let d = (q - a.lerp(b, t)).hypot() / radius;
        (1. - d * d).max(0.).powi(2)
    };
    let mut adj = vec![[None; 2]; net.vertices.len()];
    let mut degree = vec![0u8; net.vertices.len()];
    for (i, s) in net.segments.iter().enumerate() {
        for (v, other, start) in [(s.a, s.b, true), (s.b, s.a, false)] {
            if v >= degree.len() || other >= degree.len() {
                return false;
            }
            if degree[v] < 2 {
                adj[v][degree[v] as usize] = Some((other, i, start));
            }
            degree[v] = degree[v].saturating_add(1);
        }
    }
    let points: Vec<_> = net.vertices.iter().map(|v| v.point()).collect();
    let mut changed = false;
    // On a long cubic with neither knot in the brush, relax the bend by reducing
    // handle lengths. Keep endpoint tangents, and leave straight lines alone.
    for i in 0..net.segments.len() {
        let Some(c) = net.cubic(i) else { continue };
        if net.segments[i].is_straight() || weight(c.p0) > 0. || weight(c.p3) > 0. {
            continue;
        }
        let chord = c.p3 - c.p0;
        let length = chord.hypot();
        if length < 1e-6 || (c.p1 - c.p0).cross(chord).abs() + (c.p2 - c.p3).cross(chord).abs() < 1e-6 {
            continue;
        }
        let n = (length / radius * 2.).clamp(4., 48.) as usize;
        let hit = (1..n).map(|k| weight(c.eval(k as f64 / n as f64))).fold(0., f64::max);
        if hit < 1e-4 {
            continue;
        }
        let shrink = 1. - hit * 0.14 * (radius / length).min(1.);
        let s = &mut net.segments[i];
        for h in [&mut s.ta, &mut s.tb] {
            h.0 *= shrink;
            h.1 *= shrink;
        }
        changed = true;
    }
    for (i, p) in points.iter().copied().enumerate() {
        if degree[i] != 2 {
            continue;
        }
        let f = weight(p);
        if f < 1e-4 {
            continue;
        }
        let [Some((l, s, st)), Some((r, t, tt))] = adj[i] else {
            continue;
        };
        let (u, v) = (points[l] - p, points[r] - p);
        let (lu, lv) = (u.hypot(), v.hypot());
        if lu.min(lv) < 1e-6 {
            continue;
        }
        let dir = u / lu - v / lv;
        if dir.hypot() < 1e-6 {
            continue;
        }
        let tangent = dir.normalize();
        let shift = (u / lu + v / lv) * (0.18 * f * lu.min(lv).min(radius * 0.5));
        let mut modified = false;
        for (seg, start, d, len) in [(s, st, tangent, lu), (t, tt, -tangent, lv)] {
            let (x, y) = net.handle(seg, start).unwrap_or_default();
            let h = Vec2::new(x, y);
            if shift.hypot() < 1e-8 && h.hypot() < 1e-8 {
                continue;
            }
            let ideal = d * (len / 3.).min(radius * 0.55);
            let new = h + (ideal - h) * (0.65 * f);
            if (new - h).hypot() > 1e-8 {
                net.set_handle(seg, start, (new.x, new.y));
                modified = true;
            }
        }
        if modified || shift.hypot() > 1e-8 {
            let vertex = &mut net.vertices[i];
            vertex.x += shift.x;
            vertex.y += shift.y;
            vertex.mirror = Some(HandleMirroring::None);
            changed = true;
        }
    }
    changed
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stroke_crosses_a_peak_without_moving_endpoints() {
        let pts = [Point::new(-15., 0.), Point::new(0., 10.), Point::new(15., 0.)];
        let mut n = VectorNetwork::from_points(&pts, false);
        assert!(stroke(&mut n, Point::new(-50., 10.), Point::new(50., 10.), 5.));
        assert!(n.vertices[1].y < 10.);
        assert_eq!(n.vertices[0].point(), pts[0]);
        assert_eq!(n.vertices[2].point(), pts[2]);
        assert_eq!(n.segments.len(), 2);
    }
}
