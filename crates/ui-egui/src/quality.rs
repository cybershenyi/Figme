use crate::FigApp;
use base64::Engine as _;
use egui::{Color32, Pos2, Rect, Ui};
use figcraft_doc::{NodeId, geom};
use serde_json::json;

fn label(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::current_code().starts_with("zh") { zh } else { en }
}
pub fn title() -> &'static str {
    label("区域画质", "Region quality")
}
pub(crate) struct Region {
    target: (u64, NodeId),
    start: Option<Pos2>,
    bounds: Option<geom::Rect>,
    source: Option<figcraft_render::Pixmap>,
    texture: Option<egui::TextureHandle>,
    quality: u32,
    grain: u32,
    original: bool,
}
fn target(app: &FigApp) -> Option<(u64, NodeId)> {
    let ds = app.session.ds().ok()?;
    Some((ds.uid, app.session.page().ok()?))
}
pub fn toggle(app: &mut FigApp) {
    if app.ui.quality.is_some() {
        finish(app);
        return;
    }
    app.ui.repair = None;
    {
        app.ui.quality = target(app).map(|target| Region {
            target,
            start: None,
            bounds: None,
            source: None,
            texture: None,
            quality: 70,
            grain: 0,
            original: false,
        });
    }
}
pub fn input(app: &mut FigApp, ui: &Ui, resp: &egui::Response) -> bool {
    let Some(mut state) = app.ui.quality.take() else { return false };
    if Some(state.target) == target(app) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        commit(app, &state);
        return true;
    }
    if Some(state.target) != target(app) {
        return false;
    }
    let (pos, down, up) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.pointer.primary_released()));
    if resp.hovered() || state.start.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    if down && resp.hovered() {
        if !commit(app, &state) {
            app.ui.quality = Some(state);
            return true;
        }
        state.start = pos;
        state.texture = None;
        state.source = None;
        state.bounds = None;
        state.original = false;
    }
    if let (Some(a), Some(b)) = (state.start, pos) {
        let screen = Rect::from_two_pos(a, b).intersect(app.canvas.rect);
        let area = geom::Rect::from_points(app.to_page(screen.min), app.to_page(screen.max)).round();
        state.bounds = Some(area);
        if up {
            state.start = None;
            if area.width() >= 1. && area.height() >= 1. && area.width().max(area.height()) <= 8192. && area.width() * area.height() <= 16000000. {
                state.source = app.session.doc().ok().and_then(|d| figcraft_render::render_area(d, &d.node(state.target.1)?.children, area, 1.));
            }
            if state.source.is_none() {
                app.toast(label("请重新框选较小的有效区域", "Select a smaller valid region").to_string());
                state.bounds = None;
            }
        }
    }
    app.ui.quality = Some(state);
    true
}

fn filtered(src: &figcraft_render::Pixmap, q: u32, grain: u32) -> Option<figcraft_render::Pixmap> {
    let (w, h) = (src.width(), src.height());
    let mut dst = figcraft_render::Pixmap::new(w, h)?;
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for px in src.data().chunks_exact(4) {
        let a = u32::from(px[3]).max(1);
        for c in &px[..3] {
            rgb.push(((u32::from(*c) * 255 + a / 2) / a).min(255) as u8);
        }
    }
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, q as u8).encode(&rgb, w, h, image::ExtendedColorType::Rgb8).ok()?;
    let full = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?.into_rgb8();
    let mut seed = 12345u32;
    for ((p, v), src_px) in dst.data_mut().chunks_exact_mut(4).zip(full.pixels()).zip(src.data().chunks_exact(4)) {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let delta = ((seed >> 24) as i32 - 128) * grain as i32 / 128;
        for i in 0..3 {
            p[i] = (((v[i] as i32 + delta).clamp(0, 255) * src_px[3] as i32 + 127) / 255) as u8;
        }
        p[3] = src_px[3];
    }
    Some(dst)
}
pub fn finish(app: &mut FigApp) {
    if let Some(state) = app.ui.quality.take()
        && Some(state.target) == target(app)
        && !commit(app, &state)
    {
        app.ui.quality = Some(state);
    }
}
fn commit(app: &mut FigApp, state: &Region) -> bool {
    let (Some(r), Some(src)) = (state.bounds, state.source.as_ref()) else { return true };
    let Some(png) = filtered(src, state.quality, state.grain).and_then(|p| figcraft_render::encode_png(&p).ok()) else {
        app.toast("无法生成位图");
        return false;
    };
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    app.run("image.place",json!({"data":data,"name":format!("区域{}%画质",state.quality),"regionQuality":state.quality,"x":r.x0,"y":r.y0,"width":r.width(),"height":r.height()})).is_some()
}
pub fn preview(app: &mut FigApp, ui: &Ui, anchor: Rect) {
    let Some(mut state) = app.ui.quality.take() else { return };
    if Some(state.target) != target(app) {
        return;
    }
    let mut apply = false;
    let mut cancel = false;
    let mut changed = false;
    let ctx = ui.ctx();
    let canvas = app.canvas.rect;
    if let Some(r) = state.bounds {
        let rect = Rect::from_two_pos(app.to_screen(r.x0, r.y0), app.to_screen(r.x1, r.y1));
        let painter = ui.painter().with_clip_rect(canvas);
        if !state.original
            && let Some(tex) = &state.texture
        {
            painter.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)), Color32::WHITE);
        }
        painter.rect_stroke(rect, 0, egui::Stroke::new(1.5, crate::theme::Tokens::get(ctx).accent), egui::StrokeKind::Inside);
    }
    if let Some(src) = state.source.as_ref() {
        egui::Window::new(title())
            .id(egui::Id::unique("quality_preview"))
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(anchor.center_top() - egui::vec2(0., 12.))
            .default_width(244.)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                changed |= ui.add(egui::Slider::new(&mut state.quality, 10..=100).text(label("画质", "Quality")).suffix("%")).changed();
                changed |= ui.add(egui::Slider::new(&mut state.grain, 0..=40).text(label("颗粒", "Grain"))).changed();
                ui.checkbox(&mut state.original, label("查看原图", "Show original"));
                ui.horizontal(|ui| {
                    cancel = crate::repair::button(ui, label("取消", "Cancel"), false, true);
                    apply = crate::repair::button(ui, label("确定", "Apply"), true, true);
                });
            });
        if cancel {
            return;
        }
        if apply && commit(app, &state) {
            return;
        }
        if (changed || state.texture.is_none())
            && let Some(out) = filtered(src, state.quality, state.grain)
        {
            let img = egui::ColorImage::from_rgba_premultiplied([out.width() as usize, out.height() as usize], out.data());
            state.texture = Some(ctx.load_texture("region-preview", img, egui::TextureOptions::LINEAR));
            ctx.request_repaint();
        }
    }
    app.ui.quality = Some(state);
}
