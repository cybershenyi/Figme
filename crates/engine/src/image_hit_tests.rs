//! #2564: a plain click selects an image layer only where its pixels show; transparent pixels let the click through to what's underneath.

use base64::Engine as _;
use figcraft_doc::NodeId;
use serde_json::{Value, json};

use crate::Session;
use crate::params::id_of;
use crate::tools::{PointerEvent, PointerKind};

fn ex(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn id(v: &Value) -> NodeId {
    id_of(&v["id"]).unwrap()
}

/// A `side` × `side` PNG (base64): an opaque white disc of `radius` in the middle, transparent
/// elsewhere.
fn disc(side: u32, radius: f64) -> String {
    let mut p = figcraft_render::Pixmap::new(side, side).unwrap();
    let c = f64::from(side) / 2.0;
    for (i, px) in p.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i as u32 % side) as f64 + 0.5, (i as u32 / side) as f64 + 0.5);
        let a = if (x - c).hypot(y - c) <= radius { 255 } else { 0 };
        px.copy_from_slice(&[a, a, a, a]);
    }
    base64::engine::general_purpose::STANDARD.encode(figcraft_render::encode_png(&p).unwrap())
}

/// A plain click at page point (x, y): what it selects.
fn click(s: &mut Session, x: f64, y: f64) -> Vec<NodeId> {
    s.pointer(&PointerEvent::at(PointerKind::Down, x, y, 1.0)).unwrap();
    s.pointer(&PointerEvent::at(PointerKind::Up, x, y, 1.0)).unwrap();
    s.selection()
}

#[test]
fn a_click_on_an_images_transparent_pixels_selects_the_layer_underneath() {
    let mut s = Session::new();
    let rect = id(&ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200, "height": 200, "props": {"fill": "#0000FF"}})));
    let image = id(&ex(&mut s, "image.place", json!({"data": disc(200, 90.0), "x": 0, "y": 0, "width": 200, "height": 200})));
    ex(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 10.0, 10.0), vec![rect], "outside the disc the click reaches the rect");
    assert_eq!(click(&mut s, 100.0, 100.0), vec![image], "inside the disc the image is picked");
}

#[test]
fn a_rotated_images_transparent_corners_let_the_click_through() {
    let mut s = Session::new();
    let rect = id(&ex(&mut s, "shape.rectangle", json!({"x": -100, "y": -100, "width": 400, "height": 400, "props": {"fill": "#0000FF"}})));
    let image = id(&ex(&mut s, "image.place", json!({"data": disc(200, 90.0), "x": 0, "y": 0, "width": 200, "height": 200})));
    ex(&mut s, "node.set", json!({"ids": [image], "props": {"rotation": 45}}));
    ex(&mut s, "select.none", json!({}));
    let corner = s.doc().unwrap().world_transform(image) * figcraft_geom::Point::new(10.0, 10.0);
    assert_eq!(click(&mut s, corner.x, corner.y), vec![rect], "the turned clear corner lets the click through");
    assert_eq!(click(&mut s, 100.0, 100.0), vec![image], "the disc's middle is still the image");
}

#[test]
fn a_scaled_images_transparent_pixels_let_the_click_through() {
    let mut s = Session::new();
    let rect = id(&ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 400, "height": 400, "props": {"fill": "#0000FF"}})));
    let image = id(&ex(&mut s, "image.place", json!({"data": disc(200, 90.0), "x": 0, "y": 0, "width": 400, "height": 400})));
    ex(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 20.0, 20.0), vec![rect], "the disc scaled up leaves the corner clear");
    assert_eq!(click(&mut s, 200.0, 200.0), vec![image], "its middle stays the image");
}

#[test]
fn a_click_through_a_transparent_image_selects_the_rect_inside_a_frame() {
    let mut s = Session::new();
    let frame = id(&ex(&mut s, "node.create", json!({"type": "frame", "x": 0, "y": 0, "width": 400, "height": 400})));
    let rect =
        id(&ex(&mut s, "shape.rectangle", json!({"parent": frame, "x": 0, "y": 0, "width": 300, "height": 300, "props": {"fill": "#0000FF"}})));
    let image = id(&ex(&mut s, "image.place", json!({"parent": frame, "data": disc(200, 90.0), "x": 100, "y": 100, "width": 200, "height": 200})));
    ex(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 110.0, 110.0), vec![rect], "the frame's rect child takes the click");
    assert_eq!(click(&mut s, 200.0, 200.0), vec![image], "on the disc the image is picked");
}

