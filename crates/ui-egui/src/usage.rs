//! Keep file-system and process queries off the UI thread.
use crate::{
    FigApp,
    a11y::Tip,
    theme::{Tokens, regular},
};
use egui::{Align2, Rect, Sense, Ui};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
pub fn width(rect: Rect) -> f32 {
    if rect.width() >= 900. && !cfg!(target_arch = "wasm32") { if cfg!(target_os = "macos") { 282. } else { 184. } } else { 0. }
}
#[derive(Default)]
struct Sample {
    started: Option<Instant>,
    busy: bool,
    path: Option<String>,
    size: Option<u64>,
    rss: Option<u64>,
}
#[cfg(target_os = "macos")]
fn rss() -> Option<u64> {
    let out = std::process::Command::new("/bin/ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok()?;
    std::str::from_utf8(&out.stdout).ok()?.trim().parse::<u64>().ok()?.checked_mul(1024)
}
#[cfg(not(target_os = "macos"))]
fn rss() -> Option<u64> {
    None
}
fn units(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.2} GB", n as f64 / 1073741824.)
    } else if n >= 1 << 20 {
        format!("{:.1} MB", n as f64 / 1048576.)
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}
pub fn draw(app: &FigApp, ui: &mut Ui, r: Rect, t: &Tokens) {
    let current = app.session.ds().ok().and_then(|ds| ds.path.clone());
    let id = ui.scope_id().with("stats");
    let state = ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Sample>>>(id).clone());
    let Ok(mut data) = state.lock() else { return };
    let period = Duration::from_secs(3);
    if !data.busy && (data.path != current || data.started.is_none_or(|x| x.elapsed() >= period)) {
        data.started = Some(Instant::now());
        data.busy = true;
        let slot = state.clone();
        let path = current.clone();
        let ctx = ui.ctx().clone();
        if std::thread::Builder::new()
            .name("figme-usage".into())
            .spawn(move || {
                let size = path.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len());
                let memory = rss();
                if let Ok(mut data) = slot.lock() {
                    data.path = path;
                    data.size = size;
                    data.rss = memory;
                    data.busy = false;
                }
                ctx.request_repaint();
            })
            .is_err()
        {
            data.busy = false;
        }
    }
    ui.ctx().request_repaint_after(period);
    let zh = crate::i18n::current_code().starts_with("zh");
    let painter = ui.painter().with_clip_rect(r);
    let field = |left: f32, title: &str, value: Option<u64>, empty: &str| {
        let at = |offset| egui::pos2(left + offset, r.center().y);
        let color = t.text_secondary;
        let label = painter.text(at(0.), Align2::LEFT_CENTER, title, regular(11.), color);
        let start = label.width() + 6.;
        if let Some(n) = value {
            let text = units(n);
            if let Some((number, unit)) = text.split_once(' ') {
                // egui bundles Hack as the first monospace face on both desktop platforms.
                let digits = painter.text(at(start), Align2::LEFT_CENTER, number, egui::FontId::monospace(11.), color);
                painter.text(at(start + digits.width() + 3.), Align2::LEFT_CENTER, unit, regular(11.), color);
            }
        } else {
            painter.text(at(start), Align2::LEFT_CENTER, empty, regular(11.), color);
        }
    };
    if !app.ui.home && app.session.ds().is_ok() {
        let empty = if current.is_none() {
            "—"
        } else if data.path == current {
            "—"
        } else {
            "…"
        };
        let size = if current.is_some() && data.path == current { data.size } else { None };
        let saved = current.is_some() && app.session.ds().is_ok_and(|d| !d.is_dirty());
        let status = match (zh,saved) {(true,true)=>"已保存",(true,false)=>"未保存",(false,true)=>"Saved",_=>"Unsaved"};
        painter.text(egui::pos2(r.left(),r.center().y),Align2::LEFT_CENTER,status,regular(11.),t.text_secondary);
        field(r.left()+60., if zh { "文件" } else { "File" }, size, empty);
    }
    if let Some(n) = data.rss {
        if !app.ui.home && app.session.ds().is_ok() {
            painter.circle_filled(egui::pos2(r.right() - 100., r.center().y), 1.5, t.text_secondary);
        }
        field(r.right() - 89., "RAM", Some(n), "");
    }
    drop(data);
    ui.interact(r, id, Sense::hover()).tip(if zh {
        "文件为上次保存的大小，RAM 为 Figme 进程的常驻内存"
    } else {
        "Last saved file size and Figme resident memory"
    });
}
