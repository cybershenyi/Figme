//! Exporting: the Design panel's Export section (a row per export setting with size, suffix,
//! format and its advanced options, PDF print settings, a preview, and "Export N layers"), the
//! page's Export button, and the export actions and print options the Export dialog shares. Every
//! change runs an `export.*` or `file.export*` command.

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::{Align2, Color32, CornerRadius, Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use figcraft_doc::color::ColorProfile;
use figcraft_doc::{
    Document, ExportColorProfile, ExportFormat, ExportSetting, ExportSize, NodeId, NodeKind, PdfImageQuality, PrintSettings, VdCompat,
};
use figcraft_engine::cmd::file::export_jobs;
use serde_json::{Value, json};

use crate::FigApp;
use crate::i18n::{tr, tr_noop, trf, trn};
use crate::icons::{self, Icon};
use crate::right::{common, menu_popup, menu_row, row};
use crate::theme::{Tokens, regular};
use crate::widgets::{self, FIELD_H, FieldEdit, Lead};

/// Re-render the preview at most this often (seconds) while the document changes.
const PREVIEW_REFRESH: f64 = 0.3;
/// Height of the preview box.
const PREVIEW_H: f32 = 160.0;

/// The Export section for the selected layers.
/// What the Export section shows of the selection, kept while the document and the selection
/// stay the same ([`crate::selection_cache`]).
#[derive(Clone)]
struct Exports {
    /// The settings every selected layer has (none when they differ: `mixed`).
    list: Vec<ExportSetting>,
    mixed: bool,
    /// Every selected layer is a text layer.
    text: bool,
    /// The layers an export writes, the first one's preview (one selected layer only), and the
    /// button's label.
    layers: BTreeSet<NodeId>,
    first: Option<NodeId>,
    name: Option<String>,
}

fn exports(doc: &Document, sel: &[NodeId]) -> Exports {
    let shared = common(doc, sel, |n| n.exports.clone());
    let jobs = export_jobs(doc, sel);
    let layers: BTreeSet<NodeId> = jobs.iter().map(|j| j.id).collect();
    Exports {
        mixed: shared.is_none() && sel.len() > 1,
        list: shared.unwrap_or_default(),
        text: sel.iter().all(|i| matches!(doc.node(*i).map(|n| &n.kind), Some(NodeKind::Text(_)))),
        first: jobs.first().map(|j| j.id),
        name: layers.first().and_then(|i| doc.node(*i)).map(|n| n.name.clone()),
        layers,
    }
}

fn svg_values(e: &ExportSetting) -> [bool; 4] {
    [e.contents_only, e.svg_outline_text, e.svg_id_attribute, e.svg_simplify_stroke]
}

fn svg_params([contents, outline, ids, simplify]: [bool; 4]) -> Value {
    json!({"contentsOnly":contents,"svgOutlineText":outline,"svgIdAttribute":ids,"svgSimplifyStroke":simplify})
}

fn apply_svg(e: &mut ExportSetting, prefs: Option<[bool; 4]>) {
    if e.format == ExportFormat::Svg
        && let Some(values) = prefs
    {
        [e.contents_only, e.svg_outline_text, e.svg_id_attribute, e.svg_simplify_stroke] = values;
    }
}

fn pdf_name(name: &str, peers: &[&str]) -> String {
    fn stem(s:&str)->&str{
        let s=s.trim();
        s.get(..s.len().saturating_sub(4)).filter(|_| s.to_ascii_lowercase().ends_with(".pdf")).unwrap_or(s).trim_end()
    }
    let s=stem(name);
    let prefix=s.trim_end_matches(|c:char| c.is_ascii_digit());
    let suffix=&s[prefix.len()..];
    let base=prefix.trim_end_matches([' ', '·', '.', '-', '_', '–', '—', '　']);
    let series=peers.iter().any(|v|{
        let other=stem(v);
        other.strip_prefix(prefix).is_some_and(|t| t!=suffix && t.len()<=3 && t.parse::<u16>().is_ok())
    });
    let mut parts = base.rsplit(['-', '_', '.']);
    let year = |s: &str| s.chars().rev().take_while(char::is_ascii_digit).count() == 4;
    let date_part = parts.next().is_some_and(|part| year(part) ||
        (matches!(part.parse::<u8>(), Ok(1..=12)) && parts.next().is_some_and(year)));
    let clean=if !suffix.is_empty() && suffix.len()<=3 && !base.is_empty() && !date_part &&
        (base!=prefix || (series && !base.chars().last().is_some_and(|c|c.is_ascii_digit()))) {base} else {s};
    let safe=figcraft_engine::cmd::file::safe_file_name(clean);
    let safe=safe.trim_matches([' ','.']);
    format!("{}.pdf",if safe.is_empty() {"Frames"} else {safe})
}

#[test]
fn personal_pdf_names(){
    assert_eq!(pdf_name("设计 · 01",&[]),"设计.pdf");
    assert_eq!(pdf_name("方案_002.PDF",&[]),"方案.pdf");
    assert_eq!(pdf_name("作品01",&["作品02"]),"作品.pdf");
    assert_eq!(pdf_name("报告2026",&[]),"报告2026.pdf");
    assert_eq!(pdf_name("2026-12-13",&[]),"2026-12-13.pdf");
}

#[derive(Clone, Copy, PartialEq)]
enum ExportAction { Ai, VectorCraft }

impl ExportAction {
    fn label(self, cn: bool) -> &'static str {
        match self {
            Self::Ai if cn => "AI（PDF 兼容）",
            Self::Ai => "AI (PDF compatible)",
            Self::VectorCraft => "VectorCraft (.vectorcraft)",
        }
    }

    fn note(self, cn: bool) -> &'static str {
        match (self, cn) {
            (Self::Ai, true) => "AI 采用 PDF 兼容格式，部分文字可能转曲，不含原生 AI 图层。",
            (Self::Ai, false) => "PDF content only. Text may be outlined. No native AI layers.",
            (_, true) => "需安装 VectorCraft，通过 PDF 转换，文字可能转曲。",
            (_, false) => "Requires VectorCraft. Converted via PDF, text may be outlined.",
        }
    }
}

