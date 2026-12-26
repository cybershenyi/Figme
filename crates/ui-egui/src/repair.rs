mod pixels;
mod providers;
mod service;
mod settings;
use crate::FigApp;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use egui::{Color32, Pos2, Rect, Ui, vec2};
use figcraft_doc::{NodeId, geom};
use image::{Rgba, RgbaImage};
use serde_json::json;
use std::sync::{Arc, mpsc};
type Job = mpsc::Receiver<Result<RgbaImage, String>>;
struct Crop {
    area: geom::Rect,
    src: Arc<RgbaImage>,
    mask: Arc<Vec<bool>>,
    band: i32,
    original: egui::TextureHandle,
    preview: Option<egui::TextureHandle>,
    result: Option<RgbaImage>,
    alpha: Vec<u8>,
}
pub(crate) struct Tool {
    uid: u64,
    page: NodeId,
    id: NodeId,
    doc: Arc<figcraft_doc::Document>,
    quick: bool,
    brush: bool,
    radius: f32,
    path: Vec<(f64, f64)>,
    drawing: bool,
    previous: Option<(geom::Rect, Arc<Vec<bool>>, usize, bool)>,
    crop: Option<Crop>,
    ai: bool,
    settings: settings::Settings,
    prompt: String,
    edge: f32,
    deep: f32,
    strict: bool,
    compare: bool,
    job: Option<Job>,
    error: String,
}
fn png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut c = std::io::Cursor::new(Vec::new());
    img.write_to(&mut c, image::ImageFormat::Png).map_err(|_| "PNG 编码失败")?;
    Ok(c.into_inner())
}
pub fn button(ui: &mut Ui, text: &str, primary: bool, enabled: bool) -> bool {
    let t = crate::theme::Tokens::get(ui.ctx());
    let mut b =
        egui::Button::new(egui::RichText::new(text).color(if primary { t.accent_on } else { t.text })).min_size(vec2(82., 29.)).corner_radius(6);
    if primary {
        b = b.fill(t.accent).stroke(egui::Stroke::new(1., t.accent_strong));
    } else {
        b = b.stroke(egui::Stroke::new(1., t.border_strong));
    }
    ui.add_enabled(enabled, b).clicked()
}
pub fn toggle(app: &mut FigApp) {
    crate::quality::finish(app);
    if app.ui.repair.take().is_some() {
        return;
    }
    let sel = app.session.selection();
    let [id] = sel.as_slice() else {
        app.toast("请先选中一个位图图层");
        return;
    };
    let Ok(ds) = app.session.ds() else { return };
    if !ds
        .doc
        .node(*id)
        .is_some_and(|n| n.visible && !n.locked && n.fills.iter().any(|p| p.visible && matches!(p.kind, figcraft_color::PaintKind::Image(_))))
    {
        app.toast("请先选中一个可编辑的图片图层");
        return;
    }
    begin(app, *id, false);
}

pub fn marquee(app: &mut FigApp) {
    if crate::menus::dev_mode_refuses(app, "image.place") || app.pending_dialog.is_some() {
        return;
    }
    crate::quality::finish(app);
    if app.ui.quality.is_some() || app.ui.repair.as_ref().is_some_and(|s| s.job.is_some()) {
        return;
    }
    let Ok(ds) = app.session.ds() else { return };
    begin(app, ds.page, true);
    app.toast("拖动框选图片区域，按 Esc 取消");
}

fn image_at(app: &FigApp, pos: Pos2) -> Option<NodeId> {
    let ds = app.session.ds().ok()?;
    let hit = app.session.hit_pick(&ds.doc, ds.page, app.to_page(pos), 0., true)?;
    let stack = std::iter::once(hit).chain(ds.doc.ancestors(hit));
    if stack.clone().any(|id| ds.doc.node(id).is_some_and(|n| n.locked || !n.visible)) {
        return None;
    }
    stack.into_iter().find(|&id| ds.doc.node(id).is_some_and(|n| {
        n.fills.iter().any(|p| p.visible && matches!(p.kind, figcraft_color::PaintKind::Image(_)))
    }))
}

