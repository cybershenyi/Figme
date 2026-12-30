//! The vectorize dialog. A superseded preview never writes to the document.
use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc};
use std::time::Duration;

use egui::{Color32, Context, Id, Modal, Rect, Slider, TextureHandle, pos2, vec2};
use figcraft_doc::NodeId;
use figcraft_engine::cmd::image::vectorize::{Prepared, Work};
use serde_json::json;

use crate::{FigApp, widgets};

fn label(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::current_code().starts_with("zh") { zh } else { en }
}

enum Output {
    Preview(figcraft_render::Pixmap),
    Apply(Prepared),
}

struct Running {
    stop: Arc<AtomicBool>,
    percent: Arc<AtomicUsize>,
    receiver: mpsc::Receiver<Result<Output, String>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Dialog {
    source: (u64, u64, NodeId),
    ids: Vec<NodeId>,
    mono: bool,
    colors: u8,
    threshold: u8,
    smoothness: u8,
    detail: u8,
    original: &'static str,
    preview: Option<TextureHandle>,
    refresh_at: Option<f64>,
    running: Option<Running>,
    applying: bool,
    error: Option<String>,
}

pub(crate) fn open(app: &mut FigApp) {
    let Ok(ds) = app.session.ds() else { return };
    let ids = app.session.selection();
    if ids.is_empty() {
        app.toast(label("请先选择图片", "Select an image first"));
        return;
    }
    app.ui.vectorize = Some(Dialog {
        source: (ds.uid, ds.source_revision(), ds.page),
        ids,
        mono: false,
        colors: 8,
        threshold: 50,
        smoothness: 50,
        detail: 50,
        original: "hide",
        preview: None,
        refresh_at: Some(0.0),
        running: None,
        applying: false,
        error: None,
    });
}

impl Dialog {
    fn start(&mut self, app: &FigApp, ctx: &Context, apply: bool) -> Result<(), String> {
        self.running = None;
        self.refresh_at = None;
        self.error = None;
        let ids = if apply { &self.ids[..] } else { &self.ids[..1] };
        let params = json!({
            "ids": ids, "colors": self.colors, "mode": if self.mono { "mono" } else { "color" },
            "detail": f64::from(self.detail) / 100.0, "threshold": f64::from(self.threshold) / 100.0,
            "smoothness": f64::from(self.smoothness) / 100.0, "original": self.original,
        });
        let work = Work::new(&app.session, &params).map_err(|e| e.to_string())?;
        let (tx, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let percent = Arc::new(AtomicUsize::new(0));
        let running = Running { stop: stop.clone(), percent: percent.clone(), receiver };
        let wake = ctx.clone();
        let run = move || {
            let report = |done: f32| {
                percent.store((done * 100.0) as usize, Ordering::Relaxed);
                !stop.load(Ordering::Relaxed)
            };
            let result = if apply { work.process(report).map(Output::Apply) } else { work.preview(report).map(Output::Preview) };
            let _ = tx.send(result.map_err(|e| e.to_string()));
            wake.request_repaint();
        };
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::Builder::new().name("figme-vectorize".into()).stack_size(figcraft_render::RENDER_STACK)
            .spawn(run).map_err(|e| e.to_string())?;
        #[cfg(target_arch = "wasm32")]
        run();
        self.running = Some(running);
        self.applying = apply;
        Ok(())
    }

    fn preview_area(&self, ui: &mut egui::Ui) {
        let size = vec2(ui.available_width(), (ui.ctx().content_rect().height() * 0.25).clamp(80.0, 190.0));
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let color = if ui.visuals().dark_mode { 56 } else { 235 };
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.rect_filled(rect, 0, Color32::from_gray(color));
        for y in 0..(rect.height() / 10.0).ceil() as usize {
            for x in ((y % 2)..(rect.width() / 10.0).ceil() as usize).step_by(2) {
                let tile = Rect::from_min_size(rect.min + vec2(x as f32, y as f32) * 10.0, vec2(10.0, 10.0));
                painter.rect_filled(tile, 0, Color32::from_gray(color + 16));
            }
        }
        if let Some(texture) = &self.preview {
            let size = texture.size_vec2();
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            painter.image(texture.id(), Rect::from_center_size(rect.center(), size * scale), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        let before = (self.mono, self.colors, self.threshold, self.detail, self.smoothness);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.mono, false, label("彩色", "Color"));
            ui.selectable_value(&mut self.mono, true, label("单色", "One color"));
        });
        ui.spacing_mut().slider_width = (ui.available_width() - 145.0).max(60.0);
        if self.mono {
            ui.add(Slider::new(&mut self.threshold, 0..=100).suffix("%").text(label("亮度阈值", "Threshold")));
        } else {
            ui.add(Slider::new(&mut self.colors, 1..=64).text(label("颜色数量", "Colors")));
        }
        ui.add(Slider::new(&mut self.detail, 0..=100).suffix("%").text(label("细节", "Detail")));
        ui.add(Slider::new(&mut self.smoothness, 0..=100).suffix("%").text(label("平滑度", "Smoothing")));
        ui.horizontal_wrapped(|ui| {
            ui.label(label("原图", "Original"));
            ui.selectable_value(&mut self.original, "hide", label("隐藏", "Hide"));
            ui.selectable_value(&mut self.original, "keep", label("保留", "Keep"));
            ui.selectable_value(&mut self.original, "remove", label("移除", "Remove"));
        });
        before != (self.mono, self.colors, self.threshold, self.detail, self.smoothness)
    }
}

pub(crate) fn show(app: &mut FigApp, ctx: &Context) {
    let Some(mut d) = app.ui.vectorize.take() else { return };
    if app.session.ds().map(|ds| (ds.uid, ds.source_revision(), ds.page)).ok() != Some(d.source) {
        app.toast(label("文档已更改，请重新选择图片", "Document changed. Select the images again."));
        return;
    }
    let now = ctx.input(|i| i.time);
    let mut apply = false;
    let mut cancel = false;
    let modal = Modal::new(Id::unique("figme_vectorize")).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 48.0).clamp(130.0, 350.0));
        ui.heading(label("图像矢量化", "Vectorize image"));
        if d.ids.len() > 1 {
            ui.label(format!("{} {} · {}", d.ids.len(), label("张图片", "images"), label("预览第一张", "First image preview")));
        }
        d.preview_area(ui);
        if d.applying {
            let value = d.running.as_ref().map_or(0, |job| job.percent.load(Ordering::Relaxed));
            ui.add(egui::ProgressBar::new(value as f32 / 100.0).show_percentage());
        } else {
            if d.controls(ui) {
                d.running = None;
                d.error = None;
                d.refresh_at = Some(now + 0.12);
            }
            if d.refresh_at.is_some() || d.running.is_some() {
                ui.label(label("正在更新预览…", "Updating preview…"));
            } else if let Some(err) = &d.error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            } else {
                ui.label(label("透明区域显示为棋盘格", "Checkerboard shows transparency"));
            }
        }
        ui.horizontal_wrapped(|ui| {
            cancel = widgets::button(ui, label("取消", "Cancel"), false, true).clicked();
            if !d.applying {
                apply = widgets::button(ui, label("开始矢量化", "Vectorize"), true, true).clicked();
            }
        });
    });
    if cancel || modal.should_close() {
        return;
    }
    if apply || d.refresh_at.is_some_and(|time| now >= time) {
        if let Err(err) = d.start(app, ctx, apply) {
            d.error = Some(err);
            ctx.request_repaint();
        }
    }
    if let Some(time) = d.refresh_at {
        ctx.request_repaint_after(Duration::from_secs_f64((time - now).max(0.0)));
    }
    if let Some(job) = &d.running {
        match job.receiver.try_recv() {
            Ok(Ok(Output::Apply(result))) => {
                if let Err(e) = result.commit(&mut app.session) {
                    app.failed("image.vectorize", &e);
                }
                ctx.request_repaint();
                return;
            }
            Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(45)),
            value => {
                d.running = None;
                d.applying = false;
                match value {
                    Ok(Ok(Output::Preview(pix))) => {
                        let image = egui::ColorImage::from_rgba_premultiplied([pix.width() as usize, pix.height() as usize], pix.data());
                        d.preview = Some(ctx.load_texture("vectorize_preview", image, egui::TextureOptions::LINEAR));
                    }
                    Ok(Err(err)) => { d.preview = None; d.error = Some(err); }
                    _ => d.error = Some(label("矢量化任务中断", "Vectorization interrupted").into()),
                }
                ctx.request_repaint();
            }
        }
    }
    app.ui.vectorize = Some(d);
}
