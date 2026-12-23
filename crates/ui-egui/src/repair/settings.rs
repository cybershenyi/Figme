use super::{
    providers::{ALL, Provider, valid_url},
    *,
};
#[cfg(any(target_os = "macos", windows))]
use figme_native::vault;
#[cfg(not(any(target_os = "macos", windows)))]
mod vault {
    pub fn read(_: &str) -> Result<Option<String>, ()> {
        Err(())
    }
    pub fn write(_: &str, _: Option<&str>) -> Result<(), ()> {
        Err(())
    }
}
pub struct Settings {
    pub provider: Provider,
    pub model: String,
    pub custom: String,
    input: String,
    loaded: Option<(String, String)>,
    checked: Option<String>,
    status: String,
}
impl Settings {
    pub fn new(app: &FigApp) -> Self {
        let p = &app.session.prefs;
        let provider = ALL.into_iter().find(|v| v.id() == p.repair_provider).unwrap_or(Provider::OpenAI);
        let mut model = p.repair_models.get(provider.id()).cloned().unwrap_or_else(|| provider.models()[0].into());
        let custom = if let Some(base) = provider.ark_base() {
            let other = if provider == Provider::ArkPlan { Provider::Seedream } else { Provider::ArkPlan };
            if other.models().contains(&model.as_str()) || model == "doubao-seedream-5-5" || model.is_empty() {
                model = provider.models()[0].into();
            }
            p.repair_ark_urls.get(provider.id()).cloned().unwrap_or_else(|| base.into())
        } else {
            p.repair_custom_url.clone()
        };
        Self { provider, model, custom, input: String::new(), loaded: None, checked: None, status: String::new() }
    }
    fn account(&self) -> String {
        if let Some(base) = self.provider.ark_base() {
            if self.provider == Provider::Seedream && self.url() == self.provider.url("", base) {
                return "seedream".into();
            }
            return format!("{}:{}", self.provider.id(), self.url());
        }
        if self.provider == Provider::Custom { format!("custom:{}", self.custom.trim()) } else { self.provider.id().into() }
    }
    pub fn key(&self) -> String {
        if !self.input.trim().is_empty() {
            return self.input.trim().into();
        }
        self.loaded.as_ref().filter(|(a, _)| *a == self.account()).map(|(_, k)| k.clone()).unwrap_or_default()
    }
    pub fn url(&self) -> String {
        self.provider.url(&self.model, &self.custom)
    }
    fn load(&mut self) {
        let a = self.account();
        if self.checked.as_ref() == Some(&a) {
            return;
        }
        self.checked = Some(a.clone());
        self.loaded = None;
        self.status = match vault::read(&a) {
            Ok(Some(k)) => {
                self.loaded = Some((a, k));
                "已保存到本机"
            }
            Ok(None) => "未保存",
            Err(_) => "凭据库不可用，可临时输入",
        }
        .into()
    }
    fn remember(&self, app: &mut FigApp) {
        let p = &mut app.session.prefs;
        p.repair_provider = self.provider.id().into();
        if !self.model.trim().is_empty() {
            p.repair_models.insert(self.provider.id().into(), self.model.trim().into());
        }
        if self.provider == Provider::Custom && valid_url(&self.url()) {
            p.repair_custom_url = self.url();
        }
        if self.provider.ark_base().is_some() && self.provider.valid_endpoint(&self.url()) {
            p.repair_ark_urls.insert(self.provider.id().into(), self.custom.trim().to_owned());
        }
        app.save_prefs();
    }
    pub fn show(&mut self, ui: &mut Ui, app: &mut FigApp) -> bool {
        let old = (self.provider, self.model.clone(), self.custom.clone());
        egui::ComboBox::from_id_salt("repair_provider").width(266.).selected_text(self.provider.label()).show_ui(ui, |ui| {
            for p in ALL {
                ui.selectable_value(&mut self.provider, p, p.label());
            }
        });
        if old.0 != self.provider {
            app.session.prefs.repair_provider = self.provider.id().into();
            *self = Self::new(app);
            self.remember(app);
        }
        let p = self.provider;
        egui::ComboBox::from_id_salt("repair_model").width(266.).selected_text(&self.model).show_ui(ui, |ui| {
            for m in p.models() {
                ui.selectable_value(&mut self.model, (*m).into(), *m);
            }
        });
        if self.model != old.1 {
            self.remember(app);
        }
        if let Some(base) = p.ark_base() {
            ui.horizontal(|ui| {
                ui.label("接口地址");
                if ui.small_button("恢复默认").clicked() {
                    self.custom = base.into();
                    self.input.clear();
                    self.loaded = None;
                    self.checked = None;
                    self.status.clear();
                    self.remember(app);
                }
            });
        }
        if p == Provider::Custom || p.ark_base().is_some() {
            let field = ui.add(egui::TextEdit::singleline(&mut self.custom).hint_text("HTTPS 完整编辑接口").desired_width(266.));
            if field.changed() {
                self.input.clear();
                self.loaded = None;
                self.checked = None;
                self.status.clear();
            }
            if field.lost_focus() && p.valid_endpoint(&self.url()) {
                self.remember(app);
            }
        }
        ui.collapsing("高级设置", |ui| {
            if p != Provider::Custom {
                ui.small(self.url());
            }
            if ui.add(egui::TextEdit::singleline(&mut self.model).hint_text("模型 ID").desired_width(266.)).lost_focus() {
                self.remember(app);
            }
        });
        let valid = p.valid_endpoint(&self.url());
        if valid
            && (p != Provider::Custom || self.url() == app.session.prefs.repair_custom_url)
            && p.ark_base().is_none_or(|base| app.session.prefs.repair_ark_urls.get(p.id()).map(String::as_str).unwrap_or(base) == self.custom.trim())
        {
            self.load();
        }
        if !valid {
            ui.small("请检查接口是否匹配当前服务，地址中请勿附带密钥。");
        }
        ui.push_id(self.account(), |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .password(true)
                    .hint_text(if self.loaded.is_some() {
                        "••••••••  输入可替换"
                    } else {
                        "API Key · 不保存则仅本次使用"
                    })
                    .desired_width(266.),
            );
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(valid && !self.input.trim().is_empty(), egui::Button::new("保存到本机")).clicked() {
                let a = self.account();
                let k = self.input.trim().to_owned();
                if vault::write(&a, Some(&k)).is_ok() {
                    self.loaded = Some((a.clone(), k));
                    self.checked = Some(a);
                    self.input.clear();
                    self.status = "已保存到本机".into();
                    self.remember(app);
                } else {
                    self.status = "保存失败，请检查系统凭据库".into();
                }
            }
            if ui.add_enabled(self.loaded.is_some(), egui::Button::new("删除密钥")).clicked() {
                if vault::write(&self.account(), None).is_ok() {
                    self.input.clear();
                    self.loaded = None;
                    self.status = "已删除".into();
                } else {
                    self.status = "删除失败".into();
                }
            }
        });
        ui.small(if self.input.is_empty() {
            self.status.as_str()
        } else if self.status.starts_with("保存失败") {
            &self.status
        } else {
            "当前使用临时密钥"
        });
        old != (self.provider, self.model.clone(), self.custom.clone())
    }
}