#[test]
fn clip_content_keeps_its_children_clickable_over_a_clear_image_fill() {
    let mut s = Session::new();
    let frame = id(&ex(&mut s, "node.create", json!({"type": "frame", "x": 0, "y": 0, "width": 200, "height": 200})));
    ex(&mut s, "node.set", json!({"ids": [frame], "props": {"clipsContent": true}}));
    ex(&mut s, "image.place", json!({"target": frame, "data": disc(200, 90.0)}));
    let rect =
        id(&ex(&mut s, "shape.rectangle", json!({"parent": frame, "x": 0, "y": 0, "width": 200, "height": 200, "props": {"fill": "#0000FF"}})));
    ex(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 10.0, 10.0), vec![rect], "the clip follows the frame's shape, not the image's clear pixels");
}

#[test]
fn a_transparent_image_pixel_over_nothing_selects_nothing() {
    let mut s = Session::new();
    ex(&mut s, "image.place", json!({"data": disc(200, 90.0), "x": 0, "y": 0, "width": 200, "height": 200, "name": "Clear"}));
    let opaque = id(&ex(&mut s, "image.place", json!({"data": disc(200, 200.0), "x": 400, "y": 0, "width": 200, "height": 200, "name": "Opaque"})));
    ex(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 10.0, 10.0), Vec::<NodeId>::new(), "the clear corner reaches nothing");
    assert_eq!(click(&mut s, 410.0, 10.0), vec![opaque], "the same corner of an opaque image is its own");
}

#[test]
fn hollow_image_fallback_keeps_lower_objects_and_deep_picks_accessible() {
    let mut p = figcraft_render::Pixmap::new(200, 200).unwrap();
    for (i, px) in p.data_mut().chunks_exact_mut(4).enumerate() {
        let x = (i % 200) as f64 - 100.;
        let y = (i / 200) as f64 - 100.;
        if (80.0..81.0).contains(&x.hypot(y * 2.)) {
            px.fill(255);
        }
    }
    let data = base64::engine::general_purpose::STANDARD.encode(figcraft_render::encode_png(&p).unwrap());
    let mut s = Session::new();
    let lower = id(&ex(&mut s, "shape.rectangle", json!({"x": 65, "y": 90, "width": 20, "height": 20, "props": {"fill": "#0000FF"}})));
    let image = id(&ex(&mut s, "image.place", json!({"data": data, "x": 0, "y": 0, "width": 200, "height": 200})));
    ex(&mut s, "select.none", json!({}));
    let pick = |x, y, zoom, deep| s.hit_pick(s.doc().unwrap(), s.page().unwrap(), figcraft_geom::Point::new(x,y), 2. / zoom, deep);
    assert_eq!(pick(100., 100., 1., false), Some(image));
    assert_eq!(pick(100., 100., 1., true), None);
    assert_eq!(pick(75., 100., 1., false), Some(lower));
    assert_eq!(pick(8., 8., 1., false), None);
    assert_eq!(pick(182.5, 100., 1., false), Some(image));
    assert_eq!(pick(182.5, 100., 4., false), None);
    ex(&mut s, "node.set", json!({"ids": [image], "props": {"rotation": 30}}));
    let center = s.doc().unwrap().world_transform(image) * figcraft_geom::Point::new(100., 100.);
    assert_eq!(click(&mut s, center.x, center.y), vec![image]);
    s.ds_mut().unwrap().view.snap_pixel = false;
    s.ds_mut().unwrap().view.snap_objects = false;
    for (kind, delta) in [(PointerKind::Down, 0.), (PointerKind::Move, 24.), (PointerKind::Up, 24.)] {
        s.pointer(&PointerEvent::at(kind, center.x + delta, center.y, 1.)).unwrap();
    }
    let moved = s.doc().unwrap().world_transform(image) * figcraft_geom::Point::new(100., 100.);
    assert!((moved.x - center.x - 24.).abs() < 0.01, "center {center:?} moved {moved:?}");
}

#[test]
fn selected_png_can_drag_from_clear_margin_on_a_frame() {
    let mut s = Session::new();
    let frame = id(&ex(&mut s, "frame.create", json!({"x": 0, "y": 0, "width": 500, "height": 500})));
    let image = id(&ex(&mut s, "image.place", json!({"parent":frame, "data":disc(200, 60.), "x":100, "y":100, "width":200, "height":200})));
    ex(&mut s, "select.set", json!({"ids":[image]}));
    let origin = s.doc().unwrap().world_transform(image) * figcraft_geom::Point::new(30., 30.);
    for (kind, delta) in [(PointerKind::Down, 0.), (PointerKind::Move, 30.), (PointerKind::Up, 30.)] {
        s.pointer(&PointerEvent::at(kind, origin.x + delta, origin.y, 1.)).unwrap();
    }
    let moved = s.doc().unwrap().world_transform(image) * figcraft_geom::Point::new(30., 30.);
    assert!((moved.x - origin.x - 30.).abs() < 0.01, "origin {origin:?} moved {moved:?}");
}