fn extra_titles(cn: bool) -> (&'static str, &'static str) {
    if cn { ("导出 AI（PDF 兼容）", "导出 VectorCraft 工程") }
    else { ("Export AI (PDF compatible)", "Export VectorCraft project") }
}

fn merged_pdf(app: &mut FigApp, ui: &mut Ui, doc: &Document, sel: &[NodeId], extra: Option<ExportAction>) {
    let cn = crate::i18n::current_code().starts_with("zh");
    let title = if cn { "合并导出 PDF" } else { "Merge to PDF" };
    ui.add_space(12.);
    ui.separator();
    ui.strong(if cn { "导出画板" } else { "Export frames" });
    let key = ui.scope_id().with(("editable_pdf", app.session.ds().ok().map(|d| d.uid)));
    let mut order = ui.data(|d| d.get_temp::<Vec<NodeId>>(key)).unwrap_or_default();
    if order.len() != sel.len() || order.iter().any(|i| !sel.contains(i)) {
        order = sel.to_vec();
        order.sort_by(|a, b| {
            let a = doc.world_bounds(*a).unwrap_or_default();
            let b = doc.world_bounds(*b).unwrap_or_default();
            a.y0.total_cmp(&b.y0).then(a.x0.total_cmp(&b.x0))
        });
    }
    if order.len() > 1 {
        let label = if cn { format!("页序 · {} 个画板", order.len()) } else { format!("Page order · {} frames", order.len()) };
        egui::CollapsingHeader::new(label).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(166.).show(ui, |ui| {
                let mut swap = None;
                for (index, id) in order.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(index > 0, egui::Button::new("↑")).clicked() {
                            swap = Some((index, index - 1));
                        }
                        if ui.add_enabled(index + 1 < order.len(), egui::Button::new("↓")).clicked() {
                            swap = Some((index, index + 1));
                        }
                        if let Some(n) = doc.node(*id) {
                            let name = format!("{}. {}", index + 1, n.name);
                            ui.label(widgets::elide(ui, &name, ui.available_width())).on_hover_text(name);
                        }
                    });
                }
                if let Some((a, b)) = swap {
                    order.swap(a, b);
                }
            });
        });
    }
    ui.data_mut(|d| d.insert_temp(key, order.clone()));
    let mut compact = ui.data(|d| d.get_temp::<bool>(key.with("compact"))).unwrap_or(true);
    let source = figcraft_engine::source_info::common(doc, &order);
    let omit_key = key.with(("omit", source.is_some(), sel));
    let mut omit = ui.data(|d| d.get_temp::<bool>(omit_key)).unwrap_or(source.is_none());
    if ui.checkbox(&mut compact, if cn {"优化 PDF 体积（推荐）"} else {"Optimize PDF size (recommended)"})
    .on_hover_text(if cn {"使用高质量 JPEG 压缩图片，减小文件体积，不影响文字和矢量图形的清晰度。"}else{"Lossy high-quality JPEG compression for images. Text and vector graphics remain sharp."}).changed(){
        ui.data_mut(|d| d.insert_temp(key.with("compact"), compact));
    }
    if let Some(info) = source {
        let mut keep = !omit;
        if ui.checkbox(&mut keep, if cn {"保留原 PDF 元数据"} else {"Keep original PDF metadata"}).changed(){
            omit = !keep;
            ui.data_mut(|d| d.insert_temp(omit_key,omit));
        }
        ui.collapsing(if cn {"查看原信息（可能含作者姓名）"} else {"View original fields (may include names)"}, |ui|{
            for (k,v) in info {
                let label = if cn {match k.as_str(){
                  "Creator"=>"创建工具","Producer"=>"编码软件","Author"=>"作者","Title"=>"标题",
                  "Keywords"=>"关键词","Subject"=>"主题","CreationDate"=>"创建时间","ModDate"=>"修改时间",_=>continue
                }} else { &k };
                ui.label(format!("{label}  {v}"));
            }
        });
    } else if ui.checkbox(&mut omit, if cn {"不包含文档元数据"} else {"Omit document metadata"}).changed(){
        ui.data_mut(|d| d.insert_temp(omit_key,omit));
    }
    widgets::note(ui, if cn { "PDF 每个画板一页，保留可编辑文字" } else { "PDF · One frame per page · Editable text" }, Tokens::get(ui.ctx()).text_secondary);
    let pdf_clicked = wide_button(ui, title);
    #[cfg(not(target_arch = "wasm32"))]
    if sel.len() == 2 && doc.kind.is_design() && !app.services.downloads()
        && sel.iter().all(|id| doc.node(*id).is_some_and(|n| n.width == 466. && n.height == 466.))
    {
        if wide_button(ui, tr("Watchface resource ZIP (HWHD09)")) {
            crate::dialogs::begin_watchface(app);
        }
        widgets::note(ui, tr("ACTIVE + AOD resources only, not an installable HWT."), Tokens::get(ui.ctx()).text_secondary);
    }
    let ai = extra == Some(ExportAction::Ai);
    let vc = extra == Some(ExportAction::VectorCraft);
    if pdf_clicked || ai || vc {
        save_frames(app,doc,sel,order,ai,vc,compact,omit);
    }
}

pub(crate) fn frame_shortcut(app: &mut FigApp, format: &str) {
    let Ok(ds) = app.session.ds() else { return };
    let doc = ds.doc.clone();
    let ids = app.session.selection().to_vec();
    if ids.is_empty() || !ids.iter().all(|id| doc.node(*id).is_some_and(|n| n.visible && matches!(n.kind, NodeKind::Frame))) {
        app.toast(tr("Select frames"));
        return;
    }
    let mut order = ids.clone();
    order.sort_by(|a,b| {
        let a = doc.world_bounds(*a).unwrap_or_default();
        let b = doc.world_bounds(*b).unwrap_or_default();
        a.y0.total_cmp(&b.y0).then(a.x0.total_cmp(&b.x0))
    });
    save_frames(app,&doc,&ids,order,format=="ai",format=="vectorcraft",true,true);
}

