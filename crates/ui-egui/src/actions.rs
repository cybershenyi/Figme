use crate::{FigApp, shortcuts, theme::Tokens};
use egui::{Key, Modifiers, RichText, Ui};
use figcraft_engine::{actions::Tape, keymap};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Default, Clone, Serialize, Deserialize, PartialEq)]
struct Hotkey {
    f: u8,
    shift: bool,
    alt: bool,
    cmd: bool,
}
impl Hotkey {
    fn label(&self) -> String {
        if self.f == 0 {
            return "无".into();
        }
        format!("{}{}{}F{}", if self.cmd { "⌘" } else { "" }, if self.alt { "⌥" } else { "" }, if self.shift { "⇧" } else { "" }, self.f)
    }
    fn reserved(&self) -> bool {
        if self.f == 12 && !self.cmd && !self.alt && !self.shift { return true; }
        self.f != 0
            && keymap::lookup(
                shortcuts::platform(),
                keymap::Context::Canvas,
                &format!("F{}", self.f),
                keymap::Mods { shift: self.shift, alt: self.alt, cmd: self.cmd, ctrl: false },
            )
            .is_some()
    }
}
#[derive(Default, Serialize, Deserialize)]
struct Action {
    name: String,
    shortcut: Hotkey,
    tape: Tape,
}
#[derive(Default)]
pub(crate) struct Panel {
    list: Vec<Action>,
    selected: usize,
    loaded: bool,
    delete: bool,
    notice: String,
    dirty: bool,
    folded: bool,
    capture: bool,
    conflict: Option<(usize, Hotkey)>,
    step: Option<usize>,
}
fn path() -> std::io::Result<PathBuf> {
    let base = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).ok_or(std::io::ErrorKind::NotFound)?;
    Ok(PathBuf::from(base).join(".figcraft/actions.json"))
}
impl Panel {
    fn reset_controls(&mut self) {
        self.capture = false;
        self.conflict = None;
        self.step = None;
        self.delete = false;
        self.notice.clear();
    }
    fn assign(&mut self, k: Hotkey) {
        self.conflict = None;
        if k.reserved() {
            self.notice = "这是软件快捷键，请换一个组合".into();
            return;
        }
        if k.f != 0
            && let Some(other) = self.list.iter().position(|a| a.shortcut == k)
            && other != self.selected
        {
            self.conflict = Some((other, k));
            self.notice.clear();
            return;
        }
        self.list[self.selected].shortcut = k;
        self.capture = false;
        self.notice.clear();
        self.save();
    }
    fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        match path().and_then(std::fs::read) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(list) => self.list = list,
                Err(_) => self.notice = "动作文件无法读取，请检查 actions.json".into(),
            },
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => self.notice = e.to_string(),
            _ => {}
        }
    }
    fn save(&mut self) {
        let result = (|| -> std::io::Result<()> {
            let p = path()?;
            std::fs::create_dir_all(p.parent().unwrap())?;
            let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
            std::fs::write(&tmp, serde_json::to_vec(&self.list)?)?;
            std::fs::rename(tmp, p)
        })();
        if let Err(e) = result {
            self.notice = format!("保存动作失败，{e}")
        }
    }
}
fn play(app: &mut FigApp, i: usize) {
    if app.session.recording.is_some() {
        app.toast("请先停止录制");
        return;
    }
    let a = &app.ui.actions.list[i];
    let msg = match a.tape.play(&mut app.session, &a.name) {
        Ok(()) => format!("已播放「{}」", a.name),
        Err(figcraft_engine::EngineError::BadParams { msg, .. }) => format!("播放已取消，{msg}"),
        Err(e) => format!("播放已取消，{e}"),
    };
    app.ui.actions.notice = if msg.starts_with("播放已取消") { msg.clone() } else { String::new() };
    app.handle_ui_requests();
    app.toast(msg);
}
pub(crate) fn capture_key(app: &mut FigApp, key: Key, m: Modifiers, repeat: bool) -> bool {
    let p = &mut app.ui.actions;
    if !p.capture || app.ui.left_tab != crate::LeftTab::Actions || app.session.recording.is_some() {
        return false;
    }
    if key == Key::Escape {
        p.reset_controls();
        return true;
    }
    let Some(f) = key.name().strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).filter(|v| (1..=19).contains(v)) else { return false };
    if !repeat {
        p.assign(Hotkey { f, cmd: m.command || m.mac_cmd, alt: m.alt, shift: m.shift })
    }
    true
}
pub(crate) fn key(app: &mut FigApp, key: Key, m: Modifiers, repeat: bool) -> bool {
    if key == Key::F12 && m.is_none() {
        if !repeat { crate::panels::export_panel::quick_png(app); }
        return true;
    }
    if cfg!(target_os = "macos") && key == Key::T && (m.mac_cmd || m.command) && !m.alt && !m.shift && !m.ctrl {
        if !repeat && app.run("tool.scale", serde_json::json!({})).is_some() {
            app.toast(if crate::i18n::current_code().starts_with("zh") {
                "已切换到等比缩放，下次也可以直接按 K。"
            } else {
                "Scale is on. You can also press K."
            });
        }
        return true;
    }
    let Some(f) = key.name().strip_prefix('F').and_then(|s| s.parse::<u8>().ok()) else { return false };
    let k = Hotkey { f, cmd: m.command || m.mac_cmd, alt: m.alt, shift: m.shift };
    let panel = &mut app.ui.actions;
    panel.load();
    if let Some(i) = panel.list.iter().position(|a| a.shortcut == k && !k.reserved()) {
        if !repeat {
            play(app, i)
        }
        return true;
    }
    false
}
pub(crate) fn title() -> &'static str {
    if crate::i18n::current_code().starts_with("zh") { "动作" } else { "Actions" }
}
pub(crate) fn show(app: &mut FigApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let panel = &mut app.ui.actions;
    panel.load();
    let mut run = None;
    egui::Frame::NONE.inner_margin(12).show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6., 8.);
        let recording = app.session.recording.is_some();
        ui.horizontal(|ui| {
            ui.strong("我的动作");
            if ui.add_enabled(!recording, egui::Button::new("＋ 新建")).clicked() {
                panel.reset_controls();
                panel.capture = true;
                panel.folded = false;
                panel.selected = panel.list.len();
                panel.list.push(Action { name: format!("动作 {}", panel.selected + 1), ..Default::default() });
                panel.delete = false;
                panel.save();
            }
        });
        if !panel.notice.is_empty() {
            ui.colored_label(t.text_secondary, &panel.notice);
        }
        if panel.list.is_empty() {
            ui.add_space(10.);
            ui.label("选中图层，新建一个动作，点击录制。");
            ui.label("操作完成后停止录制，换一组选区即可播放。");
            return;
        }
        egui::ScrollArea::vertical().id_salt("action_list").max_height(145.).show(ui, |ui| {
            ui.add_enabled_ui(!recording, |ui| {
                for (i, a) in panel.list.iter().enumerate() {
                    let hot = if a.shortcut.f == 0 { String::new() } else { a.shortcut.label() };
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            let expanded = i == panel.selected && !panel.folded;
                            if ui.small_button(if expanded { "▼" } else { "▶" }).clicked()
                                || ui
                                    .selectable_label(
                                        i == panel.selected,
                                        crate::widgets::elide_font(ui, &a.name, (ui.available_width() - 90.).max(40.), crate::theme::regular(11.)),
                                    )
                                    .clicked()
                            {
                                panel.capture = false;
                                panel.conflict = None;
                                panel.step = None;
                                panel.selected = i;
                                panel.folded = expanded;
                                panel.delete = false;
                                panel.notice.clear();
                            }
                            if !hot.is_empty() {
                                ui.small(hot);
                            }
                            if !expanded && ui.add_enabled(!a.tape.steps.is_empty(), egui::Button::new("播放")).clicked() {
                                run = Some(i)
                            }
                        })
                    });
                }
            });
        });
        if panel.folded && !recording {
            return;
        }
        ui.separator();
        let i = panel.selected;
        let a = &mut panel.list[i];
        let r = ui.add(egui::TextEdit::singleline(&mut a.name).desired_width(ui.available_width()).hint_text("动作名称"));
        panel.dirty |= r.changed();
        if r.lost_focus() && panel.dirty {
            if a.name.trim().is_empty() {
                a.name = format!("动作 {}", i + 1)
            }
            panel.dirty = false;
            panel.save();
        }
        if let Some(tape) = &mut app.session.recording {
            let mut stop = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(if tape.paused { "已暂停" } else { "● 录制中" }).color(egui::Color32::from_rgb(230, 79, 69)));
                if ui.button(if tape.paused { "继续" } else { "暂停" }).clicked() {
                    tape.paused = !tape.paused
                }
                stop = ui.button("停止").clicked();
            });
            if stop {
                let tape = app.session.recording.take().unwrap();
                if !tape.steps.is_empty() {
                    panel.reset_controls();
                    panel.folded = true;
                    panel.list[i].tape = tape;
                    panel.save();
                    return;
                } else {
                    panel.notice = tape.warning.unwrap_or_else(|| "没有录到步骤，已保留原动作".into());
                }
            }
        } else {
            let a = &panel.list[i];
            let mut k = a.shortcut.clone();
            ui.horizontal(|ui| {
                ui.label("快捷键");
                egui::ComboBox::from_id_salt("action_key").selected_text(k.label()).show_ui(ui, |ui| {
                    ui.selectable_value(&mut k.f, 0, "无");
                    for f in 1..=19 {
                        ui.selectable_value(&mut k.f, f, format!("F{f}"));
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut k.shift, "Shift");
                ui.checkbox(&mut k.alt, "⌥");
                ui.checkbox(&mut k.cmd, "⌘");
            });
            if k != a.shortcut {
                panel.assign(k)
            }
            if panel.capture {
                ui.weak("直接按 F1–F19 绑定，可组合修饰键");
            }
            if let Some((other, k)) = panel.conflict.clone() {
                ui.label(format!("{} 已分配给「{}」，要改绑吗？", k.label(), panel.list[other].name));
                ui.horizontal(|ui| {
                    if ui.button("改绑").clicked() {
                        panel.list[other].shortcut = Hotkey::default();
                        panel.assign(k)
                    }
                    if ui.button("取消").clicked() {
                        panel.conflict = None;
                    }
                });
            }
            ui.horizontal(|ui| {
                let empty = panel.list[i].tape.steps.is_empty();
                if ui.button(if empty { "● 录制" } else { "● 重录" }).clicked() {
                    panel.reset_controls();
                    app.session.recording = Some(Tape::default());
                    panel.notice.clear();
                    panel.delete = false;
                }
                if ui.add_enabled(!empty, egui::Button::new("播放")).clicked() {
                    run = Some(i)
                }
                if ui.button("删除").clicked() {
                    panel.delete = true
                }
            });
            if panel.delete {
                let mut remove = false;
                ui.horizontal(|ui| {
                    remove = ui.add(egui::Button::new(RichText::new("确认删除").color(t.danger)).stroke((1., t.danger)).corner_radius(5.)).clicked();
                    if ui.add(egui::Button::new("取消").stroke((1., t.border_strong)).corner_radius(5.)).clicked() {
                        panel.delete = false
                    }
                });
                if remove {
                    panel.reset_controls();
                    panel.list.remove(i);
                    panel.selected = i.saturating_sub(1);
                    panel.delete = false;
                    panel.save();
                    return;
                }
            }
        }
        let tape = app.session.recording.as_ref().unwrap_or(&panel.list[i].tape);
        ui.separator();
        ui.strong(format!("步骤 · {}", tape.steps.len()));
        if let Some(w) = &tape.warning
            && w != "未录入 file.refresh"
        {
            ui.label(w);
        }
        let mut remove_step = None;
        let mut append = false;
        egui::ScrollArea::vertical().id_salt("action_steps").stick_to_bottom(recording).show(ui, |ui| {
            for (n, s) in tape.steps.iter().enumerate() {
                let name = if s.command == "node.create" {
                    format!("新建图层 {}", s.args["name"].as_str().unwrap_or(""))
                } else if matches!(s.command.as_str(), "fill.set" | "stroke.set") && s.args["visible"].is_boolean() {
                    format!(
                        "{}第 {} 项{}",
                        if s.args["visible"] == true { "显示" } else { "隐藏" },
                        s.args["index"].as_u64().unwrap_or(0) + 1,
                        if s.command == "fill.set" { "填充" } else { "描边" }
                    )
                } else {
                    crate::i18n::command(&s.command, figcraft_engine::find_command(&s.command).map_or(&s.command[..], |c| c.label)).into_owned()
                };
                ui.push_id(n, |ui| {
                    let selected = panel.step == Some(n);
                    if ui.selectable_label(selected, format!("{}  {}", n + 1, name)).clicked() {
                        panel.step = if selected { None } else { Some(n) };
                    }
                    if selected {
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new("删除此步").stroke((1., t.danger))).clicked() {
                                remove_step = Some(n);
                            }
                            if !recording && n + 1 == tape.steps.len() {
                                append = ui.add(egui::Button::new("续录").stroke((1., t.border_strong))).clicked();
                            }
                        });
                        ui.label(s.args.to_string());
                    }
                });
            }
        });
        if append {
            let mut tape = panel.list[i].tape.clone();
            tape.paused = false;
            app.session.recording = Some(tape);
            panel.reset_controls();
        }
        if let Some(n) = remove_step {
            let tape = app.session.recording.as_mut().unwrap_or(&mut panel.list[i].tape);
            match tape.remove_step(n) {
                Ok(()) => {
                    panel.reset_controls();
                    if !recording {
                        panel.save();
                    }
                }
                Err(msg) => panel.notice = msg,
            }
        }
    });
    if let Some(i) = run {
        play(app, i)
    }
}
