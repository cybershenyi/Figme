//! Figme releases are independent of the upstream installer.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};
const DAY: Duration = Duration::from_secs(86400);
const API: &str = "https://api.github.com/repos/cybershenyi/Figme/releases/latest";

fn version(tag: &str) -> Option<[u32; 3]> {
    let mut fields = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut n = [0; 3];
    for part in &mut n {
        let token = fields.next()?;
        if !token.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *part = token.parse().ok()?;
    }
    fields.next().is_none().then_some(n)
}

fn candidate(data: &serde_json::Value, current: &str) -> Option<String> {
    if data["draft"] != false || data["prerelease"] != false {
        return None;
    }
    let tag = data["tag_name"].as_str()?;
    (version(tag)? > version(current)?).then(|| tag.to_owned())
}

fn latest() -> Option<String> {
    let agent: ureq::Agent =
        ureq::Agent::config_builder().https_only(true).max_redirects(0).timeout_global(Some(Duration::from_secs(10))).build().into();
    let mut res = agent.get(API).header("User-Agent", "Figme-release-check").call().ok()?;
    let data = res.body_mut().with_config().limit(1024 * 1024).read_json().ok()?;
    // Beta build numbers are independent of the stable version.
    candidate(&data, match option_env!("FIGME_BETA_VERSION") { Some(v) => v, None => env!("CARGO_PKG_VERSION") })
}

// Atomic across concurrent windows and launches. Only claim when foregrounded.
fn claim(dir: &Path, tag: &str) -> bool {
    let Some([major, minor, patch]) = version(tag) else { return false };
    fs::create_dir_all(dir).is_ok() && fs::File::create_new(dir.join(format!("{major}.{minor}.{patch}"))).is_ok()
}

pub struct Notice {
    dir: PathBuf,
    next: Instant,
    rx: Option<mpsc::Receiver<Option<String>>>,
    pending: Option<String>,
    open: Option<String>,
}

impl Notice {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir: dir.join("ReleaseNotices"), next: Instant::now() + Duration::from_secs(4), rx: None, pending: None, open: None }
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        if now >= self.next && self.rx.is_none() {
            self.next = now + DAY;
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            let wake = ctx.clone();
            let _ = std::thread::Builder::new().name("figme-release".into()).spawn(move || {
                let _ = tx.send(latest());
                wake.request_repaint();
            });
        }
        ctx.request_repaint_after(self.next.saturating_duration_since(now));
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(tag) => {
                    self.pending = tag;
                    self.rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.open.is_none()
            && self.pending.is_some()
            && ctx.input(|i| i.focused && !i.pointer.any_down())
            && let Some(tag) = self.pending.take()
            && claim(&self.dir, &tag)
        {
            self.open = Some(tag);
        }
        if let Some(tag) = &self.open
            && !window(ctx, tag, figcraft_ui_egui::i18n::current_code().starts_with("zh"))
        {
            self.open = None;
        }
    }
}

pub(crate) fn window(ctx: &egui::Context, tag: &str, zh: bool) -> bool {
    let mut keep = true;
    let mut dismiss = false;
    egui::Window::new(if zh { "Figme 有新版本" } else { "Figme update available" })
        .id(egui::Id::unique("figme-release-notice"))
        .anchor(egui::Align2::RIGHT_TOP, [-18., 52.])
        .resizable(false)
        .collapsible(false)
        .open(&mut keep)
        .show(ctx, |ui| {
            ui.strong(format!("Figme {tag}"));
            ui.label(if zh { "此版本只提醒一次。" } else { "You’ll only see this once per release." });
            ui.add_space(6.);
            ui.horizontal(|ui| {
                if ui.button(if zh { "查看新版" } else { "View release" }).clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(format!("https://github.com/cybershenyi/Figme/releases/tag/{tag}")));
                    dismiss = true;
                }
                dismiss |= ui.button(if zh { "知道了" } else { "Dismiss" }).clicked();
            });
        });
    keep && !dismiss
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn newer_stable_only() {
        let mut d = serde_json::json!({"tag_name":"v0.21.15","draft":false,"prerelease":false});
        assert!(candidate(&d, "0.21.9").is_some());
        assert!(candidate(&d, "0.21.15").is_none());
        assert!(candidate(&d, "0.22.0").is_none());
        d["prerelease"] = true.into();
        assert!(candidate(&d, "0.21.14").is_none());
        assert!(version("v0.21.16-beta").is_none());
    }
    #[test]
    fn once_per_release() {
        let temp = tempfile::tempdir().unwrap();
        assert!(claim(temp.path(), "v0.21.15"));
        assert!(!claim(temp.path(), "0.21.15"));
        assert!(claim(temp.path(), "v0.21.16"));
    }
}