fn save_frames(app: &mut FigApp,doc: &Document,sel: &[NodeId],order: Vec<NodeId>,ai:bool,vc:bool,compact:bool,omit:bool) {
        let cn = crate::i18n::current_code().starts_with("zh");
        let title = if cn { "合并导出 PDF" } else { "Merge to PDF" };
        let (ai_title, vc_title) = extra_titles(cn);
        let title = if vc { vc_title } else if ai { ai_title } else { title };
        let suffix = if vc { "vectorcraft" } else if ai { "ai" } else { "pdf" };
        let names:Vec<_>=sel.iter().filter_map(|id|doc.node(*id).map(|n|n.name.as_str())).collect();
        let filename=pdf_name(names.first().copied().unwrap_or("Frames"),&names);
        let filename = if ai || vc { format!("{}-Figme.{suffix}", filename.trim_end_matches(".pdf")) } else { filename };
        let mut params = json!({"ids":order,"compact":!ai && compact,"omitMetadata":ai || omit});
        if app.services.downloads() {
            if let Some(data) = app.run("file.exportFramesPdf", params) {
                app.download(&filename, &data);
            }
        } else {
            app.pick_export(title, &filename, &[suffix], move |app, path| {
                if (ai || vc) && !path.extension().is_some_and(|e| e.eq_ignore_ascii_case(suffix)) {
                    app.toast(if cn { format!("请使用 .{suffix} 扩展名") } else { format!("Use the .{suffix} extension") });
                    return;
                }
                params["path"] = json!(path.to_string_lossy());
                if app.run("file.exportFramesPdf", params).is_some() {
                    app.toast(trf("Exported {name}", &[("name", &path.to_string_lossy())]));
                }
            });
        }

}

pub fn section(app: &mut FigApp, ui: &mut Ui, doc: &Arc<Document>, sel: &[NodeId]) {
    let t = Tokens::get(ui.ctx());
    let ids = sel.to_vec();
    let Exports { mut list, mixed, text, layers, first, name } =
        crate::selection_cache::cached(ui.ctx(), "exports", doc, sel, &[], || exports(doc, sel));
    for setting in &mut list {
        apply_svg(setting, app.session.prefs.svg_choices);
    }
    let tip = if mixed { tr("Replace mixed export settings") } else { tr("Add export setting") };
    let quick = if crate::i18n::current_code().starts_with("zh") { "极速导出 · PNG 1×" } else { "Quick export · PNG 1×" };
    let frames = !sel.is_empty() && sel.iter().all(|id| doc.node(*id).is_some_and(|n| n.visible && matches!(n.kind, NodeKind::Frame)));
    let menu = frames && !app.services.downloads();
    let cn = crate::i18n::current_code().starts_with("zh");
    let (action, _) = widgets::section_header_resp(ui, tr("Export"), &[(Icon::QuickExport, quick), (Icon::Plus, tip)], list.is_empty());
    if action == Some(0) {
        quick_png(app);
        return;
    }
    // Multi-artboard conversions apply to this selection as a whole. Keep them
    // out of portable, per-layer presets used by other editors.
    let key = ui.scope_id().with(("frame_formats", app.session.ds().ok().map(|d| d.uid), &ids));
    let mut formats: Vec<Option<ExportAction>> = if menu {
        ui.data(|d| d.get_temp(key)).unwrap_or_default()
    } else { Vec::new() };
    formats.resize(list.len(), None);
    if action == Some(1) {
        if mixed {
            app.set_props(&ids, json!({"exports": [ExportSetting::default()]}));
        } else {
            app.run("export.add", json!({"ids": ids}));
        }
    }
    if mixed {
        widgets::note(ui, tr("Click + to replace mixed content"), t.text_secondary);
    }
    let preview_idx_id = Id::unique("export_preview_index");
    let mut preview_idx: usize = ui.data(|d| d.get_temp(preview_idx_id)).unwrap_or(0);
    let mut extra = None;
    let mut removed = None;
    let mut regular = Vec::new();
    for (i, e) in list.iter().enumerate() {
        if setting_row(app, ui, &ids, i, e, text, doc.color_profile, menu, &mut formats[i], &mut removed) {
            preview_idx = i;
        }
        if let Some(choice) = formats[i] {
            widgets::note(ui, choice.note(cn), t.text_secondary);
            let (ai, vc) = extra_titles(cn);
            if wide_button(ui, if choice == ExportAction::Ai { ai } else { vc }) {
                extra = Some(choice);
            }
        } else {
            regular.push(i);
        }
    }
    if let Some(i) = removed { formats.remove(i); }
    if menu { ui.data_mut(|d| d.insert_temp(key, formats)); }
    if !list.is_empty() && regular.is_empty() {
        merged_pdf(app, ui, doc, sel, extra);
        return;
    }
    let Some(first) = first else { if frames { merged_pdf(app, ui, doc, sel, extra); }return };
    // The preview is of one asset: a multi-selection still exports, without one.
    if sel.len() == 1 && regular.len() == list.len() {
        preview(app, ui, doc, first, &list, &mut preview_idx);
    }
    ui.data_mut(|d| d.insert_temp(preview_idx_id, preview_idx));
    let label = match (layers.len(), name) {
        (1, Some(name)) => trf("Export {name}", &[("name", &name)]),
        (k, _) => trn("Export {n} layers", k, &[]),
    };
    if wide_button(ui, &label) {
        if regular.len() == list.len() {
            export_layers(app, sel, false);
        } else if regular.len() == 1 && sel.len() == 1 {
            let e = &list[regular[0]];
            if let Some(job) = figcraft_engine::cmd::file::jobs_for([(first, vec![e.clone()])], doc).first() {
                save_one(app, sel, e, job.file.rsplit('/').next().unwrap_or(&job.file));
            }
        } else {
            export_files(app, json!({"ids": sel, "settingIndices": regular}));
        }
    }
    if frames { merged_pdf(app, ui, doc, sel, extra); }
}

