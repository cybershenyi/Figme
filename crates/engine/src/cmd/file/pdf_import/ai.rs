// Adapted from VectorCraft's pdf/pages, eps/import/ai and native/layers (MIT OR Apache-2.0).
// Only the private artboard list is required. Artwork stays on the PDF import path.
use super::Rect;
use craft_pdf::syntax::{
    Pdf,
    object::{Dict, Stream},
};
use std::io::Read;

pub(super) struct Artboard {
    pub name: String,
    pub rect: Rect,
}

pub(super) fn layout(pdf: &Pdf) -> Option<Vec<Artboard>> {
    let d = pdf.pages().first()?.raw().get::<Dict<'_>>(b"PieceInfo")?.get::<Dict<'_>>(b"Illustrator")?.get::<Dict<'_>>(b"Private")?;
    let key = if d.contains_key(b"AIPrivateData1") { "AIPrivateData" } else { "AIPDFPrivateData" };
    let mut bytes = Vec::new();
    for i in 1..=4096 {
        let Some(stream) = d.get::<Stream<'_>>(format!("{key}{i}").as_bytes()) else { break };
        let chunk = stream.decoded_within((128 << 20) - bytes.len()).ok()?;
        bytes.extend_from_slice(&chunk);
    }
    let count = pdf.pages().len();
    if let Some(z) = bytes.strip_prefix(b"%AI24_ZStandard_Data") {
        read(ruzstd::decoding::StreamingDecoder::new(z).ok()?, count)
    } else if let Some(z) = bytes.strip_prefix(b"%AI12_CompressedData") {
        read(flate2::read::ZlibDecoder::new(z), count)
    } else {
        read(&bytes[..], count)
    }
}

// Keep only a sliding window, even when embedded artwork precedes the array.
fn read(src: impl Read, count: usize) -> Option<Vec<Artboard>> {
    const END: &[u8] = b"%_; (ArtboardArray) ,";
    let mut src = src.take(256 << 20);
    let mut window = Vec::new();
    let mut buf = vec![0; 65536];
    loop {
        let n = src.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        let from = window.len().saturating_sub(END.len() - 1);
        window.extend_from_slice(&buf[..n]);
        if let Some(pos) = window[from..].windows(END.len()).position(|s| s == END) {
            let data = &window[..from + pos];
            let start = data.windows(10).rposition(|s| s == b"%_/Array :")?;
            let array = std::str::from_utf8(&data[start..]).ok()?;
            let boards = array.split("%_/Dictionary :").skip(1).take(count + 1).map(board).collect::<Option<Vec<_>>>()?;
            return (boards.len() == count).then_some(boards);
        }
        if window.len() > 2 << 20 {
            window.drain(..1 << 20);
        }
    }
}

// Illustrator emits non-ASCII bytes as PostScript octal escapes.
fn board_name(raw: &str) -> String {
    let mut bytes = raw.as_bytes();
    let mut out = Vec::new();
    while let Some((&c, rest)) = bytes.split_first() {
        bytes = rest;
        if c == b'\\' {
            match bytes {
                [a @ b'0'..=b'3', b @ b'0'..=b'7', d @ b'0'..=b'7', tail @ ..] => {
                    out.push((a - b'0') * 64 + (b - b'0') * 8 + (d - b'0'));
                    bytes = tail;
                    continue;
                }
                [v @ (b'(' | b')' | b'\\'), tail @ ..] => {
                    out.push(*v);
                    bytes = tail;
                    continue;
                }
                _ => {}
            }
        }
        out.push(c);
    }
    std::str::from_utf8(&out).unwrap_or(raw).chars().take(512).collect()
}

fn board(record: &str) -> Option<Artboard> {
    let point = |key: &str| {
        let before = record.split_once(key)?.0.trim_end().trim_end_matches("%_").trim_end();
        let mut nums = before.rsplit_once("%_")?.1.split_whitespace();
        let x = nums.next()?.parse::<f64>().ok()?;
        let y = nums.next()?.parse::<f64>().ok()?;
        (x.abs() <= 1e7 && y.abs() <= 1e7).then_some((x, -y))
    };
    let (x, y) = point("(PositionPoint1)")?;
    let (u, v) = point("(PositionPoint2)")?;
    let rect = Rect::new(x, y, u, v).abs();
    if rect.area() <= 0. {
        return None;
    }
    let name = record
        .split_once(" (Name) ,")
        .and_then(|(head, _)| {
            let line = head.rsplit_once("%_(")?.1;
            let raw = line.rsplit_once(") /")?.0;
            Some(board_name(raw))
        })
        .unwrap_or_default();
    Some(Artboard { name, rect })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_inverts_y_and_requires_all_pages() {
        let data=b"%_/Array :\n%_/Dictionary :\n%_20 500 /RealPoint\n%_ (PositionPoint1) ,\n%_70 400 /RealPoint\n%_ (PositionPoint2) ,\n%_(A) /UnicodeString (Name) ,\n%_; ,\n%_; (ArtboardArray) ,";
        let b = read(&data[..], 1).unwrap();
        assert_eq!(b[0].name, "A");
        assert_eq!(b[0].rect, Rect::new(20., -500., 70., -400.));
        assert!(read(&data[..], 2).is_none());
        assert!(read(&data[..60], 1).is_none());
    }
}
