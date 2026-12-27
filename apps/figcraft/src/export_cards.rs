use egui::{Align2, Area, Context, Frame, Id, Label, Order, Sense, TextureHandle};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[derive(Clone)]
struct Card {
    path: PathBuf,
    expires: Instant,
    drag_sent: bool,
    thumb: std::sync::Arc<std::sync::OnceLock<Option<Preview>>>,
    size: u64,
}
struct Preview {
    texture: TextureHandle,
    png: Vec<u8>,
    pages: usize,
}
fn thumbnail(ctx: &Context, path: &Path) -> Option<Preview> {
    use image::ImageEncoder as _;
    let mut pages = 0;
    let im = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "pdf" | "ai" => {
            use craft_pdf::raster::{Options, RenderCache, render};
            let data = std::fs::read(path).ok()?;
            let file = craft_pdf::open_slice(&data, None).ok()?;
            pages = file.pages().len();
            let page = file.pages().first()?;
            let (w, h) = page.render_dimensions();
            let scale = 216.0 / w.max(h).max(1.);
            let opts = Options { scale: [scale, scale], background: [255; 4], ..Default::default() };
            let r = render(page, &RenderCache::new(), &Default::default(), &opts).ok()?;
            image::RgbaImage::from_raw(r.width, r.height, r.bytes().to_vec())?
        }
        "svg" => {
            let mut opts = resvg::usvg::Options::default();
            opts.fontdb_mut().load_system_fonts();
            let tree = resvg::usvg::Tree::from_data(&std::fs::read(path).ok()?, &opts).ok()?;
            let size = tree.size();
            let scale = 216.0 / size.width().max(size.height());
            let mut pix = resvg::tiny_skia::Pixmap::new((size.width() * scale).ceil() as u32, (size.height() * scale).ceil() as u32)?;
            pix.fill(resvg::tiny_skia::Color::WHITE);
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pix.as_mut());
            image::RgbaImage::from_raw(pix.width(), pix.height(), pix.take())?
        }
        _ => {
            let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(128 << 20);
            reader.limits(limits);
            reader.decode().ok()?.thumbnail(216, 216).to_rgba8()
        }
    };
    let texture = ctx.load_texture(
        "export",
        egui::ColorImage::from_rgba_unmultiplied([im.width() as usize, im.height() as usize], im.as_raw()),
        Default::default(),
    );
    let mut png = vec![];
    let small = image::imageops::thumbnail(&im, (im.width() / 2).max(1), (im.height() / 2).max(1));
    image::codecs::png::PngEncoder::new(&mut png).write_image(&small, small.width(), small.height(), image::ExtendedColorType::Rgba8).ok()?;
    Some(Preview { texture, png, pages })
}
pub fn show(ctx: &Context, frame: &eframe::Frame, app: &mut super::FigApp) {
    let id = Id::unique("recent_export_cards");
    let now = Instant::now();
    let life = Duration::from_secs(8);
    let mut cards = ctx.data_mut(|d| d.remove_temp::<Vec<Card>>(id)).unwrap_or_default();
    for path in app.ui.recent_exports.drain(..).rev().take(5).collect::<Vec<_>>().into_iter().rev() {
        let Ok(path) = path.canonicalize() else { continue };
        cards.retain(|c| c.path != path);
        let size = path.metadata().map(|m| m.len()).unwrap_or_default();
        let thumb = std::sync::Arc::new(std::sync::OnceLock::new());
        if size <= 64 << 20 {
            let (ctx, path, slot) = (ctx.clone(), path.clone(), thumb.clone());
            let _ = std::thread::Builder::new().name("export-preview".into()).spawn(move || {
                let _ = slot.set(thumbnail(&ctx, &path));
                ctx.request_repaint();
            });
        }
        cards.insert(0, Card { thumb, path, size, expires: now + life, drag_sent: false });
    }
    cards.truncate(5);
    cards.retain(|c| c.expires > now);
    let scale = if cfg!(windows) { ctx.pixels_per_point() } else { ctx.zoom_factor() };
    let mut zones = Vec::new();
    if cards.is_empty() {
        figme_native::sync(frame, &[], scale);
        return;
    }
    let mut dragfile = None;
    Area::new(id.with("area")).order(Order::Foreground).movable(false).anchor(Align2::RIGHT_TOP, [-14., 48.]).show(ctx, |ui| {
        cards.retain_mut(|card| {
            ui.push_id(&card.path, |ui| {
                let mut keep = true;
                let mut dragging = false;
                let p = &card.path;
                let preview = card.thumb.get().and_then(Option::as_ref);
                let r = Frame::window(&ctx.global_style())
                    .show(ui, |ui| {
                        ui.set_width(318.);
                        ui.spacing_mut().item_spacing = egui::vec2(10., 5.);
                        ui.horizontal(|ui| {
                            let name = p.file_name().unwrap_or_default().to_string_lossy();
                            let ext = p.extension().unwrap_or_default().to_string_lossy().to_uppercase();
                            let (rect, preview_handle) = ui.allocate_exact_size(egui::vec2(72., 76.), Sense::click_and_drag());
                            zones.push((preview_handle.rect, p.clone(), preview.map(|v| v.png.as_slice()).unwrap_or_default().to_vec()));
                            dragging = preview_handle.dragged_by(egui::PointerButton::Primary);
                            ui.painter().rect_filled(rect, 6., ui.visuals().faint_bg_color);
                            if let Some(t) = preview {
                                let native = t.texture.size_vec2();
                                let size = native * (66. / native.x).min(70. / native.y);
                                ui.painter().image(
                                    t.texture.id(),
                                    egui::Rect::from_center_size(rect.center(), size),
                                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                                    egui::Color32::WHITE,
                                );
                            } else {
                                ui.painter().text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    &ext,
                                    egui::FontId::proportional(15.),
                                    ui.visuals().text_color(),
                                );
                            }
                            ui.vertical(|ui| {
                                ui.set_width(236.);
                                ui.horizontal(|ui| {
                                    let mut title = name.to_string();
                                    let mut stem = p.file_stem().unwrap_or_default().to_string_lossy().chars().take(60).collect::<String>();
                                    let suffix = p.extension().map(|v| format!(".{}", v.to_string_lossy())).unwrap_or_default();
                                    while !stem.is_empty()
                                        && ui
                                            .painter()
                                            .layout_no_wrap(title.clone(), egui::FontId::proportional(14.), ui.visuals().text_color())
                                            .size()
                                            .x
                                            > 198.
                                    {
                                        stem.pop();
                                        title = format!("{stem}…{suffix}");
                                    }
                                    let title_handle = ui
                                        .add_sized(
                                            [202., 21.],
                                            Label::new(egui::RichText::new(title).size(14.).strong())
                                                .halign(egui::Align::Min)
                                                .truncate()
                                                .sense(Sense::click_and_drag()),
                                        )
                                        .on_hover_text(name.as_ref());
                                    zones.push((title_handle.rect, p.clone(), preview.map(|v| v.png.as_slice()).unwrap_or_default().to_vec()));
                                    dragging |= title_handle.dragged_by(egui::PointerButton::Primary);
                                    if ui.small_button("×").on_hover_text("关闭").clicked() {
                                        keep = false;
                                    }
                                });
                                let pages = preview.filter(|v| v.pages > 1).map(|v| format!(" · {} 页", v.pages)).unwrap_or_default();
                                let size = if card.size >= 1048576 {
                                    format!("{:.1} MB", card.size as f64 / 1048576.)
                                } else {
                                    format!("{:.1} KB", card.size as f64 / 1024.)
                                };
                                ui.label(egui::RichText::new(format!("已导出 · {ext}{pages} · {size}")).size(12.).weak());
                                ui.horizontal(|ui| {
                                    if ui.small_button("打开").clicked() {
                                        #[cfg(windows)]
                                        let program = "explorer.exe";
                                        #[cfg(target_os = "macos")]
                                        let program = "open";
                                        if let Err(e) = std::process::Command::new(program).arg(p).spawn() {
                                            app.toast(e.to_string())
                                        }
                                    }
                                    if ui.small_button("定位").clicked()
                                        && let Err(e) = super::services::reveal(p)
                                    {
                                        app.toast(e.to_string())
                                    }
                                });
                            });
                        });
                    })
                    .response;
                // Never register a drag target over the buttons. A long press alone is not a drag.
                if ctx.input(|i| !i.pointer.primary_down() || i.pointer.primary_pressed()) {
                    card.drag_sent = false;
                }
                if dragging
                    && !card.drag_sent
                    && let Some((pos, current)) = ctx.input(|i| i.pointer.press_origin().zip(i.pointer.interact_pos()))
                    && pos.distance(current) >= 5.0
                {
                    card.drag_sent = true;
                    let rel = (pos - r.rect.min) / r.rect.size();
                    dragfile = Some((p.clone(), preview.map(|v| v.png.clone()), (rel.x.clamp(0., 1.), rel.y.clamp(0., 1.))))
                }
                let hovered = r.contains_pointer();
                let emphasis = ctx.animate_bool_with_time(ui.id().with("export-hover"), hovered, 0.12);
                if emphasis > 0.0 {
                    let mint = if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(64, 245, 189)
                    } else {
                        egui::Color32::from_rgb(0, 181, 128)
                    };
                    let corners = ui.visuals().window_corner_radius;
                    for (width, alpha) in [(4.0, 0.12), (1.6, 1.0)] {
                        ui.painter().rect_stroke(
                            r.rect, corners, egui::Stroke::new(width, mint.gamma_multiply(alpha * emphasis)), egui::StrokeKind::Inside,
                        );
                    }
                }
                if hovered {
                    card.expires = now + life;
                }
                ctx.request_repaint_after(card.expires.saturating_duration_since(now));
                keep
            })
            .inner
        });
    });
    let handles: Vec<_> = zones
        .iter()
        .filter(|(_, p, _)| cards.iter().any(|c| &c.path == p))
        .map(|(r, p, b)| figme_native::Handle { rect: [r.min.x, r.min.y, r.max.x, r.max.y], file: p, icon: b })
        .collect();
    figme_native::sync(frame, &handles, scale);
    ctx.data_mut(|d| d.insert_temp(id, cards));
    if let Some((path, png, hotspot)) = dragfile {
        let icon = drag::Image::Raw(png.unwrap_or_else(|| include_bytes!("../../../assets/app-icon/figcraft-48.png").to_vec()));
        if let Err(e) = drag::start_drag(
            frame,
            drag::DragItem::Files(vec![path]),
            icon,
            |_, _| {},
            drag::Options { hotspot: Some(hotspot), skip_animatation_on_cancel_or_failure: true, ..Default::default() },
        ) {
            app.toast(e.to_string())
        }
    }
}