/// One export setting: size (typed or picked; images only, SVG and PDF are vector), suffix,
/// format, advanced options and remove; a PDF's print settings or a JPG's quality under it. `text`: every layer in
/// `ids` is a text layer; `file`: the document's color profile. Returns whether the user
/// interacted with this row (to focus its preview).
#[allow(clippy::too_many_arguments)]
fn setting_row(app: &mut FigApp, ui: &mut Ui, ids: &[NodeId], i: usize, e: &ExportSetting, text: bool, file: ColorProfile,
    menu: bool, choice: &mut Option<ExportAction>, removed: &mut Option<usize>) -> bool {
    let cn = crate::i18n::current_code().starts_with("zh");
    let mut active = false;
    row(ui, 32.0, |ui| {
        // Tighter spacing so the advanced options and remove buttons fit beside the fields.
        ui.spacing_mut().item_spacing.x = 4.0;
        let (format_w, button, gap) = (54.0, 22.0, ui.spacing().item_spacing.x);
        if choice.is_none() {
            let size_w = e.format.is_raster().then_some(52.0);
            let suffix_w = (ui.available_width() - size_w.map_or(0.0, |w| w + gap) - format_w - button * 2.0 - gap * 3.0).max(32.0);
            if let Some(size_w) = size_w {
                let presets: Vec<String> =
                    ExportSize::SCALES.iter().map(|value| ExportSize::Scale { value: *value }.label()).chain(["512w".into(), "512h".into()]).collect();
                if let Some(s) = widgets::combo_field(ui, Id::unique(("export_size", i)), &e.size.label(), size_w, &presets)
                    && ExportSize::parse(&s) != Some(e.size)
                {
                    app.run("export.update", json!({"ids": ids, "index": i, "size": s}));
                    active = true;
                }
            }
            if let Some(sfx) = widgets::text_field(ui, Id::unique(("export_suffix", i)), &e.suffix, suffix_w, tr("Suffix"))
                && sfx != e.suffix
            {
                app.run("export.update", json!({"ids": ids, "index": i, "suffix": sfx}));
                active = true;
            }
        }
        let mut resp = if let Some(action) = *choice {
            widgets::dropdown(ui, action.label(cn), ui.available_width() - button - gap, None)
        } else {
            widgets::dropdown(ui, e.format.label(), format_w, None)
        };
        if choice.is_none() && let Some(tip) = format_tip(e.format) {
            resp = resp.on_hover_text(tip);
        }
        menu_popup(&resp).show(|ui| {
            for f in ExportFormat::ALL {
                let item = menu_row(ui, f.label(), "", 0.0, |_, _, _| {});
                let item = match format_tip(f) {
                    Some(tip) => item.on_hover_text(tip),
                    None => item,
                };
                if item.clicked() {
                    let mut params =
                        if f == ExportFormat::Svg { app.session.prefs.svg_choices.map(svg_params).unwrap_or(json!({})) } else { json!({}) };
                    params["ids"] = json!(ids);
                    params["index"] = json!(i);
                    *choice = None;
                    params["format"] = json!(f.ext());
                    app.run("export.update", params);
                    active = true;
                    ui.close();
                }
            }
            if menu {
                for action in [ExportAction::Ai, ExportAction::VectorCraft] {
                    if action == ExportAction::VectorCraft && !cfg!(target_os = "macos") { continue; }
                    if menu_row(ui, action.label(cn), "", 0., |_, _, _| {}).on_hover_text(action.note(cn)).clicked() {
                        *choice = Some(action);
                        active = true;
                        ui.close();
                    }
                }
            }
        });
        if choice.is_none() {
            let more = icons::button(ui, Icon::Dots, button, false, tr("Export settings"));
            if more.clicked() {
                active = true;
            }
            egui::Popup::from_toggle_button_response(&more)
                .id(Id::unique(("export_more", i)))
                .width(216.0)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    if let Some(mut params) = advanced_options(ui, e, text, file) {
                        params["ids"] = json!(ids);
                        params["index"] = json!(i);
                        if e.format == ExportFormat::Svg
                            && let Ok(updated) = figcraft_engine::cmd::file::export_setting("export.update", e.clone(), &params)
                        {
                            let choices = svg_values(&updated);
                            if let Some(map) = params.as_object_mut()
                                && let Value::Object(all) = svg_params(choices)
                            {
                                map.extend(all);
                            }
                            if app.run("export.update", params).is_some() {
                                app.session.prefs.svg_choices = Some(choices);
                                app.save_prefs();
                            }
                        } else {
                            app.run("export.update", params);
                        }
                        active = true;
                    }
                });
        }
        if icons::button(ui, Icon::Minus, button, false, tr("Remove export setting")).clicked() {
            if app.run("export.remove", json!({"ids": ids, "index": i})).is_some() { *removed = Some(i); }
        }
    });
    if choice.is_some() { return active; }
    if e.format == ExportFormat::Pdf {
        print_row(app, ui, ids, i, &e.print);
    }
    if e.format == ExportFormat::Jpg && quality_row(app, ui, ids, i, e.quality()) {
        active = true;
    }
    active
}

/// A JPG setting's quality: a field from 1 to 100 (`quality`, the setting's own made safe). A typed
/// value or a finished scrub sets it, rounded and clamped, as one step. Returns whether it changed.
fn quality_row(app: &mut FigApp, ui: &mut Ui, ids: &[NodeId], i: usize, quality: u8) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut changed = false;
    row(ui, 26.0, |ui| {
        widgets::label(ui, tr("Quality"), t.text_secondary);
        let w = (ui.available_width() - 4.0).max(48.0);
        if let Some(FieldEdit::Set(v) | FieldEdit::Scrub(v, true)) =
            widgets::number_field(ui, Id::unique(("export_quality", i)), Lead::Named(tr("Quality")), Some(f64::from(quality)), "", w, 1.0)
            && let Some(q) = clamp_quality(v)
            && q != quality
        {
            app.run("export.update", json!({"ids": ids, "index": i, "quality": q}));
            changed = true;
        }
    });
    changed
}

/// A typed or scrubbed quality as the setting takes it: a whole number from 1 to 100 (None for
/// what isn't a number).
fn clamp_quality(v: f64) -> Option<u8> {
    v.is_finite().then(|| v.round().clamp(1.0, 100.0) as u8)
}

