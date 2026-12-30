//! Vectorize (`image.vectorize`): a layer's image fills traced into filled vector layers, one per
//! colour, grouped in the layer's place ([`figcraft_pathops::trace`]).

use figcraft_color::{Color, Paint, PaintKind};
use figcraft_doc::{Document, Node, NodeId, NodeKind, VectorNetwork};
use figcraft_geom::{Affine, BezPath, Rect, Shape};
use figcraft_pathops::trace::{TraceOptions, trace_with_progress};
use serde_json::{Value, json};

use crate::params::{boolean, get, num, req_targets};
use crate::{EngineError, Result, Session, bad};

const CMD: &str = "image.vectorize";
#[derive(Clone, Copy, PartialEq)]
enum Original { Hide, Remove, Keep }

#[derive(Clone, Copy)]
struct Options {
    colors: usize,
    detail: f64,
    smoothness: f64,
    threshold: Option<f32>,
    original: Original,
}

fn options(p: &Value) -> Result<Options> {
    let unit = |key| match get(p, key) {
        None | Some(Value::Null) => Ok(0.5),
        Some(_) => num(p, key).filter(|d| (0.0..=1.0).contains(d)).ok_or_else(|| bad(CMD, format!("{key}: a number from 0 to 1"))),
    };
    let colors = match get(p, "colors") {
        None | Some(Value::Null) => 8,
        Some(v) => v.as_u64().filter(|n| (1..=64).contains(n)).ok_or_else(|| bad(CMD, "colors: a whole number from 1 to 64"))?,
    };
    let limit = unit("threshold")?;
    let threshold = match get(p, "mode") {
        None | Some(Value::Null) => None,
        Some(v) if v == "color" => None,
        Some(v) if v == "mono" => Some(limit as f32),
        _ => return Err(bad(CMD, "mode: color or mono")),
    };
    let original = match get(p, "original") {
        None | Some(Value::Null) => if boolean(p, "keepOriginal").unwrap_or(false) { Original::Hide } else { Original::Remove },
        Some(v) if v == "keep" => Original::Keep,
        Some(v) if v == "hide" => Original::Hide,
        Some(v) if v == "remove" => Original::Remove,
        _ => return Err(bad(CMD, "original: keep, hide or remove")),
    };
    Ok(Options { colors: colors as usize, detail: unit("detail")?, smoothness: unit("smoothness")?, threshold, original })
}

type Shapes = Vec<(BezPath, Paint)>;

/// A worker gets only the selected image fills, without cloning the user's other pages.
pub struct Work {
    source: (u64, u64, NodeId),
    params: Value,
    inputs: Vec<Input>,
    options: Options,
}

struct Input {
    id: NodeId,
    scratch: Document,
    cid: NodeId,
    bounds: Rect,
    scale: f64,
}

pub struct Prepared {
    source: (u64, u64, NodeId),
    params: Value,
    layers: Vec<(NodeId, Shapes)>,
}

fn source(s: &Session) -> Result<(u64, u64, NodeId)> {
    let ds = s.ds()?;
    Ok((ds.uid, ds.source_revision(), ds.page))
}

impl Work {
    pub fn new(s: &Session, p: &Value) -> Result<Self> {
        let ids = req_targets(CMD, s, p)?;
        let options = options(p)?;
        let doc = s.doc()?;
        let mut inputs = Vec::new();
        for id in ids {
            let n = doc.get(id)?;
            if super::top_image_fill(n).is_none() {
                return Err(EngineError::Disabled(CMD.into(), format!("“{}” has no image fill to vectorize", n.name)));
            }
            inputs.push(input(doc, id, options.detail)?);
        }
        Ok(Self { source: source(s)?, params: p.clone(), inputs, options })
    }

    /// Run on the desktop worker. Dropping a cancelled result cannot alter the document.
    pub fn process(self, mut progress: impl FnMut(f32) -> bool) -> Result<Prepared> {
        let count = self.inputs.len() as f32;
        let mut layers = Vec::new();
        for (i, input) in self.inputs.into_iter().enumerate() {
            let mut report = |fraction| progress((i as f32 + fraction) / count);
            if !report(0.0) {
                return Err(bad(CMD, "cancelled"));
            }
            let shapes = input.trace(self.options, &mut report)?;
            if !report(1.0) {
                return Err(bad(CMD, "cancelled"));
            }
            if shapes.is_empty() {
                return Err(EngineError::Disabled(CMD.into(), "nothing to trace at these settings".into()));
            }
            layers.push((input.id, shapes));
        }
        Ok(Prepared { source: self.source, params: self.params, layers })
    }

    /// Render the actual first layer's traced paths at preview size without changing the file.
    pub fn preview(self, progress: impl FnMut(f32) -> bool) -> Result<figcraft_render::Pixmap> {
        let input = self.inputs.first().ok_or_else(|| bad(CMD, "select an image"))?;
        let bounds = input.bounds;
        let mut scratch = Document::new("");
        scratch.color_profile = input.scratch.color_profile;
        let page = scratch.first_page().ok_or_else(|| bad(CMD, "no page"))?;
        let shapes = input.trace(self.options, progress)?;
        let mut ids = Vec::new();
        for (path, paint) in shapes {
            let node = shape_node(&mut scratch, path, paint, Affine::IDENTITY);
            ids.push(scratch.insert(node, page, None)?);
        }
        if ids.is_empty() {
            return Err(bad(CMD, "nothing to trace at these settings"));
        }
        figcraft_render::render_area(&scratch, &ids, bounds, 300.0 / bounds.width().max(bounds.height()))
            .ok_or_else(|| bad(CMD, "preview unavailable"))
    }
}

