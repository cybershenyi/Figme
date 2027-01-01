//! Import locally through the PDF interpreter and the existing editable SVG layer builder.
use super::*;
use craft_pdf::interpret::{self as pdf, Device, RectExt, TransformExt, font::Glyph, hayro_cmap::BfString};
use figcraft_geom::{Affine, BezPath, Rect, Shape};
use image::ImageEncoder as _;
use std::{collections::HashMap, fmt::Write as _};

fn matrix(m: Affine) -> String {
    let [a, b, c, d, x, y] = m.as_coeffs();
    format!("matrix({a} {b} {c} {d} {x} {y})")
}
fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
fn blend(b: pdf::BlendMode) -> &'static str {
    match b {
        pdf::BlendMode::Multiply => "multiply",
        pdf::BlendMode::Screen => "screen",
        pdf::BlendMode::Overlay => "overlay",
        _ => "normal",
    }
}
#[derive(Clone)]
struct Line {
    ink_end: f64,
    m: Affine,
    size: f64,
    attrs: String,
    stroke: String,
    end: f64,
    text: String,
}
type Quad = [figcraft_geom::Point; 4];

// Convex clips are intersections of four half-planes, also after rotation.
fn covers(q: Quad, image: Quad) -> bool {
    (0..4).all(|i| {
        let a = q[i];
        let edge = q[(i + 1) % 4] - a;
        let sign = edge.cross(q[(i + 2) % 4] - a);
        sign.is_finite() && sign != 0. && image.iter().all(|p| edge.cross(*p - a) * sign >= 0.)
    })
}

fn clip_quad(path: &BezPath) -> Option<Quad> {
    use figcraft_geom::kurbo::PathEl::{ClosePath, LineTo, MoveTo};
    let [MoveTo(a), LineTo(b), LineTo(c), LineTo(d), rest @ ..] = path.elements() else { return None };
    // Cairo can put an empty moveto after h. It adds no painted segment.
    let rest = match rest {
        [LineTo(end), tail @ ..] if end == a => tail,
        other => other,
    };
    if !rest.iter().all(|e| matches!(e, ClosePath | MoveTo(_))) {
        return None;
    }
    let q = [*a, *b, *c, *d];
    covers(q, q).then_some(q)
}

// Transparent padding may cross a clip by a fraction of a pixel. Keep half a
// source pixel around the visible texels for interpolation at the boundary.
fn painted_quad(w: u32, h: u32, m: Affine, data: &[u8]) -> Option<Quad> {
    use figcraft_geom::Point;
    if w == 0 || h == 0 || m.determinant() == 0. {
        return None;
    }
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (i, p) in data.chunks_exact(4).enumerate() {
        if p[3] == 0 {
            continue;
        }
        let x = i as u32 % w;
        let y = i as u32 / w;
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + 1);
        bottom = bottom.max(y + 1);
        if left == 0 && top == 0 && right == w && bottom == h {
            break;
        }
    }
    if right == 0 {
        return None;
    }
    let x = (left as f64 - 0.5).max(0.);
    let y = (top as f64 - 0.5).max(0.);
    let x1 = (right as f64 + 0.5).min(w as f64);
    let y1 = (bottom as f64 + 0.5).min(h as f64);
    Some([Point::new(x, y), Point::new(x1, y), Point::new(x1, y1), Point::new(x, y1)].map(|p| m * p))
}

#[derive(Default)]
struct Page {
    missing_font: Option<(String, &'static str)>,
    replace_missing: bool,
    ai: bool,
    body: String,
    lines: Vec<Line>,
    tracked: HashMap<String, (String, f64, f64)>,
    paragraphs: HashMap<String, (String, f64, f64, bool)>,
    fonts: HashMap<u128, String>,
    repairs: HashMap<u128, crate::pdf_faces::Repair>,
    font_names: HashMap<u128, String>,
    embedded: HashMap<u128, Option<crate::pdf_faces::Subset>>,
    fill_lines: HashMap<(u64, u64, String), usize>,
    substitutes: HashMap<u128, String>,
    marks: Vec<(String, Rect)>,
    clips: Vec<Option<(usize, usize, Option<Quad>)>>,
    last_painted_quad: Option<(usize, usize, Quad)>,
    groups: Vec<bool>,
    mode: pdf::BlendMode,
    approx: bool,
    serial: usize,
    ops: usize,
    overflow: bool,
    has_text: bool,
}
fn latin_fallback(c: char) -> Option<&'static str> {
    if c <= '\u{024f}' || matches!(c as u32, 0x2000..=0x206f | 0x20ac) {
        for family in ["Helvetica Neue", "Arial", "Helvetica", "Inter"] {
            if figcraft_text::fontdb::find_face(family,"Regular").is_some_and(|face|face.glyph_for(c)!=0) {
                return Some(family);
            }
        }
    }
    ai_fallback(c)
}

fn ai_fallback(c: char) -> Option<&'static str> {
    if c.is_control() || c == char::REPLACEMENT_CHARACTER { return None; }
    ["SimSun","宋体","Songti SC","Noto Serif CJK SC","Noto Sans CJK SC"].into_iter().find(|family| {
        figcraft_text::fontdb::find_face(family,"Regular").is_some_and(|face| face.glyph_for(c)!=0)
    })
}