/// What a format's short label doesn't say ("XML" is an Android Vector Drawable), for its tooltip.
pub(crate) fn format_tip(f: ExportFormat) -> Option<&'static str> {
    match f {
        ExportFormat::VectorDrawable => Some(tr("Android Vector Drawable")),
        _ => None,
    }
}

/// The Android Vector Drawable compatibility modes, as the advanced options list them.
/// Best effort approximates what the format can't draw (with a warning), exact only leaves it out
/// (with a warning), ignore leaves it out silently.
const VD_COMPAT: [(VdCompat, &str); 3] =
    [(VdCompat::BestEffort, tr_noop("Best effort")), (VdCompat::Exact, tr_noop("Exact only")), (VdCompat::Ignore, tr_noop("Ignore unsupported"))];

/// The PDF image qualities, as the advanced options list them.
const PDF_QUALITY: [(PdfImageQuality, &str); 3] =
    [(PdfImageQuality::Low, tr_noop("Low")), (PdfImageQuality::Medium, tr_noop("Medium")), (PdfImageQuality::High, tr_noop("High"))];

/// A setting's advanced options: ignore overlapping layers (`contentsOnly`), include bounding box
/// for text layers (and for any setting that has it on, so it can be turned off); for SVG outline
/// text, the id attribute and simplified strokes; for XML (Android Vector Drawable) the id attribute
/// (as `android:name`) and the compatibility mode; for PDF the image quality; for PNG, JPG and WebP
/// the color profile (`file` is the document's). Returns the changed option as command params.
fn advanced_options(ui: &mut Ui, e: &ExportSetting, text: bool, file: ColorProfile) -> Option<Value> {
    let mut out = None;
    let mut option = |ui: &mut Ui, key: &str, on: bool, label: &str| {
        if widgets::checkbox(ui, on, label) {
            out = Some(json!({ key: !on }));
        }
    };
    option(ui, "contentsOnly", e.contents_only, tr("Ignore overlapping layers"));
    if text || e.include_bounding_box {
        option(ui, "includeBoundingBox", e.include_bounding_box, tr("Include bounding box"));
    }
    if e.format == ExportFormat::Svg {
        option(ui, "svgOutlineText", e.svg_outline_text, tr("Outline text"));
        option(ui, "svgIdAttribute", e.svg_id_attribute, tr("Include id attribute"));
        option(ui, "svgSimplifyStroke", e.svg_simplify_stroke, tr("Simplify stroke"));
    }
    if e.format == ExportFormat::VectorDrawable {
        option(ui, "svgIdAttribute", e.svg_id_attribute, tr("Include id attribute"));
        ui.add_space(4.0);
        widgets::label(ui, tr("Compatibility"), Tokens::get(ui.ctx()).text_secondary);
        for (mode, label) in VD_COMPAT {
            let on = e.vd_compat == mode;
            if widgets::radio(ui, on, tr(label)) && !on {
                out = Some(json!({"vdCompat": mode.key()}));
            }
        }
    }
    if e.format == ExportFormat::Pdf {
        ui.add_space(4.0);
        widgets::label(ui, tr("Image quality"), Tokens::get(ui.ctx()).text_secondary);
        for (q, label) in PDF_QUALITY {
            let on = e.pdf_quality == q;
            if widgets::radio(ui, on, tr(label)) && !on {
                out = Some(json!({"pdfQuality": q.key()}));
            }
        }
    }
    if e.format.is_raster() {
        ui.add_space(4.0);
        widgets::label(ui, tr("Color profile"), Tokens::get(ui.ctx()).text_secondary);
        for p in ExportColorProfile::ALL {
            let on = e.color_profile == p;
            if widgets::radio(ui, on, &color_profile_label(p, file)) && !on {
                out = Some(json!({"colorProfile": p.key()}));
            }
        }
    }
    out
}

/// How the advanced options name an export color profile: "Same as file (Display P3)" names the
/// profile of `file`, the document's.
fn color_profile_label(p: ExportColorProfile, file: ColorProfile) -> String {
    match p {
        ExportColorProfile::SameAsFile => trf("Same as file ({profile})", &[("profile", &file.label())]),
        p => p.resolve(file).label().to_string(),
    }
}

/// A PDF setting's print settings: a summary row that opens them.
fn print_row(app: &mut FigApp, ui: &mut Ui, ids: &[NodeId], i: usize, p: &PrintSettings) {
    let t = Tokens::get(ui.ctx());
    row(ui, 26.0, |ui| {
        let open_id = Id::unique(("export_print", i));
        let open = egui::Popup::is_id_open(ui.ctx(), open_id);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), FIELD_H), Sense::click());
        if resp.hovered() || open {
            ui.painter().rect_filled(r, CornerRadius::same(5), t.hover);
        }
        let label = ui.painter().layout(print_summary(p), regular(11.0), t.text_secondary, r.width() - 32.0);
        ui.painter().galley(pos2(r.min.x + 8.0, r.center().y - label.size().y / 2.0), label, t.text_secondary);
        icons::paint(ui.painter(), Rect::from_center_size(pos2(r.max.x - 12.0, r.center().y), vec2(14.0, 14.0)), Icon::Dots, t.icon_secondary);
        egui::Popup::from_toggle_button_response(&resp.on_hover_text(tr("PDF print settings")))
            .id(open_id)
            .width(216.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                if let Some(next) = print_options(ui, Id::unique(("export_print_fields", i)), p) {
                    let mut params = print_params(&next);
                    params["ids"] = json!(ids);
                    params["index"] = json!(i);
                    app.run("export.update", params);
                }
            });
    });
}