impl Prepared {
    /// Commit through the public command, retaining history, edit guards and action recording.
    pub fn commit(self, s: &mut Session) -> Result<Value> {
        let params = self.params.clone();
        s.prepared_vector = Some(self);
        let result = s.execute(CMD, &params);
        s.prepared_vector = None;
        result
    }
}

fn shape_node(doc: &mut Document, path: BezPath, paint: Paint, transform: Affine) -> Node {
    let bb = path.bounding_box();
    let mut net = VectorNetwork::from_path(&path);
    net.translate(-bb.x0, -bb.y0);
    let vid = doc.alloc_id();
    let mut v = Node::new(vid, NodeKind::Vector { network: net.into() }, doc.next_name("Vector"), bb.width(), bb.height());
    v.transform = transform * Affine::translate((bb.x0, bb.y0));
    v.fills = vec![paint];
    v
}

pub fn vectorize(s: &mut Session, p: &Value) -> Result<Value> {
    let prepared = match s.prepared_vector.take() {
        Some(result) => {
            if result.source != source(s)? || result.params != *p {
                return Err(bad(CMD, "the source document changed, please vectorize again"));
            }
            result
        }
        None => Work::new(s, p)?.process(|_| true)?,
    };
    let policy = options(p)?.original;
    let mut groups = Vec::new();
    for (id, shapes) in prepared.layers {
        let doc = s.doc_mut()?;
        let original = doc.get(id)?.clone();
        let parent = original.parent.ok_or_else(|| bad(CMD, "can't vectorize a page"))?;
        let index = doc.index_in_parent(id).map(|i| i + 1);
        let mut layers = Vec::new();
        for (path, paint) in shapes {
            let node = shape_node(doc, path, paint, original.transform);
            layers.push(doc.insert(node, parent, index.map(|i| i + layers.len()))?);
        }
        let group = crate::cmd::structure::group(s, &layers, &original.name)?;
        match policy {
            Original::Hide => s.doc_mut()?.get_mut(id)?.visible = false,
            Original::Remove => { s.doc_mut()?.remove(id)?; }
            Original::Keep => {}
        }
        groups.push(group);
    }
    s.set_selection(groups.clone());
    Ok(json!({"ids": groups}))
}

/// What a layer's fills draw in: its own shape, or its box for frames and the like.
fn shape_kind(k: &NodeKind) -> NodeKind {
    match k {
        NodeKind::Ellipse { .. } | NodeKind::Polygon { .. } | NodeKind::Star { .. } | NodeKind::Vector { .. } | NodeKind::Text(_) => k.clone(),
        _ => NodeKind::Rectangle,
    }
}

fn input(doc: &Document, id: NodeId, detail: f64) -> Result<Input> {
    let n = doc.get(id)?;
    // The layer alone in its own box, as its image fills draw it: no strokes, effects or opacity.
    let mut scratch = Document::new("");
    scratch.color_profile = doc.color_profile;
    let page = scratch.first_page().ok_or_else(|| bad(CMD, "no page to trace on"))?;
    let mut copy = Node::new(scratch.alloc_id(), shape_kind(&n.kind), "", n.width, n.height);
    copy.corners = n.corners;
    copy.fills = n.fills.iter().filter(|f| f.visible && matches!(f.kind, PaintKind::Image(_))).cloned().collect();
    for f in &copy.fills {
        if let PaintKind::Image(img) = &f.kind {
            for hash in img.assets() {
                if let Some(data) = doc.images.get(hash) {
                    scratch.images.insert(hash.to_owned(), data.clone());
                }
            }
        }
    }
    // The image's own pixels, at most: past them the trace would follow each enlarged pixel's steps.
    let native = copy
        .fills
        .iter()
        .filter_map(|f| {
            let PaintKind::Image(img) = &f.kind else { return None };
            let data = doc.images.get(doc.rendered_image(img).0)?;
            Some(data.width.max(data.height))
        })
        .max()
        .unwrap_or(0);
    let cid = scratch.insert(copy, page, None)?;
    // Finer detail: more pixels, smaller specks kept, outlines held closer to the pixels.
    let side = (256.0 + 768.0 * detail).min(f64::from(native.max(64)));
    let scale = side / n.width.max(n.height).max(1e-9);
    Ok(Input { id, scratch, cid, bounds: Rect::new(0.0, 0.0, n.width, n.height), scale })
}

impl Input {
    fn trace(&self, cfg: Options, progress: impl FnMut(f32) -> bool) -> Result<Shapes> {
        let pix = figcraft_render::render_area(&self.scratch, &[self.cid], self.bounds, self.scale)
            .ok_or_else(|| bad(CMD, "the layer is too large or too small to trace"))?;
        let opts = TraceOptions {
            colors: cfg.colors,
            speckle: (24.0 - 22.0 * cfg.detail).round() as usize,
            tolerance: (2.0 - cfg.detail) * (0.25 + 1.5 * cfg.smoothness),
        };
        let back = Affine::scale(1.0 / self.scale);
        Ok(trace_with_progress(pix.data(), pix.width() as usize, pix.height() as usize, &opts, cfg.threshold, progress)
            .into_iter()
            .map(|t| {
                let [r, g, b] = t.rgb;
                (back * t.path, Paint::solid(Color::from_rgba8(r, g, b, (t.opacity * 255.0).round() as u8)))
            })
            .collect())
    }
}