fn begin(app: &mut FigApp, id: NodeId, quick: bool) {
    let Ok(ds) = app.session.ds() else { return };
    app.ui.repair = Some(Tool {
        uid: ds.uid,
        page: ds.page,
        id,
        quick,
        doc: ds.doc.clone(),
        brush: false,
        radius: 16.,
        path: vec![],
        drawing: false,
        previous: None,
        crop: None,
        ai: false,
        settings: settings::Settings::new(app),
        prompt: String::new(),
        edge: 50.,
        deep: 0.,
        strict: false,
        compare: false,
        job: None,
        error: String::new(),
    });
}
fn texture(ctx: &egui::Context, img: &RgbaImage) -> egui::TextureHandle {
    ctx.load_texture(
        "repair",
        egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()),
        egui::TextureOptions::LINEAR,
    )
}
impl Tool {
    fn valid(&self, app: &FigApp) -> bool {
        app.session.ds().is_ok_and(|d| d.uid == self.uid && d.page == self.page && Arc::ptr_eq(&d.doc, &self.doc))
    }
    fn capture(&self, ctx: &egui::Context) -> Result<Crop, String> {
        let n = self.doc.node(self.id).ok_or("图片不存在")?;
        let b = self.doc.world_bounds(self.id).ok_or("无效图层")?;
        let img = n
            .fills
            .iter()
            .rev()
            .find_map(|p| {
                if let figcraft_color::PaintKind::Image(i) = &p.kind
                    && p.visible
                {
                    self.doc.images.get(&i.image)
                } else {
                    None
                }
            })
            .ok_or("无可用位图")?;
        let sc = (img.width as f64 / n.width).max(img.height as f64 / n.height) / self.doc.world_transform(self.id).determinant().abs().sqrt();
        let sc = sc.clamp(1., 64.);
        let mut r = geom::Rect::new(self.path[0].0, self.path[0].1, self.path[0].0, self.path[0].1);
        for &(x, y) in &self.path {
            r.x0 = r.x0.min(x);
            r.y0 = r.y0.min(y);
            r.x1 = r.x1.max(x);
            r.y1 = r.y1.max(y);
        }
        if self.brush {
            r = r.inflate(self.radius as f64, self.radius as f64);
        }
        r = r.intersect(b);
        if r.width() * sc < 1. || r.height() * sc < 1. {
            return Err("请在位图内框选".into());
        }
        let size = r.width().max(r.height()) * sc;
        let band = (size * 0.04).round().clamp(4., 32.) as i32;
        let pad = (size * 0.4).clamp(40., 250.) / sc;
        let mut area = r.inflate(pad, pad).intersect(b);
        if let Some((old, _, _, _)) = &self.previous {
            area = area.union(*old);
        }
        area = geom::Rect::new((area.x0 * sc).floor() / sc, (area.y0 * sc).floor() / sc, (area.x1 * sc).ceil() / sc, (area.y1 * sc).ceil() / sc);
        if !sc.is_finite() || area.width() * area.height() * sc * sc > 6000000. || area.width().max(area.height()) * sc > 4096. {
            return Err("选区过大，请分次修复".into());
        }
        let pix = figcraft_render::render_area(&self.doc, &[self.id], area, sc).ok_or("无法读取位图")?;
        let (w, h) = (pix.width(), pix.height());
        let src = RgbaImage::from_raw(w, h, figcraft_render::to_rgba8(&pix)).ok_or("无法读取图像")?;
        let mut mask = vec![false; (w * h) as usize];
        if self.brush {
            let rad = self.radius as f64 * sc;
            let mut last = self.path[0];
            for &(x, y) in &self.path {
                let count = (((x - last.0).hypot(y - last.1) * sc / (rad * 0.5)).ceil() as usize).clamp(1, 8192);
                for k in 1..=count {
                    let t = k as f64 / count as f64;
                    let cx = (last.0 + (x - last.0) * t - area.x0) * sc;
                    let cy = (last.1 + (y - last.1) * t - area.y0) * sc;
                    for v in (cy - rad) as u32..h.min((cy + rad + 1.) as u32) {
                        for u in (cx - rad) as u32..w.min((cx + rad + 1.) as u32) {
                            if (u as f64 - cx).powi(2) + (v as f64 - cy).powi(2) <= rad * rad {
                                mask[(v * w + u) as usize] = true
                            }
                        }
                    }
                }
                last = (x, y);
            }
        } else {
            for (x, y, _) in src.enumerate_pixels() {
                let a = area.x0 + (x as f64 + 0.5) / sc;
                let b = area.y0 + (y as f64 + 0.5) / sc;
                mask[(y * w + x) as usize] = a >= r.x0 && a <= r.x1 && b >= r.y0 && b <= r.y1;
            }
        }
        if let Some((old, m, stride, subtract)) = &self.previous {
            let dx = ((old.x0 - area.x0) * sc).round() as usize;
            let dy = ((old.y0 - area.y0) * sc).round() as usize;
            let mut combined = vec![false; mask.len()];
            for (i, &on) in m.iter().enumerate() {
                let j = (dy + i / stride) * w as usize + dx + i % stride;
                if on && j < mask.len() {
                    combined[j] = !*subtract || !mask[j]
                }
            }
            if *subtract {
                mask = combined
            } else {
                for (v, b) in mask.iter_mut().zip(combined) {
                    *v |= b
                }
            }
        }
        if !src.pixels().zip(&mask).any(|(p, m)| *m && p[3] > 0) {
            return Err("选区内没有可修复像素".into());
        }
        let original = texture(ctx, &src);
        Ok(Crop {
            area: geom::Rect::new(area.x0, area.y0, area.x0 + w as f64 / sc, area.y0 + h as f64 / sc),
            src: Arc::new(src),
            mask: Arc::new(mask),
            band,
            original,
            preview: None,
            result: None,
            alpha: vec![],
        })
    }
    fn start(&mut self) {
        let Some(c) = &self.crop else { return };
        let (tx, rx) = mpsc::channel();
        let src = c.src.clone();
        let mask = c.mask.clone();
        let (url, key, model, prompt, band, ai) =
            (self.settings.url(), self.settings.key(), self.settings.model.clone(), self.prompt.clone(), c.band, self.ai);
        self.error.clear();
        let provider = self.settings.provider;
        self.job = Some(rx);
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let res = if ai { service::edit(&src, &mask, band, provider, url, key, model, prompt) } else { pixels::heal(&src, &mask) };
            let _ = tx.send(res);
        });
        #[cfg(target_arch = "wasm32")]
        let _ = tx.send(Err("请使用桌面版".to_owned()));
    }
    fn apply(&self, app: &mut FigApp) -> Result<(), String> {
        if !self.valid(app) {
            return Err("文档已变化，请重新选择".into());
        }
        let c = self.crop.as_ref().ok_or("请选择区域")?;
        let r = c.area;
        let result = c.result.as_ref().ok_or("尚未生成")?;
        let mut mask = RgbaImage::new(result.width(), result.height());
        if !c.alpha.iter().any(|v| *v > 0) {
            return Err("蒙版已完全透明，请降低融合强度".into());
        }
        for (p, &a) in mask.pixels_mut().zip(&c.alpha) {
            *p = Rgba([255, 255, 255, a]);
        }
        app.run("image.place",json!({"repairSource":self.id,"repairMask":STANDARD.encode(png(&mask)?),"data":STANDARD.encode(png(result)?),"name":if self.ai{"AI 局部编辑"}else{"内容识别填充"},"x":r.x0,"y":r.y0,"width":r.width(),"height":r.height()})).ok_or("未能放置修复图层")?;
        Ok(())
    }
}
pub fn input(app: &mut FigApp, ui: &Ui, resp: &egui::Response) -> bool {
    let Some(mut s) = app.ui.repair.take() else { return false };
    if !s.valid(app) {
        app.toast("文档已变化，已停止修复");
        return true;
    }
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        return true;
    }
    let (pos, down, up) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.pointer.primary_released()));
    if s.job.is_none()
        && let Some(p) = pos
    {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if down && resp.hovered() {
            if s.quick {
                let Some(id) = image_at(app, p) else {
                    app.toast("请在可编辑的位图上开始框选");
                    app.ui.repair = Some(s);
                    return true;
                };
                if s.id != id { s.crop = None; }
                s.id = id;
            }
            let mods = ui.input(|i| i.modifiers);
            s.previous = s.crop.as_ref().filter(|_| mods.shift || mods.alt).map(|c| (c.area, c.mask.clone(), c.src.width() as usize, mods.alt));
            s.path.clear();
            s.crop = None;
            s.drawing = true;
            s.error.clear();
        }
        if s.drawing {
            let pt = app.to_page(p);
            if !s.brush && s.path.len() > 1 {
                s.path.pop();
            }
            if s.path.last() != Some(&(pt.x, pt.y)) {
                s.path.push((pt.x, pt.y));
            }
            if up {
                s.drawing = false;
                match s.capture(ui.ctx()) {
                    Ok(c) => {
                        s.crop = Some(c);
                        if !s.ai && !s.quick {
                            s.start()
                        }
                    }
                    Err(e) if s.quick => {
                        s.path.clear();
                        app.toast(e);
                    }
                    Err(e) => s.error = e,
                }
            }
        }
    }
    app.ui.repair = Some(s);
    true
}
pub fn preview(app: &mut FigApp, ui: &Ui, anchor: Rect) {
    let Some(mut s) = app.ui.repair.take() else { return };
    if !s.valid(app) {
        app.toast("原图或文档已变化，已停止回填");
        return;
    }
    let ctx = ui.ctx();
    let t = crate::theme::Tokens::get(ctx);
    let mut changed = false;
    if let Some(job) = &s.job {
        match job.try_recv() {
            Ok(res) => {
                s.job = None;
                match res {
                    Ok(img) => {
                        if let Some(c) = &mut s.crop {
                            c.result = Some(img);
                            changed = true;
                        }
                    }
                    Err(e) => s.error = e,
                }
            }
            Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(80)),
            Err(_) => {
                s.job = None;
                s.error = "处理已中断".into()
            }
        }
    }
    let busy = s.job.is_some();
    let mut apply = false;
    let mut close = false;
    let mut start = false;
    if s.quick {
        if s.crop.is_some() && let [a, b] = s.path.as_slice() {
            let rect = Rect::from_two_pos(app.to_screen(a.0, a.1), app.to_screen(b.0, b.1));
            let below = rect.bottom() + 78. < anchor.top();
            let at = if below { rect.center_bottom() + vec2(0., 8.) } else { rect.center_top() - vec2(0., 8.) };
            egui::Window::new("选区操作")
                .id(egui::Id::unique("repair_choices"))
                .title_bar(false)
                .auto_sized()
                .pivot(if below { egui::Align2::CENTER_TOP } else { egui::Align2::CENTER_BOTTOM })
                .fixed_pos(at)
                .constrain_to(app.canvas.rect)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if button(ui, "创建内容识别填充", true, true) {
                            s.quick = false;
                            s.start();
                        }
                        if button(ui, "AI 编辑", false, true) {
                            s.quick = false;
                            s.ai = true;
                        }
                        if ui.small_button("×").on_hover_text("取消选区 (Esc)").clicked() { close = true; }
                    });
                });
        }
    } else {
        egui::Window::new("位图修复")
            .id(egui::Id::unique("bitmap_repair_menu"))
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(anchor.center_top() - vec2(0., 12.))
            .default_width(286.)
            .collapsible(false)
            .resizable(false)
            .vscroll(app.canvas.rect.height() < if s.ai { 920. } else { 400. })
            .max_height((app.canvas.rect.height() - 120.).max(140.))
            .show(ctx, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    let mode = s.ai;
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut s.ai, false, "内容识别填充");
                        ui.selectable_value(&mut s.ai, true, "AI 局部编辑");
                    });
                    if mode != s.ai {
                        s.error.clear();
                        if let Some(c) = &mut s.crop {
                            c.result = None;
                            c.preview = None;
                        }
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        let was = s.brush;
                        ui.selectable_value(&mut s.brush, false, "框选");
                        ui.selectable_value(&mut s.brush, true, "涂抹");
                        if was != s.brush {
                            s.path.clear();
                            s.crop = None
                        }
                        if s.brush {
                            ui.label("半径");
                            ui.add(egui::DragValue::new(&mut s.radius).range(1.0..=200.));
                        }
                    });
                    if s.ai {
                        if s.settings.show(ui, app) {
                            s.error.clear();
                        }
                        ui.add(egui::TextEdit::multiline(&mut s.prompt).desired_rows(2).desired_width(266.).hint_text("描述希望修改的内容"));
                        if let Some(c) = &s.crop {
                            ui.horizontal(|ui| {
                                let size = c.original.size_vec2();
                                ui.image((c.original.id(), size * (84. / size.x.max(size.y))));
                                ui.vertical(|ui| {
                                    ui.label(format!("发送范围 {} × {}", c.src.width(), c.src.height()));
                                    ui.small("包含周边背景、蒙版和提示词");
                                });
                            });
                        } else {
                            ui.small("在图上选择区域，检查发送范围后再发送。");
                        }
                        start = button(
                            ui,
                            "发送给模型",
                            true,
                            s.crop.is_some()
                                && !s.prompt.trim().is_empty()
                                && !s.settings.model.trim().is_empty()
                                && s.settings.provider.valid_endpoint(&s.settings.url())
                                && (s.settings.provider == providers::Provider::Custom || !s.settings.key().is_empty()),
                        );
                    } else if s.crop.is_none() {
                        ui.small("框选或涂抹，松手预览。Shift 加选，Option 减选。");
                    } else if s.crop.as_ref().is_some_and(|c| c.result.is_none()) {
                        start = button(ui, "本地填充", true, true);
                    }
                    if s.crop.as_ref().is_some_and(|c| c.result.is_some()) {
                        ui.separator();
                        changed |= ui.add(egui::Slider::new(&mut s.edge, 0.0..=100.).integer().suffix("%").text("边缘融合")).changed();
                        changed |= ui.add(egui::Slider::new(&mut s.deep, 0.0..=100.).integer().suffix("%").text("深度融合")).changed();
                        ui.horizontal(|ui| {
                            changed |= ui.checkbox(&mut s.strict, "仅限选区").changed();
                            ui.checkbox(&mut s.compare, "查看原图");
                        });
                    }
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if s.ai { "等待返图…" } else { "本地修复中…" });
                    });
                }
                if !s.error.is_empty() {
                    ui.label(&s.error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    close = button(ui, "取消", false, true);
                    apply = button(ui, "确定", true, !busy && !start && s.crop.as_ref().is_some_and(|c| c.result.is_some()));
                });
            });
    }
    if close {
        return;
    }
    if start {
        s.start()
    }
    let painter = ui.painter().with_clip_rect(app.canvas.rect);
    if let Some(c) = &mut s.crop
        && let Some(img) = &c.result
    {
        if changed || c.preview.is_none() {
            c.alpha = pixels::weights(&c.mask, img.width() as usize, s.edge, s.deep, s.strict, c.band as f32);
            let mut view = img.clone();
            for (p, a) in view.pixels_mut().zip(&c.alpha) {
                p[3] = (p[3] as u16 * *a as u16 / 255) as u8;
            }
            c.preview = Some(texture(ctx, &view));
        }
        if !s.compare
            && let Some(tex) = &c.preview
        {
            let r = c.area;
            painter.image(
                tex.id(),
                Rect::from_two_pos(app.to_screen(r.x0, r.y0), app.to_screen(r.x1, r.y1)),
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
        }
    } else if let Some(c) = &mut s.crop {
        let tex = c.preview.get_or_insert_with(|| {
            let mut overlay = RgbaImage::new(c.src.width(), c.src.height());
            for (p, m) in overlay.pixels_mut().zip(c.mask.iter()) {
                if *m {
                    *p = Rgba([0, 180, 135, 100]);
                }
            }
            texture(ctx, &overlay)
        });
        let r = c.area;
        painter.image(
            tex.id(),
            Rect::from_two_pos(app.to_screen(r.x0, r.y0), app.to_screen(r.x1, r.y1)),
            Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );
    } else if !s.path.is_empty() {
        let pts: Vec<_> = s.path.iter().map(|&(x, y)| app.to_screen(x, y)).collect();
        if s.brush {
            let radius = app.session.ds().unwrap().view.zoom as f32 * s.radius;
            let color = t.accent.linear_multiply(0.4);
            if pts.len() > 1 {
                painter.add(egui::Shape::line(pts, egui::Stroke::new(radius * 2., color)));
            } else {
                painter.circle_filled(pts[0], radius, color);
            }
        } else {
            let r = Rect::from_two_pos(pts[0], *pts.last().unwrap());
            painter.rect_filled(r, 0, t.accent.linear_multiply(0.1));
            painter.rect_stroke(r, 0, egui::Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
        }
    }
    if apply {
        match s.apply(app) {
            Ok(()) => return,
            Err(e) => s.error = e,
        }
    }
    app.ui.repair = Some(s);
}