/// "3 mm bleed, crop marks, CMYK" (or "RGB, no bleed").
fn print_summary(p: &PrintSettings) -> String {
    let mut parts = Vec::new();
    if p.bleed() > 0.0 {
        parts.push(trf("{length} bleed", &[("length", &PrintSettings::length_label(p.bleed()))]));
    }
    if p.crop_marks {
        parts.push(tr("crop marks").to_string());
    }
    if p.bleed_marks && p.bleed() > 0.0 {
        parts.push(tr("bleed marks").to_string());
    }
    parts.push(match (p.cmyk, p.writes_output_intent()) {
        (true, true) => tr("CMYK with its profile").to_string(),
        (true, false) => "CMYK".to_string(),
        _ => "RGB".to_string(),
    });
    if p.bleed() <= 0.0 && !p.marks() {
        parts.push(tr("no bleed").to_string());
    }
    let s = parts.join(", ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or(s)
}

/// PDF print options: bleed (typed with a unit: "3 mm", "0.125 in", "9 pt"; anything else keeps
/// the bleed), crop and bleed marks, CMYK colour and, with CMYK, its profile embedded as the
/// output intent. Returns the options when one changed.
pub(crate) fn print_options(ui: &mut Ui, id: Id, p: &PrintSettings) -> Option<PrintSettings> {
    let t = Tokens::get(ui.ctx());
    let mut next = *p;
    ui.horizontal(|ui| {
        widgets::label(ui, tr("Bleed"), t.text_secondary);
        let w = (ui.available_width() - 4.0).max(48.0);
        if let Some(b) = widgets::text_field(ui, id.with("bleed"), &PrintSettings::length_label(p.bleed()), w, "0 mm")
            .and_then(|v| PrintSettings::parse_length(&v))
            .filter(|b| *b <= PrintSettings::MAX_BLEED)
        {
            next.bleed = b;
        }
    });
    for (on, label) in [(&mut next.crop_marks, tr("Crop marks")), (&mut next.bleed_marks, tr("Bleed marks")), (&mut next.cmyk, tr("CMYK colour"))] {
        if widgets::checkbox(ui, *on, label) {
            *on = !*on;
        }
    }
    if next.cmyk && widgets::checkbox(ui, next.output_intent, tr("Embed CMYK profile")) {
        next.output_intent = !next.output_intent;
    }
    // Turning CMYK off drops its profile too.
    if p.cmyk && !next.cmyk {
        next.output_intent = false;
    }
    if p.bleed_marks && p.bleed() <= 0.0 {
        widgets::label(ui, tr("Bleed marks need a bleed"), t.text_secondary);
    }
    (next != *p).then_some(next)
}

/// Print options as command params (`bleed`, `cropMarks`, `bleedMarks`, `cmyk`, `outputIntent`).
pub(crate) fn print_params(p: &PrintSettings) -> Value {
    json!({"bleed": p.bleed(), "cropMarks": p.crop_marks, "bleedMarks": p.bleed_marks, "cmyk": p.cmyk, "outputIntent": p.writes_output_intent()})
}

/// `file.export` params for `setting`: its size, format and options (PDF: its print options).
pub(crate) fn setting_params(setting: &ExportSetting) -> Value {
    let mut params = serde_json::to_value(setting).unwrap_or_else(|_| json!({}));
    if let Value::Object(m) = &mut params {
        m.remove("print");
        m.remove("suffix");
        if setting.format == ExportFormat::Pdf
            && let Value::Object(p) = print_params(&setting.print)
        {
            m.extend(p);
        }
    }
    params
}

/// The rendered preview, cached per layer, preview-affecting options, and document revision.
#[derive(Clone)]
struct PreviewTex {
    id: NodeId,
    format: ExportFormat,
    contents_only: bool,
    include_bounding_box: bool,
    revision: u64,
    at: f64,
    tex: Option<egui::TextureHandle>,
}

fn setting_short_label(i: usize, e: &ExportSetting) -> String {
    if e.format.is_raster() { format!("{}: {} {}", i + 1, e.size.label(), e.format.label()) } else { format!("{}: {}", i + 1, e.format.label()) }
}

/// A "Preview" disclosure row; open, it shows the layer as the active export setting exports it.
fn preview(app: &mut FigApp, ui: &mut Ui, doc: &Document, id: NodeId, settings: &[ExportSetting], preview_idx: &mut usize) {
    let t = Tokens::get(ui.ctx());
    let mut open = app.ui.export_thumb;
    let active_idx = if settings.is_empty() { 0 } else { (*preview_idx).min(settings.len() - 1) };
    *preview_idx = active_idx;
    let setting = settings.get(active_idx).cloned().or_else(|| doc.node(id).and_then(|n| n.exports.first()).cloned()).unwrap_or_default();
    row(ui, 28.0, |ui| {
        let selector_w = if settings.len() > 1 { 80.0 } else { 0.0 };
        let toggle_w = (ui.available_width() - selector_w).max(40.0);
        let (r, resp) = ui.allocate_exact_size(vec2(toggle_w, FIELD_H), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(r, CornerRadius::same(5), t.hover);
        }
        let rtl = crate::widgets::rtl(ui);
        let icon = match (open, rtl) {
            (true, _) => Icon::Chevron,
            (false, false) => Icon::ChevronRight,
            (false, true) => Icon::ChevronLeft,
        };
        let x = |at: f32| crate::widgets::flip_x(rtl, r, at);
        icons::paint(ui.painter(), Rect::from_center_size(pos2(x(r.min.x + 8.0), r.center().y), vec2(12.0, 12.0)), icon, t.icon_secondary);
        let align = if rtl { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
        ui.painter().text(pos2(x(r.min.x + 20.0), r.center().y), align, tr("Preview"), regular(11.0), t.text);
        if resp.clicked() {
            open = !open;
        }
        if settings.len() > 1 {
            let resp = widgets::dropdown(ui, &setting_short_label(active_idx, &setting), selector_w - 4.0, None);
            menu_popup(&resp).show(|ui| {
                for (i, s) in settings.iter().enumerate() {
                    if crate::right::menu_check(ui, i == active_idx, &setting_short_label(i, s), "") {
                        *preview_idx = i;
                        ui.close();
                    }
                }
            });
        }
    });
    app.ui.export_thumb = open;
    if !open {
        return;
    }
    let revision = app.session.ds().map(|d| d.revision).unwrap_or(0);
    let now = ui.input(|i| i.time);
    let cache_id = Id::unique("export_preview_tex");
    let cached: Option<PreviewTex> = ui.data(|d| d.get_temp(cache_id));
    let same_opts = |c: &PreviewTex| {
        c.id == id && c.format == setting.format && c.contents_only == setting.contents_only && c.include_bounding_box == setting.include_bounding_box
    };
    let stale = cached.as_ref().is_none_or(|c| !same_opts(c) || c.revision != revision);
    let due = cached.as_ref().is_none_or(|c| !same_opts(c) || now - c.at >= PREVIEW_REFRESH);
    let tex = match cached {
        Some(c) if !stale || !due => {
            if stale {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(PREVIEW_REFRESH));
            }
            c.tex
        }
        _ => {
            let px = ui.available_width() * ui.ctx().pixels_per_point();
            // The preview leaves out what the export does (fills hidden from exports).
            let tex = crate::assets_panel::thumbnail_for_setting(ui.ctx(), &doc.for_export(), id, &setting, px);
            ui.data_mut(|d| {
                d.insert_temp(
                    cache_id,
                    PreviewTex {
                        id,
                        format: setting.format,
                        contents_only: setting.contents_only,
                        include_bounding_box: setting.include_bounding_box,
                        revision,
                        at: now,
                        tex: tex.clone(),
                    },
                )
            });
            tex
        }
    };
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, PREVIEW_H + 8.0), Sense::hover());
    // The section's margins: 16 in from the left, 8 from the right — not 16 on both sides.
    let frame = Rect::from_min_max(pos2(r.min.x + widgets::PAD, r.min.y), pos2(r.max.x - widgets::PAD_RIGHT, r.max.y - 8.0));
    widgets::checker(&ui.painter().with_clip_rect(frame), frame, 8.0);
    ui.painter().rect_stroke(frame, CornerRadius::same(4), Stroke::new(1.0, t.border), StrokeKind::Inside);
    if let Some(tex) = tex {
        let [tw, th] = tex.size().map(|v| v.max(1) as f32);
        // Fit the box, never past the texture's own pixels.
        let k = ((frame.width() - 16.0) / tw).min((frame.height() - 16.0) / th).min(1.0 / ui.ctx().pixels_per_point().max(0.5)).max(0.0);
        let img = Rect::from_center_size(frame.center(), vec2(tw * k, th * k));
        ui.painter().image(tex.id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
}

/// A full-width outlined button row; true when clicked.
pub(crate) fn wide_button(ui: &mut Ui, label: &str) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut clicked = false;
    row(ui, 40.0, |ui| {
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(w, FIELD_H), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(r, CornerRadius::same(5), t.hover);
        }
        ui.painter().rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, t.border_strong), StrokeKind::Inside);
        // One line inside the button: a long layer name ends with an ellipsis and shows in full on
        // hover (#1650).
        let shown = widgets::elide(ui, &label.replace(['\r', '\n'], " "), w - 16.0);
        let galley = ui.painter().layout_no_wrap(shown.clone(), regular(11.0), t.text);
        ui.painter().galley(r.center() - galley.size() / 2.0, galley, t.text);
        crate::a11y::button(&resp, label);
        let resp = if shown == label { resp } else { resp.on_hover_text(label) };
        clicked = resp.clicked();
    });
    clicked
}

