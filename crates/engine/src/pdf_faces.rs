//! Keep small editable PDF subsets with the document, never install them into the OS.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use figcraft_doc::Document;
use figcraft_text::fontdb::{self, Face, FontBytes};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Arc};

const PREFIX: &str = "figme.pdf.";
const MAX: usize = 768 * 1024;

pub(crate) struct Subset {
    pub face: Arc<Face>,
    pub reverse: HashMap<u32, Option<char>>,
}

fn editable(data: &[u8]) -> Option<()> {
    // Reject restricted, preview-only and bitmap-only embedding.
    let n = u16::from_be_bytes(data.get(4..6)?.try_into().ok()?) as usize;
    for table in data.get(12..12 + 16 * n)?.chunks_exact(16) {
        if &table[..4] == b"OS/2" {
            let i = u32::from_be_bytes(table[8..12].try_into().ok()?) as usize + 8;
            let flags = u16::from_be_bytes(data.get(i..i + 2)?.try_into().ok()?);
            return (flags & 0x306 == 0).then_some(());
        }
    }
    None
}

fn family(data: &[u8]) -> String {
    format!("PDF-{:x}", Sha256::digest(data))[..28].to_owned()
}
pub(crate) fn subset(data: &[u8]) -> Option<Subset> {
    if data.len() > MAX {
        return None;
    }
    editable(data)?;
    let family = family(data);
    let face = if let Some(f) = fontdb::find_face(&family, "Regular").filter(|f| f.bytes.data() == data) {
        f
    } else {
        let mut face = Face::from_bytes(FontBytes::Shared(Arc::new(data.to_vec())), 0, Some(&family), Some("Regular"))?;
        if face.unicode_by_glyph().is_empty() {
            return None;
        }
        face.postscript = None;
        fontdb::db().write().unwrap_or_else(std::sync::PoisonError::into_inner).add(face)
    };
    Some(Subset { reverse: face.unicode_by_glyph(), face })
}

pub(crate) fn save(doc: &mut Document, face: &Face) {
    // Each store is capped at 256 KiB including base64 and keys. Larger stores
    // are discarded on reopen, even when each individual chunk is legal.
    for (i, part) in face.bytes.data().chunks(180000).enumerate() {
        let id = part_key(&face.family, i);
        if !doc.plugin_data.contains_key(&id) && doc.plugin_data.len() >= 256 {
            break;
        }
        doc.plugin_data.entry(id).or_insert_with(|| part.chunks(45000).enumerate().map(|(j, c)| (format!("{j:04}"), STANDARD.encode(c))).collect());
    }
}

fn part_key(name: &str, i: usize) -> String {
    if i == 0 { format!("{PREFIX}{name}") } else { format!("{PREFIX}{name}.part{i}") }
}

pub(crate) fn restore(doc: &Document) {
    for key in doc.plugin_data.keys().filter(|k| k.starts_with(PREFIX) && !k[PREFIX.len()..].contains('.')).take(128) {
        let name = &key[PREFIX.len()..];
        if fontdb::has_family(name) {
            continue;
        }
        let mut bytes = Vec::new();
        for i in 0..MAX.div_ceil(180000) {
            let Some(chunks) = doc.plugin_data.get(&part_key(name, i)) else { break };
            if chunks.len() > MAX.div_ceil(45000)
                || chunks.values().any(|c| c.len() > 60000 || STANDARD.decode_vec(c, &mut bytes).is_err() || bytes.len() > MAX)
            {
                break;
            }
            if family(&bytes) == name {
                let _ = subset(&bytes);
                break;
            }
        }
    }
}

// Some PDF producers omit cmap and rely entirely on the PDF's own character map.
// Use the interpreter's resolved glyph indices, never assume a CID is a glyph index.
#[derive(Default)]
pub(crate) struct Repair {
    bytes: Vec<u8>,
    by_char: HashMap<char, Option<u32>>,
    by_gid: HashMap<u32, Option<char>>,
}
impl Repair {
    pub fn new(bytes: &[u8]) -> Option<Self> {
        use write_fonts::{
            read::{FontRef, TableProvider},
            types::Tag,
        };
        if bytes.len() > MAX {
            return None;
        }
        editable(bytes)?;
        let font = FontRef::new(bytes).ok()?;
        if font.data_for_tag(Tag::new(b"cmap")).is_some() || font.data_for_tag(Tag::new(b"glyf")).is_none() {
            return None;
        }
        Some(Self { bytes: bytes.to_vec(), ..Default::default() })
    }

    pub fn record(&mut self, c: char, gid: u32) {
        if gid == 0 || gid > 65535 || c.is_control() || matches!(c as u32,0xe000..=0xf8ff|0xfffd..=0xffff|0xf0000..=0x10ffff) {
            return;
        }
        self.by_char
            .entry(c)
            .and_modify(|v| {
                if *v != Some(gid) {
                    *v = None
                }
            })
            .or_insert(Some(gid));
        self.by_gid
            .entry(gid)
            .and_modify(|v| {
                if *v != Some(c) {
                    *v = None
                }
            })
            .or_insert(Some(c));
    }

    fn pairs(&self) -> impl Iterator<Item = (char, u32)> + '_ {
        self.by_char.iter().filter_map(|(&c, &g)| {
            let gid = g?;
            (self.by_gid.get(&gid) == Some(&Some(c))).then_some((c, gid))
        })
    }

    pub fn finish(self) -> Option<Subset> {
        use write_fonts::{
            FontBuilder,
            read::{FontRef, TableProvider},
            tables::cmap::Cmap,
            types::GlyphId,
        };
        let f = FontRef::new(&self.bytes).ok()?;
        let n = u32::from(f.maxp().ok()?.num_glyphs());
        let pairs = self.pairs().filter(|&(_, gid)| gid < n).map(|(c, gid)| (c, GlyphId::new(gid)));
        if !self.pairs().any(|(_, gid)| gid < n) {
            return None;
        }
        let cmap = Cmap::from_mappings(pairs).ok()?;
        let mut builder = FontBuilder::new();
        builder.add_table(&cmap).ok()?.copy_missing_tables(f);
        subset(&builder.build())
    }
}

#[test]
fn only_unambiguous_pairs_survive() {
    let mut r = Repair::default();
    for (c, g) in [('a', 7), ('a', 7), ('b', 8), ('c', 8), ('d', 9), ('d', 10), ('x', 0), ('�', 11)] {
        r.record(c, g);
    }
    assert_eq!(r.pairs().collect::<Vec<_>>(), vec![('a', 7)]);
}
