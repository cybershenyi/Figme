//! VectorCraft stores an optional PDF for appearance, and the original point
//! size and independent horizontal/vertical percentages in native text runs.
use super::{Affine, HashMap, LineHeight, Node, NodeKind, Value};
use base64::Engine as _;
use std::io::Read;

const INVALID: &str = "VectorCraft 工程损坏或格式不支持 / Invalid VectorCraft project";
const NO_PDF: &str = "请在 VectorCraft 中勾选「创建 PDF 兼容文件」后重新保存 / Save with Create PDF-Compatible File enabled";
const LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Scales(HashMap<String, Vec<[f64; 3]>>);

impl Scales {
    fn collect(&mut self, nodes: &Value) {
        for node in nodes.as_array().into_iter().flatten() {
            let kind = &node["kind"];
            if kind["type"] == "text" {
                for run in kind["runs"].as_array().into_iter().flatten() {
                    let Some(text) = run["text"].as_str() else { continue };
                    let style = &run["style"];
                    let Some(size) = style["size"].as_f64() else { continue };
                    let x = style["h_scale"].as_f64().unwrap_or(100.);
                    let y = style["v_scale"].as_f64().unwrap_or(100.);
                    if !(0.01..=10000.).contains(&size) || ![x, y].iter().all(|v| (1.0..=1000.).contains(v)) {
                        continue;
                    }
                    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
                        let values = self.0.entry(line.to_owned()).or_default();
                        if values.len() < 64 && !values.contains(&[size, x, y]) {
                            values.push([size, x, y]);
                        }
                    }
                }
            }
            if let Some(children) = kind.get("children") {
                self.collect(children);
            }
        }
    }

    pub(super) fn restore(&self, node: &mut Node) {
        let NodeKind::Text(text) = &mut node.kind else { return };
        let Some(styles) = self.0.get(text.characters.trim()) else { return };
        let [a, b, c, d, _, _] = node.transform.as_coeffs();
        let old = text.style.font_size;
        // Trust only a unique match in both rendered axes. The PDF may have
        // baked vertical scaling into Tf and the ratio into the text matrix.
        let mut matches = styles
            .iter()
            .filter(|&&[size, x, y]| (old * a.hypot(b) - size * x / 100.).abs() < 0.005 && (old * c.hypot(d) - size * y / 100.).abs() < 0.005);
        let Some(&[size, _, _]) = matches.next() else { return };
        if matches.next().is_some() || old <= 0. || old == size {
            return;
        }
        let factor = size / old;
        node.transform = node.transform * Affine::scale(1. / factor);
        node.width *= factor;
        node.height *= factor;
        node.stroke.weight *= factor;
        let text: &mut figcraft_doc::TextData = text;
        for style in std::iter::once(&mut text.style).chain(text.runs.iter_mut().map(|r| &mut r.style)) {
            style.font_size *= factor;
            if let LineHeight::Pixels(v) = &mut style.line_height {
                *v *= factor;
            }
            if let figcraft_doc::LetterSpacing::Pixels(v) = &mut style.letter_spacing {
                *v *= factor;
            }
        }
    }
}

pub(super) fn read(bytes: &[u8]) -> Result<(Vec<u8>, Scales), &'static str> {
    let mut raw = Vec::new();
    let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(bytes).take(LIMIT + 1).read_to_end(&mut raw).map_err(|_| INVALID)?;
        if raw.len() as u64 > LIMIT {
            return Err("VectorCraft 解压后超过 128 MB");
        }
        raw.as_slice()
    } else {
        bytes
    };
    let mut json = serde_json::Deserializer::from_slice(bytes).into_iter::<Value>();
    let root = json.next().ok_or(INVALID)?.map_err(|_| INVALID)?;
    if !matches!(root["format"].as_str(), Some("vectorcraft" | "drawcraft")) {
        return Err(INVALID);
    }
    let pdf = &root["pdf"];
    let data = if let Some(encoded) = pdf["data"].as_str() {
        base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| INVALID)?
    } else if let Some(blob) = pdf["blob"].as_array() {
        let tail = bytes[json.byte_offset()..].trim_ascii_start().strip_prefix(b"\0VCBLOBS\0").ok_or(INVALID)?;
        let index = |i: usize| blob.get(i).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).ok_or(INVALID);
        tail.get(index(0)?..).and_then(|b| b.get(..index(1).ok()?)).ok_or(INVALID)?.to_vec()
    } else {
        return Err(NO_PDF);
    };
    if !data.starts_with(b"%PDF-") {
        return Err(INVALID);
    }
    let mut scales = Scales::default();
    scales.collect(&root["document"]["layers"]);
    Ok((data, scales))
}