/// Export `ids` with their export settings (`assets`: the Inspect tab's assets in and under them):
/// one file through a save dialog, several into a folder.
pub(crate) fn export_layers(app: &mut FigApp, ids: &[NodeId], assets: bool) {
    let jobs = match app.session.doc() {
        Ok(doc) if assets => figcraft_engine::devinspect::asset_jobs(doc, ids),
        Ok(doc) => export_jobs(doc, ids),
        Err(_) => return,
    };
    match jobs.as_slice() {
        [] => {}
        // The suggested name keeps only the file's own name (a layer's folders apply to folders).
        [one] => save_one(app, &[one.id], &one.setting, one.file.rsplit('/').next().unwrap_or(&one.file)),
        _ => export_files(app, json!({"ids": ids, "assets": assets})),
    }
}

/// Run `file.exportLayers` with `params` into a folder the user picks. No folders in the browser,
/// and it lets a page start one download at a time: the files arrive together as one zip (#969).
pub(crate) fn export_files(app: &mut FigApp, params: Value) {
    export_files_if(app, params, |_, _| true);
}

/// [`export_files`], written only when `still` holds just before writing (after the folder is
/// picked): what was confirmed may have changed while the picker was open. `still` may bring the
/// parameters up to date with the file as it is then.
pub(crate) fn export_files_if(app: &mut FigApp, mut params: Value, still: impl FnOnce(&mut FigApp, &mut Value) -> bool + 'static) {
    let layout = params.get("layout").is_some();
    if !layout && let Some(choices) = app.session.prefs.svg_choices {
        params["svgChoices"] = svg_params(choices);
    }
    if app.services.downloads() {
        if !still(app, &mut params) {
            return;
        }
        let name = format!("{}.zip", app.session.doc().map_or("Export", |d| d.name.as_str()));
        params["zip"] = json!(true);
        if let Some(r) = app.run("file.exportLayers", params)
            && app.download(&name, &r)
        {
            exported_toast(app, &r, layout);
        }
        return;
    }
    app.pick_export_folder(tr("Export"), move |app, dir| {
        if !still(app, &mut params) {
            return;
        }
        params["dir"] = json!(dir.to_string_lossy());
        if let Some(r) = app.run("file.exportLayers", params) {
            exported_toast(app, &r, layout);
        }
    });
}

/// What a `file.exportLayers` result `r` wrote. With a `layout`, the layers the engine's file
/// limit left out come first; Android Vector Drawables say what they changed or left out.
fn exported_toast(app: &mut FigApp, r: &Value, layout: bool) {
    let files = r["files"].as_array().map_or(&[][..], Vec::as_slice);
    let left_out = if layout { r["skipped"].as_u64().unwrap_or(0) as usize } else { 0 };
    let changed = files.iter().any(|f| f["warnings"].as_array().is_some_and(|w| !w.is_empty()));
    app.toast(if left_out > 0 {
        trn("{n} layers were left out: too many files for one export", left_out, &[])
    } else if changed {
        trn("Exported {n} files; some content was changed or left out", files.len(), &[])
    } else {
        trn("Exported {n} files", files.len(), &[])
    });
}