impl Page {
    fn mark(&mut self, reason: String, r: Rect) {
        if !r.is_finite() {
            return;
        }
        if let Some((_, b)) = self.marks.iter_mut().rev().take(24).find(|(why, b)| {
            *why == reason && ((b.center().y - r.center().y).abs() < 0.30 * b.height().max(r.height())
                && (r.x0 - b.x1).max(b.x0 - r.x1) < 0.75 * r.height().max(4.)
                || (self.ai && reason.contains("文字可编辑") && (b.center().x-r.center().x).abs()<0.3*r.width()
                    && (r.y0-b.y1).max(b.y0-r.y1)<0.5*r.width()))
        })
        {
            *b = b.union(r);
            return;
        }
        if self.marks.len() < 500 {
            self.marks.push((reason, r));
        } else {
            self.approx = true
        }
    }
    fn full(&mut self) -> bool {
        self.ops += 1;
        self.overflow |= self.ops > 150000 || self.body.len() > 96 * 1024 * 1024;
        self.overflow
    }
    fn paint(&mut self, p: &pdf::Paint, kind: &str) -> String {
        let pdf::Paint::Color(c) = p else {
            self.approx = true;
            return format!("{kind}=\"gray\"");
        };
        let [r, g, b, a] = c.to_rgba().to_rgba8();
        format!(r#"{kind}='#{r:02x}{g:02x}{b:02x}' {kind}-opacity='{}' style='mix-blend-mode:{}'"#, a as f32 / 255., blend(self.mode))
    }
    fn flush(&mut self) {
        self.fill_lines.clear();
        let lines = std::mem::take(&mut self.lines);
        let mut i = 0;
        while i < lines.len() {
            let first = &lines[i];
            let [a, b, c, d, x, _] = first.m.as_coeffs();
            let mut j = i + 1;
            let mut step = 0.;
            if (a - 1.).abs() < 0.01 && b.abs() + c.abs() < 0.01 && d > 0.99 {
                while j < lines.len() {
                    let prev = &lines[j - 1];
                    let l = &lines[j];
                    let [_, _, _, _, lx, ly] = l.m.as_coeffs();
                    let dy = ly - prev.m.as_coeffs()[5];
                    if prev.end - x < first.size * 8.
                        || prev.text.chars().count() < 10
                        || l.attrs != first.attrs
                        || l.stroke != first.stroke
                        || (lx - x).abs() > 1.
                        || !(0.95..=1.85).contains(&(dy / first.size))
                        || (step > 0. && (dy - step).abs() > 0.6)
                        || l.m.as_coeffs()[..4] != first.m.as_coeffs()[..4]
                    {
                        break;
                    }
                    step = dy;
                    j += 1;
                }
            }
            let mut id = String::new();
            if j > i + 1 {
                let name = format!("pdfparagraph{}", self.paragraphs.len());
                id = format!("id='{name}'");
                let block = &lines[i..j];
                let width = block.iter().map(|l| l.end - x).fold(0., f64::max);
                let justified = block.len() >= 3
                    && block[..block.len() - 1].iter().all(|l| (l.end - x - width).abs() < first.size * 0.18)
                    && block.iter().any(|l| l.text != first.text && l.end - x > width * 0.95);
                let content = block.iter().map(|l| l.text.trim_end()).collect::<Vec<_>>().join("\n");
                self.paragraphs.insert(name, (content, width, step, justified));
            }
            // A PDF writer may encode tracking as advances between glyphs.
            // Preserve measured width instead of inserting font-dependent ASCII spaces.
            if self.ai && id.is_empty() && (a-1.).abs()<0.001 && b.abs()+c.abs()<0.001 && d>0.99 {
                let parts: Vec<_> = first.text.split(' ').collect();
                if parts.len() >= 3 && parts.iter().all(|part| part.chars().count()==1 &&
                    matches!(part.chars().next(), Some('\u{3400}'..='\u{9fff}'))) {
                    let width = first.end-x;
                    let spacing = (width - first.size * parts.len() as f64)/(parts.len()-1) as f64;
                    if (0.16..=0.56).contains(&(spacing/first.size)) {
                        let name = format!("aitracked{}",self.tracked.len());
                        id = format!("id='{name}'");
                        self.tracked.insert(name,(parts.concat(),width,spacing));
                    }
                }
            }
            let _ = write!(
                self.body,
                r#"<text {id} transform="{}" xml:space="preserve" font-size="{}" {}>{}</text>"#,
                matrix(first.m),
                first.size,
                format_args!("{}{}", first.attrs, first.stroke),
                xml(&first.text)
            );
            i = j;
        }
    }
    fn image(&mut self, w: u32, h: u32, m: Affine, data: &[u8]) {
        let mut png = Vec::new();
        if image::codecs::png::PngEncoder::new(&mut png).write_image(data, w, h, image::ExtendedColorType::Rgba8).is_err() {
            self.mark("图片编码失败，未导入".into(), m.transform_rect_bbox(Rect::new(0., 0., w as f64, h as f64)));
            return;
        }
        let start = self.body.len();
        let _ = write!(
            self.body,
            r#"<image width="{w}" height="{h}" transform="{}" xlink:href="data:image/png;base64,{}"/>"#,
            matrix(m),
            base64::engine::general_purpose::STANDARD.encode(png)
        );
        self.last_painted_quad = painted_quad(w, h, m, data).map(|bounds| (start, self.body.len(), bounds));
    }
}
impl<'a> Device<'a> for Page {
    fn set_soft_mask(&mut self, m: Option<pdf::SoftMask<'a>>) {
        self.approx |= m.is_some()
    }
    fn set_blend_mode(&mut self, b: pdf::BlendMode) {
        self.mode = b
    }
    fn draw_path(&mut self, p: &BezPath, t: Affine, color: &pdf::Paint<'a>, mode: &pdf::PathDrawMode) {
        if self.full() || p.is_empty() {
            return;
        }
        self.flush();
        if !matches!(color, pdf::Paint::Color(_)) {
            self.mark("复杂填充暂以灰色代替".into(), t.transform_rect_bbox(p.bounding_box()));
        }
        let attrs = match mode {
            pdf::PathDrawMode::Fill(f) => {
                format!("{} fill-rule='{}'", self.paint(color, "fill"), if matches!(f, pdf::FillRule::EvenOdd) { "evenodd" } else { "nonzero" })
            }
            pdf::PathDrawMode::Stroke(s) => {
                let dash = s.dash_array.iter().map(ToString::to_string).collect::<Vec<_>>().join(" ");
                format!(
                    "fill='none' {} stroke-width='{}' stroke-dasharray='{dash}' stroke-dashoffset='{}'",
                    self.paint(color, "stroke"),
                    s.line_width.max(0.1),
                    s.dash_offset
                )
            }
        };
        let start = self.body.len();
        let _ = write!(self.body, "<path d='{}' transform='{}' {attrs}/>", p.to_svg(), matrix(t));
        // Tight masks around table rules multiply edge coverage at low zoom.
        // Drop a redundant mask only if the whole painted rectangle fits.
        use figcraft_geom::kurbo::{Cap, PathEl};
        if let pdf::PathDrawMode::Stroke(stroke) = mode
            && stroke.line_cap == Cap::Butt
            && let [PathEl::MoveTo(a), PathEl::LineTo(b)] = p.elements()
            && a != b
        {
            let v = *b - *a;
            let n = figcraft_geom::kurbo::Vec2::new(-v.y, v.x)
                * (0.5 * f64::from(stroke.line_width.max(0.1)) / v.hypot());
            let bounds = [*a + n, *b + n, *b - n, *a - n].map(|point| t * point);
            self.last_painted_quad = Some((start, self.body.len(), bounds));
        }
    }
    fn push_clip_path(&mut self, c: &pdf::ClipPath) {
        self.flush();
        self.serial += 1;
        let n = self.serial;
        let rect = clip_quad(&c.path);
        let duplicate = rect.is_some() && self.clips.iter().flatten().any(|(_, _, r)| *r == rect);
        let active = !self.full() && !duplicate;
        let start = self.body.len();
        if active {
            let rule = if matches!(c.fill, pdf::FillRule::EvenOdd) { "evenodd" } else { "nonzero" };
            let _ = write!(
                self.body,
                "<defs><clipPath id='c{n}'><path d='{}' clip-rule='{rule}'/></clipPath></defs><g clip-path='url(#c{n})'>",
                c.path.to_svg()
            );
        }
        self.clips.push(active.then_some((start, self.body.len(), rect)));
    }
    fn pop_clip_path(&mut self) {
        if let Some(Some((start, content, clip))) = self.clips.pop() {
            self.flush();
            // Remove only wrappers whose entire contents are a single fully covered image or straight stroke.
            if let (Some(r), Some((a, b, bounds))) = (clip, self.last_painted_quad)
                && a == content
                && b == self.body.len()
                && covers(r, bounds)
            {
                self.body.replace_range(start..content, "");
                self.last_painted_quad = Some((start, self.body.len(), bounds));
                return;
            }
            self.body.push_str("</g>")
        }
    }
    fn push_transparency_group(&mut self, o: f32, m: Option<pdf::SoftMask<'a>>, b: pdf::BlendMode) {
        self.approx |= m.is_some();
        let active = (o < 1. || blend(b) != "normal") && !self.full();
        self.groups.push(active);
        if active {
            self.flush();
            let _ = write!(self.body, "<g opacity='{o}' style='mix-blend-mode:{}'>", blend(b));
        }
    }
    fn pop_transparency_group(&mut self) {
        if self.groups.pop() == Some(true) {
            self.flush();
            self.body.push_str("</g>")
        }
    }
    fn draw_glyph(&mut self, g: &Glyph<'a>, t: Affine, gt: Affine, p: &pdf::Paint<'a>, mode: &pdf::GlyphDrawMode) {
        if self.full() || matches!(mode, pdf::GlyphDrawMode::Invisible | pdf::GlyphDrawMode::Clip) {
            return;
        }
        // A Type 3 character procedure can be metrics-only, with visible ink
        // supplied by separate paths. The interpreter advances the text matrix.
        if let Glyph::Type3(glyph) = g {
            let blend = self.mode;
            glyph.interpret(self, t, gt, p);
            self.mode = blend;
            return;
        }
        let m = t * gt;
        let [a, b, c, d, x, y] = m.as_coeffs();
        let size = c.hypot(d) * 1000.;
        if size < 0.01 || !size.is_finite() {
            return;
        }
        let mut unicode = g.as_unicode();
        let mut original = None;
        let mut replacement = None;
        if let Glyph::Outline(o) = g {
            let key = o.font_cache_key();
            let entry = self.embedded.entry(key).or_insert_with(|| {
                let f = o.font_data()?;
                if !f.embedded || f.index != 0 {
                    return None;
                }
                let bytes = f.data.as_ref().as_ref();
                if let Some(name) = f.postscript_name.as_deref() {
                    self.font_names.insert(key, name.to_string());
                }
                let face = crate::pdf_faces::subset(bytes);
                if face.is_none()
                    && self.repairs.len() < 128
                    && let Some(r) = crate::pdf_faces::Repair::new(bytes)
                {
                    self.repairs.insert(key, r);
                }
                face
            });
            let gid = o.glyph_id().to_u32();
            let mapped = match &unicode {
                Some(BfString::Char(c)) => Some(*c),
                Some(BfString::String(s)) if s.chars().count() == 1 => s.chars().next(),
                _ => None,
            };
            if let Some(r) = self.repairs.get_mut(&key)
                && let Some(c) = mapped
            {
                r.record(c, gid);
            }
            if self.ai && mapped.is_some() && o.font_data().is_some_and(|f| f.postscript_name.as_deref().is_some_and(|n| n.contains("AdobeSong"))) {
                replacement = mapped.and_then(ai_fallback);
                original = replacement.map(str::to_owned);
            } else if let Some(subset) = entry {
                if let Some(c) =
                    mapped.filter(|&c| gid != 0 && subset.face.glyph_for(c) == gid).or_else(|| subset.reverse.get(&gid).copied().flatten())
                {
                    unicode = Some(BfString::Char(c));
                    original = Some(subset.face.family.clone());
                } else if mapped.is_some() && !subset.reverse.is_empty() {
                    if let Some(family) = mapped.and_then(if self.ai {ai_fallback} else {latin_fallback}) {
                        if self.ai || self.replace_missing {
                            replacement = Some(family);
                        } else {
                            self.missing_font.get_or_insert_with(|| (self.font_names.get(&key).cloned().unwrap_or_else(|| subset.face.family.clone()),family));
                        }
                    }
                    original = replacement.map(str::to_owned);
                    if original.is_none() { unicode = None; }
                }
            }
        }
        let text = match unicode {
            Some(BfString::Char(c)) => c.to_string(),
            Some(BfString::String(s)) => s,
            None => {
                if let Glyph::Outline(o) = g {
                    let path = o.outline();
                    if !path.is_empty() {
                        self.mark("已保留原字形轮廓，此处不能直接改字".into(), m.transform_rect_bbox(path.bounding_box()));
                        self.draw_path(
                            &path,
                            m,
                            p,
                            &match mode {
                                pdf::GlyphDrawMode::Stroke(st) => pdf::PathDrawMode::Stroke(st.clone()),
                                _ => pdf::PathDrawMode::Fill(pdf::FillRule::NonZero),
                            },
                        );
                        return;
                    }
                }
                self.mark("缺少字符编码，文字可能缺失".into(), Rect::new(x, y - size, x + size, y));
                return;
            }
        };
        if text.is_empty() || text.chars().any(char::is_control) {
            return;
        }
        // Fill-and-stroke PDF text may arrive in two separate passes.
        let key = (x.to_bits(), y.to_bits(), text.clone());
        if let pdf::GlyphDrawMode::Stroke(st) = mode
            && let Some(index) = self.fill_lines.remove(&key)
        {
            let stroke = self.paint(p, "stroke").split(" style=").next().unwrap_or_default().to_owned();
            let width = f64::from(st.line_width) * t.determinant().abs().sqrt();
            if let Some(line) = self.lines.get_mut(index) {
                line.stroke = format!(" {stroke} stroke-width='{width}'");
            }
            return;
        }

        let (face, width) = match g {
            Glyph::Outline(o) => {
                if let Some(family) = original {
                    (format!(r#"font-family="{}""#, xml(&family)), o.advance_width())
                } else {
                    let face = self.fonts.entry(o.font_cache_key()).or_insert_with(|| {
                        let data = o.font_data();
                        let name = data.as_ref().and_then(|f| f.postscript_name.as_deref()).or_else(||self.font_names.get(&o.font_cache_key()).map(String::as_str)).unwrap_or("Helvetica");
                        let name = name.rsplit('+').next().unwrap_or(name).trim_end_matches("-Identity-H");
                        let name = match name {
                            "黑体" | "SimHei,Regular" => "SimHei",
                            _ => name,
                        };
                        let canonical = name.strip_prefix(".PingFang-SC-").map(|style| format!("PingFangSC-{style}"));
                        let name = canonical.as_deref().unwrap_or(name);
                        let family = name.split('-').next().unwrap_or(name).trim_end_matches("PSMT").trim_end_matches("PS");
                        let times = matches!(name, "Times-Roman"|"Times-Italic"|"Times-Bold"|"Times-BoldItalic");
                        let family = times.then(|| ["Times","Times New Roman","Liberation Serif","Noto Serif"].into_iter()
                            .find(|f|figcraft_text::fontdb::find_face(f,"Regular").is_some()).map(str::to_owned)).flatten()
                            .or_else(||figcraft_text::fontdb::postscript_face(name).map(|f|f.0))
                            .or_else(|| super::load::installed_family(family, &figcraft_text::fontdb::family_names()))
                            .unwrap_or_else(|| family.to_owned());
                        let family = if !(family == "Heiti" && !data.as_ref().is_some_and(|f| f.embedded))
                            && figcraft_text::fontdb::has_family(&family)
                            && figcraft_text::fontdb::find_face(&family, "Regular").is_some()
                        {
                            family
                        } else {
                            self.substitutes.insert(o.font_cache_key(), name.chars().take(80).collect());
                            "Noto Sans CJK SC".to_string()
                        };
                        let weight = match name {
                            "Times-Bold" | "Times-BoldItalic" => 700,
                            "PingFangSC-Thin" => 200,
                            "PingFangSC-Ultralight" => 100,
                            "PingFangSC-Light" => 300,
                            "PingFangSC-Medium" => 500,
                            "PingFangSC-Semibold" => 600,
                            _ => data.as_ref().and_then(|f| f.weight).unwrap_or(400),
                        };
                        let style = if matches!(name,"Times-Italic"|"Times-BoldItalic") || data.as_ref().is_some_and(|f| f.is_italic) { "italic" } else { "normal" };
                        format!(r#"font-family="{}" font-weight="{weight}" font-style="{style}""#, xml(&family))
                    });
                    let mut face = face.clone();
                    if self.substitutes.contains_key(&o.font_cache_key()) && o.font_data().is_some_and(|f| f.embedded) {
                        let path = o.outline();
                        let fallback = text.chars().next().and_then(if self.ai {ai_fallback} else {latin_fallback});
                        if !self.ai && let Some(family) = fallback {
                            self.missing_font.get_or_insert_with(|| (self.substitutes[&o.font_cache_key()].clone(),family));
                        }
                        if (self.ai || self.replace_missing) && let Some(family) = fallback {
                            replacement = Some(family);
                            let name=&self.substitutes[&o.font_cache_key()];
                            let weight=if name.contains("Bold"){700}else if name.contains("Light"){300}else{400};
                            face = format!(r#"font-family="{family}" font-weight="{weight}""#);
                        } else if !path.is_empty() {
                            self.mark("已保留原字形轮廓，此处不能直接改字".into(), m.transform_rect_bbox(path.bounding_box()));
                            self.draw_path(
                                &path,
                                m,
                                p,
                                &match mode {
                                    pdf::GlyphDrawMode::Stroke(st) => pdf::PathDrawMode::Stroke(st.clone()),
                                    _ => pdf::PathDrawMode::Fill(pdf::FillRule::NonZero),
                                },
                            );
                            return;
                        }
                    }
                    (face, o.advance_width())
                }
            }
            Glyph::Type3(_) => return,
        };
        let attrs = if let pdf::GlyphDrawMode::Stroke(st) = mode {
            format!("{face} fill='none' {} stroke-width='{}'", self.paint(p, "stroke"), f64::from(st.line_width) * t.determinant().abs().sqrt())
        } else {
            format!("{face} {}", self.paint(p, "fill"))
        };
        let rotated = replacement.is_some() && b > 0. && a.abs() < 0.00001;
        let width = width.unwrap_or(500.) as f64 * if rotated { b } else { a };
        let (along, across) = if rotated { (y,x) } else { (x,y) };
        if let Some(family) = replacement {
            let bounds = m.transform_rect_bbox(Rect::new(0., -180., width.abs().max(size*0.3)*1000./size, 900.));
            self.mark(format!("已替换为 {family}，文字可编辑，请核对"), bounds);
        } else if let Glyph::Outline(o) = g
            && let Some(name) = self.substitutes.get(&o.font_cache_key())
        {
            self.mark(
                format!("字体 {name} → Noto Sans CJK SC，字形或间距可能变化"),
                Rect::new(x, y - size * 0.9, x + width.abs().max(size * 0.3), y + size * 0.18),
            );
        }
        let k = 1000. / size;
        let norm = Affine::new([a * k, b * k, -c * k, -d * k, x, y]);
        self.has_text = true;
        let next = self.lines.len();
        if let Some(l) = self.lines.last_mut() {
            let [_, _, _, _, lx, ly] = l.m.as_coeffs();
            let gap = (along - l.end) / size;
            if l.attrs == attrs
                && (l.size - size).abs() < 0.02
                && (across - if rotated { lx } else { ly }).abs() < size * 0.08
                && (text.trim().is_empty() || along - l.ink_end < size * 0.95)
                && (-0.26..0.56).contains(&gap)
                && (rotated || (a > 0. && b.abs() < 0.00001))
                && l.m.as_coeffs()[..4] == norm.as_coeffs()[..4]
            {
                if gap > 0.16 && !text.starts_with(' ') && !l.text.ends_with(' ') {
                    l.text.push(' ')
                }
                l.text.push_str(&text);
                l.end = along + width;
                if !text.trim().is_empty() { l.ink_end = l.end; }
                if matches!(mode, pdf::GlyphDrawMode::Fill) {
                    self.fill_lines.insert(key, next - 1);
                }
                return;
            }
        }
        if matches!(mode, pdf::GlyphDrawMode::Fill) {
            self.fill_lines.insert(key, next);
        }
        self.lines.push(Line { ink_end: along+width, m: norm, size, attrs, stroke: String::new(), end: along + width, text });
    }
    fn draw_image(&mut self, img: pdf::Image<'a, '_>, m: Affine) {
        if self.full() {
            return;
        }
        self.flush();
        let mut ok = false;
        if u64::from(img.width()) * u64::from(img.height()) > 24000000 {
            self.overflow = true;
            return;
        }
        match img {
            pdf::Image::Raster(r) => r.with_rgba(
                |pixels, alpha| {
                    let (w, h) = (pixels.width(), pixels.height());
                    let mut rgba = Vec::new();
                    for i in 0..w as usize * h as usize {
                        let a = alpha
                            .as_ref()
                            .and_then(|v| {
                                let x = i % w as usize * v.width as usize / w as usize;
                                let y = i / w as usize * v.height as usize / h as usize;
                                v.data.get(y * v.width as usize + x)
                            })
                            .copied()
                            .unwrap_or(255);
                        match &pixels {
                            pdf::ImageData::Rgb(d) => rgba.extend_from_slice(&d.data[i * 3..i * 3 + 3]),
                            pdf::ImageData::Luma(d) => rgba.extend([d.data[i]; 3]),
                        }
                        rgba.push(a);
                    }
                    self.image(w, h, m, &rgba);
                    ok = true;
                },
                None,
            ),
            pdf::Image::Stencil(s) => s.with_stencil(
                |v, p| {
                    if let pdf::Paint::Color(c) = p {
                        let [r, g, b, _] = c.to_rgba().to_rgba8();
                        let rgba = v.data.iter().flat_map(|a| [r, g, b, *a]).collect::<Vec<_>>();
                        self.image(v.width, v.height, m, &rgba);
                        ok = true
                    }
                },
                None,
            ),
        }
        if !ok {
            self.mark("图片解码失败，未导入".into(), m.transform_rect_bbox(Rect::new(0., 0., 1., 1.)));
        }
    }
}

mod ai;

// Some Illustrator headings alternate individual text glyphs and their stroke-only
// paths. Only collapse uniform runs on the same baseline, never across a container.
fn join_ai_letters(doc: &mut figcraft_doc::Document, parent: figcraft_doc::NodeId) -> Result<()> {
    use figcraft_doc::{Node, NodeKind};
    fn letter(n: &Node) -> Option<&figcraft_doc::TextData> {
        let NodeKind::Text(t) = &n.kind else {
            return None;
        };
        let mut chars = t.characters.chars();
        if !matches!(chars.next()?, '\u{3400}'..='\u{9fff}')
            || chars.next().is_some()
            || !t.runs.is_empty()
            || n.transform.as_coeffs()[..4] != [1., 0., 0., 1.]
            || !n.effects.is_empty()
            || (n.width - t.style.font_size).abs() > 0.2
            || !n.visible
        {
            return None;
        }
        Some(t)
    }
    // Illustrator can paint a glyph and then stroke its outline independently.
    // Resolve that pair even for isolated glyphs, before considering text runs.
    fn outline(n: &Node, v: &Node) -> bool {
        let NodeKind::Text(t) = &n.kind else { return false };
        let mut chars = t.characters.chars();
        let Some(ch) = chars.next() else { return false };
        let [a, b, c, d, x, y] = n.transform.as_coeffs();
        let [e, f, g, h, u, w] = v.transform.as_coeffs();
        if chars.next().is_some() || !t.runs.is_empty() || !t.style.font_family.starts_with("PDF-")
            || [a, b, c, d] != [1., 0., 0., 1.] || [e, f, g, h] != [a, b, c, d]
            || !matches!(v.kind, NodeKind::Vector { .. }) || !v.fills.is_empty()
            || n.fills.is_empty() || !n.strokes.is_empty() || v.strokes != n.fills
            || !n.visible || !v.visible || v.opacity != n.opacity || v.blend != n.blend
            || !v.effects.is_empty() || !n.effects.is_empty() || !v.children.is_empty()
            || !v.stroke.dashes.is_empty() || v.stroke.weight >= t.style.font_size * 0.09
        {
            return false;
        }
        let Some(face) = figcraft_text::fontdb::find_face(&t.style.font_family, &t.style.font_style) else { return false };
        let gid = face.glyph_for(ch);
        if gid == 0 { return false; }
        let path = face.outline(gid);
        let bounds = path.bounding_box();
        let scale = t.style.font_size / face.upem;
        let tolerance = (t.style.font_size * 0.012).clamp(0.08, 0.45);
        !path.is_empty()
            && (u - x - bounds.x0 * scale).abs() <= tolerance
            && (v.width - bounds.width() * scale).abs() <= tolerance
            && (v.height - bounds.height() * scale).abs() <= tolerance
            && (w - y - (face.ascent + bounds.y0) * scale).abs() <= t.style.font_size * 0.12
    }
    let original = doc.get(parent)?.children.clone();
    for pair in original.windows(2) {
        let Some(n) = doc.node(pair[0]) else { continue };
        let v = doc.get(pair[1])?;
        if outline(n, v) {
            let props = v.stroke.clone();
            let paints = v.strokes.clone();
            let text = doc.get_mut(pair[0])?;
            text.stroke = props;
            text.strokes = paints;
            doc.remove(pair[1])?;
        }
    }
    let children = doc.get(parent)?.children.clone();
    let mut i = 0;
    while i < children.len() {
        let first = doc.get(children[i])?;
        let Some(text) = letter(first) else {
            i += 1;
            continue;
        };
        let [_, _, _, _, x, y] = first.transform.as_coeffs();
        let mut content = text.characters.clone();
        let mut step = 0.;
        let mut end = i + 1;
        while end < children.len() && end - i < 512 {
            let next = doc.get(children[end])?;
            let Some(t) = letter(next) else { break };
            let [_, _, _, _, u, v] = next.transform.as_coeffs();
            if text.style != t.style
                || next.fills != first.fills
                || first.strokes != next.strokes
                || first.stroke != next.stroke
                || first.opacity != next.opacity
                || first.blend != next.blend
                || (v - y).abs() > 0.15
            {
                break;
            }
            let j = (end - i) as f64;
            if j == 1. {
                step = u - x;
            }
            if !(0.92..=1.56).contains(&(step / first.width)) || (u - x - j * step).abs() > 0.2 {
                break;
            }
            content.push_str(&t.characters);
            end += 1;
        }
        let count = end - i;
        if count < 2 || (count < 3 && first.strokes.is_empty()) {
            i += 1;
            continue;
        }
        let n = doc.get_mut(children[i])?;
        if let NodeKind::Text(t) = &mut n.kind {
            t.style.letter_spacing = figcraft_doc::LetterSpacing::Pixels(step - n.width);
            t.auto_resize = figcraft_doc::TextAutoResize::WidthAndHeight;
            n.width += step * (count - 1) as f64;
            n.name = content.chars().take(48).collect();
            t.characters = content;
        }
        for &id in &children[i + 1..end] {
            doc.remove(id)?;
        }
        i = end;
    }
    // A round-trip through PDF may already have a whole word in the first
    // text object, with a separate embedded Latin subset for the colon.
    let joined = doc.get(parent)?.children.clone();
    for pair in joined.windows(2) {
        let Some(first) = doc.node(pair[0]) else { continue };
        let mark = doc.get(pair[1])?;
        let (NodeKind::Text(text), NodeKind::Text(td)) = (&first.kind, &mark.kind) else { continue };
        let [a, b, c, d, x, y] = first.transform.as_coeffs();
        let [e, f, g, h, mx, my] = mark.transform.as_coeffs();
        if !matches!(td.characters.as_str(), ":" | "：") || !td.runs.is_empty() || !text.runs.is_empty()
            || first.strokes.is_empty() || !first.visible || !first.effects.is_empty() || !mark.visible || !mark.effects.is_empty()
            || [a,b,c,d] != [1.,0.,0.,1.] || [a,b,c,d] != [e,f,g,h]
            || mark.opacity != first.opacity || mark.blend != first.blend || mark.strokes != first.strokes
            || mark.stroke != first.stroke || mark.fills != first.fills || td.style.font_size != text.style.font_size
            || (mx - x - first.width).abs() >= 0.15 || (my - y).abs() >= 0.15
            || !text.characters.chars().all(|ch| matches!(ch, '\u{3400}'..='\u{9fff}'))
        {
            continue;
        }
        let start = text.characters.chars().count();
        if (first.width - text.style.font_size * start as f64).abs() > 0.15 { continue; }
        let run = figcraft_doc::StyleRun { start, end: start + 1, style: td.style.clone() };
        let suffix = td.characters.clone();
        let width = mark.width;
        let n = doc.get_mut(pair[0])?;
        if let NodeKind::Text(t) = &mut n.kind {
            t.characters.push_str(&suffix);
            t.runs.push(run);
            n.width += width;
            n.name = t.characters.chars().take(48).collect();
        }
        doc.remove(pair[1])?;
    }
    Ok(())
}


#[derive(Clone, Copy, PartialEq)]
pub(super) enum Source { Word, Cdr, Pdf, Ai, VectorCraft }

mod vectorcraft;

pub(super) fn import(s: &mut Session, bytes: &[u8], stem: &str, kind: Source, mut x: f64, y: f64) -> Result<Value> {
    let err = |e: String| EngineError::Other(format!("PDF 导入失败 · {e}"));
    if bytes.len() > 128 * 1024 * 1024 {
        return Err(err("文件超过 128 MB".into()));
    }
    let project = (kind == Source::VectorCraft).then(|| vectorcraft::read(bytes)).transpose()
        .map_err(|msg| EngineError::Other(msg.into()))?;
    let bytes = project.as_ref().map_or(bytes, |(pdf, _)| pdf.as_slice());
    let input = craft_pdf::open_slice(bytes, None).map_err(|e| err(e.to_string()))?;
    if input.pages().is_empty() {
        return Err(err("文档没有可导入的页面".into()));
    }
    let ai = kind == Source::Ai;
    let source = if matches!(kind, Source::Pdf | Source::Ai) { figcraft_pdf::source_info::read(&input) } else { None };
    let cache = pdf::InterpreterCache::new();
    let parent = s.page()?;
    let mut doc = s.doc()?.clone();
    let mut ids = Vec::new();
    let mut warnings = Vec::new();
    let mut locations = Vec::new();
    figcraft_text::scan_system_fonts();
    let origin = (x,y);
    let layout = if ai && !s.prefs.pdf_fit_a4 {
        ai::layout(&input).and_then(|mut boards| {
            // Large canvases may store Illustrator coordinates at 1:10.
            // Accept a single scale only when every PDF page confirms it.
            let factor = [1.0, 10.0].into_iter().find(|&scale| {
                boards.iter().zip(input.pages().iter()).all(|(board, page)| {
                    let (w, h) = page.render_dimensions();
                    (board.rect.width() * scale - f64::from(w)).abs() < 1.
                        && (board.rect.height() * scale - f64::from(h)).abs() < 1.
                })
            })?;
            if factor != 1.0 {
                for board in &mut boards {
                    board.rect = Affine::scale(factor).transform_rect_bbox(board.rect);
                }
            }
            Some(boards)
        })
    } else { None };
    if ai && layout.is_none() && input.pages().len()>1 {
        warnings.push("未应用原始画板布局，已按页码排列".to_string());
    }
    // Keep short documents in one strip. Only wrap pages without source coordinates.
    let count = input.pages().len();
    let columns = if count > 100 { (count as f64).sqrt().ceil() as usize } else { count };
    let mut row_y = origin.1;
    let mut row_height = 0.0_f64;
    let mut replace_fonts = None;
    let mut total = 0;
    for (i, page) in input.pages().iter().enumerate() {
        let tx = page.initial_transform(true).to_kurbo();
        let media = tx.transform_rect_bbox(page.media_box().to_kurbo());
        let (w, h) = page.render_dimensions();
        let (w, h) = (f64::from(w), f64::from(h));
        // Compare the original boxes before rounding near-A4 sizes for display.
        let cropped = (media.width() - w).abs() > 0.01 || (media.height() - h).abs() > 0.01;
        let board = layout.as_ref().map(|v| &v[i]);
        let y = if let Some(v) = &layout {
            x = origin.0 + v[i].rect.x0 - v[0].rect.x0;
            origin.1 + v[i].rect.y0 - v[0].rect.y0
        } else {
            if i > 0 && i % columns == 0 {
                x = origin.0;
                row_y += row_height + 64.;
                row_height = 0.;
            }
            row_y
        };
        let (w, h) = if let Some(b) = board {
            (b.rect.width(), b.rect.height())
        } else if (w - 595.).abs() < 1. && (h - 842.).abs() < 1. {
            (595., 842.)
        } else if (h - 595.).abs() < 1. && (w - 842.).abs() < 1. {
            (842., 595.)
        } else {
            (w, h)
        };
        if !(0.1..=100000.).contains(&w) || !(0.1..=100000.).contains(&h) {
            return Err(err("页面尺寸无效".into()));
        }
        let make_ctx = || {
            pdf::Context::new(
                page.initial_transform(true).to_kurbo(),
                page.intersected_crop_box().to_kurbo(),
                &cache,
                input.xref(),
                pdf::InterpreterSettings::default(),
            )
        };
        // Standard Type 1 faces have no embedded program. Resolve the resource
        // by dictionary key, never by a page-global guess or a subset prefix.
        use craft_pdf::syntax::object::{Dict,Name};
        use pdf::CacheKey;
        let mut standard = HashMap::new();
        let mut scope = page.raw().clone();
        for _ in 0..32 {
            if let Some(resources) = scope.get::<Dict<'_>>(b"Resources") {
                if let Some(fonts) = resources.get::<Dict<'_>>(b"Font") {
                    for key in fonts.keys().take(4096) {
                        let Some(font) = fonts.get::<Dict<'_>>(key) else {continue};
                        let Some(name) = font.get::<Name<'_>>(b"BaseFont") else {continue};
                        if name.as_ref().len() <= 128 {
                            standard.insert(font.cache_key(),String::from_utf8_lossy(name.as_ref()).into_owned());
                        }
                    }
                }
                break;
            }
            let Some(parent) = scope.get::<Dict<'_>>(b"Parent") else {break};
            scope=parent;
        }
        let mut dev = Page { font_names: standard, ai, replace_missing: replace_fonts == Some(true), ..Page::default() };
        craft_pdf::interpret_page(page, &mut make_ctx(), &mut dev).map_err(|e| err(e.to_string()))?;
        // Replay only when a missing character table was actually reconstructed.
        let mut repaired = false;
        if !dev.overflow {
            for (key, repair) in std::mem::take(&mut dev.repairs) {
                if let Some(face) = repair.finish() {
                    dev.embedded.insert(key, Some(face));
                    repaired = true;
                }
            }
        }
        if repaired {
            dev = Page { ai, replace_missing: replace_fonts == Some(true), font_names: std::mem::take(&mut dev.font_names), embedded: std::mem::take(&mut dev.embedded), ..Page::default() };
            craft_pdf::interpret_page(page, &mut make_ctx(), &mut dev).map_err(|e| err(e.to_string()))?;
        }
        if kind == Source::Pdf && replace_fonts.is_none() && !dev.overflow
            && let Some((name, family)) = &dev.missing_font
            && let Some(ask) = s.pdf_font_prompt
        {
            let replace = ask(name, family);
            replace_fonts = Some(replace);
            if replace {
                dev = Page { ai, replace_missing: true, font_names: std::mem::take(&mut dev.font_names),
                    embedded: std::mem::take(&mut dev.embedded), ..Page::default() };
                craft_pdf::interpret_page(page, &mut make_ctx(), &mut dev).map_err(|e| err(e.to_string()))?;
            }
        }
        dev.flush();
        // Keep the subset for decoding and positioning. Only switch editable
        // text to an installed cut when both its identity and advances agree.
        let mut locals = HashMap::new();
        for (key, subset) in &dev.embedded {
            let Some(subset) = subset else { continue };
            let ps = subset.face.source_postscript();
            let source = ps.as_deref().and_then(crate::fonts::pdf_source_name)
                .or_else(|| dev.font_names.get(key).and_then(|s| crate::fonts::pdf_source_name(s)));
            if let Some(name) = source {
                doc.plugin_data.entry(crate::fonts::PDF_NAMES.into()).or_default()
                    .insert(subset.face.family.clone(), name.to_owned());
            }
            if kind == Source::Pdf
                && let Some(name) = source
                && let Some((family, style)) = figcraft_text::fontdb::postscript_face(name)
                && let Some(local) = figcraft_text::fontdb::find_face(&family, &style)
                && local.postscript.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(name))
            {
                locals.insert(subset.face.family.clone(), (&subset.face, local));
            }
            crate::pdf_faces::save(&mut doc, &subset.face);
        }
        total += dev.body.len();
        if dev.overflow || total > 256 * 1024 * 1024 {
            return Err(err("页面过于复杂，请拆分后导入".into()));
        }
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{w}" height="{h}">{}</svg>"#,
            dev.body
        );
        let name = board.filter(|b| !b.name.is_empty()).map(|b| b.name.clone()).unwrap_or_else(|| format!("{stem} · {:02}", i + 1));
        let result = figcraft_svg::import_svg_with_notes(&mut doc, svg.as_bytes(), parent, x, y, &name).map_err(|e| err(e.to_string()))?;
        warnings.extend(result.notes.into_iter().map(|n| format!("第 {} 页 · {n}", i + 1)));
        if dev.approx && dev.marks.is_empty() {
            warnings.push(format!("第 {} 页 · 蒙版或复杂绘制效果可能有差异，未能确定具体范围", i + 1));
        }
        if !dev.has_text {
            warnings.push(format!("第 {} 页没有可提取文字", i + 1))
        }
        let id = result.frame;

        if let Some(n) = doc.node_mut(id) {
            n.fills = vec![figcraft_color::Paint::solid(figcraft_color::Color::WHITE)];
            n.clip = true;
        }
        if ai { join_ai_letters(&mut doc, id)?; }
        let mut todo = vec![id];
        while let Some(key) = todo.pop() {
            let Some(n) = doc.node_mut(key) else { continue };
            if let Some((_, scales)) = &project { scales.restore(n); }
            todo.extend(n.children.iter().copied());
            if let NodeKind::Text(td) = &mut n.kind
                && let Some((text, width, spacing)) = dev.tracked.remove(&n.name)
            {
                n.name = text.chars().take(48).collect();
                td.characters = text;
                td.runs.clear();
                td.auto_resize = figcraft_doc::TextAutoResize::WidthAndHeight;
                td.style.letter_spacing = figcraft_doc::LetterSpacing::Pixels(spacing);
                n.width = width;
            }
            if let NodeKind::Text(td) = &mut n.kind
                && let Some((text, width, step, justified)) = dev.paragraphs.remove(&n.name)
            {
                n.name = text.chars().take(48).collect();
                td.characters = text;
                td.runs.clear();
                td.auto_resize = figcraft_doc::TextAutoResize::Height;
                if justified {
                    td.align_h = figcraft_doc::TextAlignH::Justified
                }
                td.style.line_height = LineHeight::Pixels(step);
                n.transform = Affine::translate((0., (n.height - step) * 0.5)) * n.transform;
                n.width = width.max(n.width) + 0.5;
                n.height = figcraft_text::layout(td, Some(n.width), None).height;
            }
            if let NodeKind::Text(td) = &mut n.kind {
                let td: &mut figcraft_doc::TextData = td;
                for style in std::iter::once(&mut td.style).chain(td.runs.iter_mut().map(|r| &mut r.style)) {
                    if let Some((subset, local)) = locals.get(&style.font_family)
                        && td.characters.chars().filter(|c| !c.is_control()).all(|c| {
                            let gid = subset.glyph_for(c);
                            local.has_char(c) && (gid == 0 ||
                                (subset.advance(gid) / subset.upem - local.advance(local.glyph_for(c)) / local.upem).abs() < 0.01)
                        })
                    {
                        style.font_family = local.family.clone();
                        style.font_style = local.style.clone();
                    }
                }
            }
        }
        let (mw, mh) = (media.width(), media.height());
        if !(0.1..=100000.).contains(&mw) || !(0.1..=100000.).contains(&mh) {
            return Err(err("纸张范围无效".into()));
        }

        let fit = !matches!(kind, Source::Cdr | Source::VectorCraft) && s.prefs.pdf_fit_a4;
        let (pw, ph) = if fit {
            (595., 842.)
        } else if cropped {
            (mw, mh)
        } else {
            (w, h)
        };
        let k = if fit { (pw / mw).min(ph / mh) } else { 1. };
        let mut offset = (0., 0.);
        let sheet = if !cropped && fit {
            crate::cmd::arrange::scale_node(&mut doc, id, k)?;
            offset = ((pw - mw * k) * 0.5, (ph - mh * k) * 0.5);
            let children = doc.node(id).unwrap().children.clone();
            for child in children {
                if let Some(n) = doc.node_mut(child) {
                    n.transform = Affine::translate(offset) * n.transform;
                }
            }
            if let Some(n) = doc.node_mut(id) {
                n.width = pw;
                n.height = ph;
                n.transform = Affine::translate((x,y));
            }
            id
        } else if cropped {
            let frame = doc.create(parent, NodeKind::Frame, &name, x, y, pw, ph).map_err(|e| err(e.to_string()))?;
            doc.reparent(id, frame, None).map_err(|e| err(e.to_string()))?;
            crate::cmd::arrange::scale_node(&mut doc, id, k)?;
            if let Some(n) = doc.node_mut(id) {
                n.name = "PDF 可见区域".into();
                n.transform = Affine::translate(((pw - mw * k) * 0.5 - media.x0 * k, (ph - mh * k) * 0.5 - media.y0 * k));
            }
            if let Some(n) = doc.node_mut(frame) {
                n.clip = true;
                n.fills = vec![figcraft_color::Paint::solid(figcraft_color::Color::WHITE)];
            }
            frame
        } else {
            id
        };
        if let Some(raw) = &source && let Some(n) = doc.node_mut(sheet) {
            n.plugin_data.insert(figcraft_pdf::source_info::KEY.into(), raw.clone());
        }
        for (reason, r) in dev.marks {
            let r = r.intersect(Rect::new(0., 0., w, h));
            if r.is_zero_area() {
                continue;
            }
            let note = format!("第 {} 页 · ({:.0}, {:.0}) · {reason}", i + 1, r.x0, r.y0);
            locations.push(json!([note, id.0, r.x0 * k + offset.0, r.y0 * k + offset.1, r.x1 * k + offset.0, r.y1 * k + offset.1]));
            warnings.push(note);
        }
        ids.push(sheet);
        row_height = row_height.max(ph);
        x += pw + 64.;
    }
    *s.doc_mut()? = doc;
    s.set_selection(ids.clone());
    if let Some(w) = warnings.first() {
        s.message = Some(format!("已导入 {} 页 · {w}", ids.len()))
    }
    Ok(json!({"id":ids.last(),"ids":ids,"pages":ids.len(),"warnings":warnings,"pdfLocations":locations}))
}