/// Export `ids` together as one file with `setting`, through a save dialog suggesting `file`.
pub(crate) fn save_one(app: &mut FigApp, ids: &[NodeId], setting: &ExportSetting, file: &str) {
    save_one_if(app, ids, setting, file, |_| true);
}

/// [`save_one`], written only when `still` holds just before writing (after the file is picked):
/// what was confirmed may have changed while the save dialog was open.
pub(crate) fn save_one_if(app: &mut FigApp, ids: &[NodeId], setting: &ExportSetting, file: &str, still: impl FnOnce(&mut FigApp) -> bool + 'static) {
    let ext = setting.format.ext();
    let mut chosen = setting.clone();
    apply_svg(&mut chosen, app.session.prefs.svg_choices);
    let mut params = setting_params(&chosen);
    params["ids"] = json!(ids);
    if app.services.downloads() {
        if !still(app) {
            return;
        }
        if let Some(r) = app.run("file.export", params)
            && app.download(file, &r)
        {
            app.toast(trf("Exported {name}", &[("name", &file)]));
        }
        return;
    }
    app.pick_export(tr("Export"), file, &[ext], move |app, p| {
        if !still(app) {
            return;
        }
        params["path"] = json!(p.to_string_lossy());
        if let Some(r) = app.run("file.export", params) {
            let name = p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
            // Android Vector Drawables say what they changed or left out.
            app.toast(match r["warnings"].as_array().map_or(0, Vec::len) {
                0 => trf("Exported {name}", &[("name", &name)]),
                n => trn("Exported {name}; {n} kinds of content were changed or left out", n, &[("name", &name)]),
            });
        }
    });
}

/// The file name a one-off export of `ids` suggests: the first layer's name (or `fallback`) with
/// the setting's suffix.
pub(crate) fn suggested_name(doc: &Document, ids: &[NodeId], setting: &ExportSetting, fallback: &str) -> String {
    let name = ids.first().and_then(|i| doc.node(*i)).map_or(fallback, |n| n.name.as_str());
    format!("{name}{}.{}", setting.file_suffix(), setting.format.ext())
}

/// The page's Export section: the whole page as one PNG.
pub fn page_section(app: &mut FigApp, ui: &mut Ui, doc: &Document, page: NodeId) {
    widgets::section_header(ui, tr("Export"), &[], false);
    if wide_button(ui, tr("Export page as PNG")) {
        let all: Vec<NodeId> = doc.node(page).map(|p| p.children.clone()).unwrap_or_default();
        let setting = ExportSetting::default();
        let page_name = doc.node(page).map_or(tr("Page"), |p| p.name.as_str());
        let file = format!("{page_name}.{}", setting.format.ext());
        save_one(app, &all, &setting, &file);
    }
}

fn quick_target(doc: &Document, page: NodeId, selection: &[NodeId]) -> Option<NodeId> {
    let frame = |id| doc.node(id).is_some_and(|n| n.visible && matches!(n.kind, NodeKind::Frame));
    let Some(&first) = selection.first() else {
        let mut frames = doc.node(page)?.children.iter().copied().filter(|id| frame(*id));
        let only = frames.next()?;
        return frames.next().is_none().then_some(only);
    };
    std::iter::once(first).chain(doc.ancestors(first)).find(|&id| {
        frame(id) && selection.iter().all(|&other| other == id || doc.is_ancestor(id, other))
    })
}

fn write_quick_png(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    use std::io::{ErrorKind, Write};
    let mut stem = figcraft_engine::cmd::file::safe_file_name(name.trim());
    while stem.len() > 220 { stem.pop(); }
    if stem.to_ascii_lowercase().ends_with(".png") { stem.truncate(stem.len() - 4); }
    if stem.trim_matches(['.', ' ']).is_empty() { stem = "Frame".into(); }
    for i in 1..=10000 {
        let file = if i == 1 { format!("{stem}.png") } else { format!("{stem} ({i}).png") };
        let path = dir.join(file);
        match std::fs::File::create_new(&path) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
            Ok(mut out) => {
                if let Err(e) = out.write_all(bytes) {
                    drop(out);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

pub(crate) fn quick_png(app: &mut FigApp) {
    use base64::Engine as _;
    if figcraft_engine::file_access::automated() || app.pending_dialog.is_some() { return; }
    let Ok(ds) = app.session.ds() else { return };
    let ids = if ds.selection.len() > 1 && ds.selection.iter().all(|&id| {
        ds.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Frame))
    }) {
        ds.selection.iter().copied().filter(|&id| ds.doc.node(id).is_some_and(|n| n.visible)).collect::<Vec<_>>()
    } else {
        quick_target(&ds.doc, ds.page, &ds.selection).into_iter().collect()
    };
    if ids.is_empty() {
        app.toast("请选中可见画板或同一画板内的图层");
        return;
    }
    let total = ids.len();
    let dir = app.ui.last_export_dir.clone().filter(|d| d.is_dir()).unwrap_or_else(std::env::temp_dir);
    let mut saved = 0;
    for id in ids {
        let Some(name) = app.session.ds().ok().and_then(|ds| ds.doc.node(id).map(|n| n.name.clone())) else { continue };
        let Some(data) = app.run("file.export", json!({"ids":[id],"format":"png","scale":1.0})) else { continue };
        let Some(bytes) = data["data"].as_str()
            .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
            .filter(|b| b.starts_with(b"\x89PNG\r\n\x1a\n")) else {
            app.toast("未生成有效的 PNG 图片");
            continue;
        };
        match write_quick_png(&dir, &name, &bytes) {
            Ok(path) => {
                app.ui.recent_exports.push(path);
                saved += 1;
            }
            Err(e) => app.toast(format!("极速导出失败，{e}")),
        }
    }
    if total > 1 {
        app.toast(format!("极速导出完成，已保存 {saved}/{total} 张 PNG"));
    }
}
