use egui::{Context, Id, Ui};
use std::{collections::HashSet, sync::OnceLock};
type Group = (Vec<String>, Vec<String>);
type Pairs = Vec<(String, String)>;
fn groups() -> &'static [Group] {
    static TABLE: OnceLock<Vec<Group>> = OnceLock::new();
    TABLE.get_or_init(|| serde_json::from_str(include_str!("font_links.json")).expect("bundled aliases"))
}
pub fn key(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '_').collect()
}
pub fn sync(ctx: &Context, pairs: &Pairs) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("local_font_links"), pairs.clone()));
}
pub fn lookup(ctx: &Context, q: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let query = key(q);
    if query.is_empty() {
        return out;
    }
    for (names, fonts) in groups() {
        if names.iter().any(|v| key(v).contains(&query)) {
            out.extend(fonts.iter().map(|f| key(f)))
        }
    }
    for (c, e, p) in [
        ("黑体", "SimHei", "heiti"),
        ("宋体", "SimSun", "songti"),
        ("微软雅黑", "Microsoft YaHei", "weiruanyahei"),
        ("苹方", "PingFang SC", "pingfang"),
        ("楷体", "KaiTi", "kaiti"),
        ("仿宋", "FangSong", "fangsong"),
        ("鸿蒙", "HarmonyOS Sans", "hongmeng"),
        ("小米", "MiSans", "xiaomi"),
    ] {
        if [c, e, p].iter().any(|n| key(n).contains(&query)) {
            out.extend([key(c), key(e)])
        }
    }
    for (name, font) in ctx.data(|d| d.get_temp::<Pairs>(Id::unique("local_font_links"))).unwrap_or_default() {
        if key(&name).contains(&query) {
            out.insert(key(&font));
        }
    }
    out
}
pub fn settings(ui: &mut Ui, pairs: &mut Pairs) {
    ui.collapsing("字体关联搜索", |ui| {
        let id = Id::unique("link_edit");
        let (mut name, mut font) = ui.data(|d| d.get_temp::<(String, String)>(id)).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut name).desired_width(108.).hint_text("关键词"));
            ui.add(egui::TextEdit::singleline(&mut font).desired_width(145.).hint_text("字体名称"));
            if ui.button("添加关联").clicked() && !key(&name).is_empty() && !key(&font).is_empty() {
                if !pairs.iter().any(|(n, f)| key(n) == key(&name) && key(f) == key(&font)) {
                    pairs.push((name.trim().into(), font.trim().into()));
                }
                name.clear();
                font.clear();
            }
        });
        ui.data_mut(|d| d.insert_temp(id, (name, font)));
        pairs.retain(|(n, f)| {
            !ui.horizontal(|ui| {
                ui.label(format!("{n} → {f}"));
                ui.small_button("移除").clicked()
            })
            .inner
        });
        ui.collapsing("内置关联（26 组）", |ui| {
            for (names, fonts) in groups() {
                ui.label(format!("{} → {}", names.join("、"), fonts.join("、")));
            }
        });
    });
}
#[cfg(test)]
mod tests {
    #[test]
    fn aliases() {
        let ctx = egui::Context::default();
        for (q, f) in
            [("米", "misans"), ("雷军", "misans"), ("REDMI", "misans"), ("鸿蒙", "harmonyossans"), ("微信", "wechatsansss"), ("黑体", "simhei")]
        {
            assert!(super::lookup(&ctx, q).contains(f));
        }
        super::sync(&ctx, &vec![("试用".into(), "Foo Bar".into())]);
        assert!(super::lookup(&ctx, "试用").contains("foobar"));
    }
}

pub fn chinese_label(family: &str) -> Option<&'static str> {
    Some(match key(family).as_str() {
        "宋体" | "simsun" => "宋体（SimSun）",
        "黑体" | "simhei" => "黑体（SimHei）",
        "新宋体" | "nsimsun" => "新宋体（NSimSun）",
        "仿宋" | "fangsong" => "仿宋（FangSong）",
        "楷体" | "kaiti" => "楷体（KaiTi）",
        "微软雅黑" | "microsoftyahei" => "微软雅黑（Microsoft YaHei）",
        "等线" | "dengxian" => "等线（DengXian）",
        "stsong" | "华文宋体" => "华文宋体（STSong）",
        "华文楷体" | "stkaiti" => "华文楷体（STKaiti）",
        "华文仿宋" | "stfangsong" => "华文仿宋（STFangsong）",
        "苹方简" | "pingfangsc" => "苹方简（PingFang SC）",
        "細明體" | "mingliu" => "細明體（MingLiU）",
        "新細明體" | "pmingliu" => "新細明體（PMingLiU）",
        _ => return None,
    })
}

pub fn document_label<'a>(doc: Option<&'a figcraft_doc::Document>, family: &'a str) -> std::borrow::Cow<'a, str> {
    use std::borrow::Cow;
    if !family.starts_with("PDF-") {
        return Cow::Borrowed(display_name(family));
    }
    let zh = crate::i18n::current_code().starts_with("zh");
    let name = doc.and_then(|d| figcraft_engine::fonts::pdf_font_name(d, family));
    let Some(name) = name else {
        return Cow::Borrowed(if zh { "PDF 嵌入字体" } else { "Embedded PDF font" });
    };
    let label = if zh && name == "FZSS--GB1-4" { "方正书宋（FZSS--GB1-4）" } else { display_name(name) };
    Cow::Owned(if zh { format!("{label} · 嵌入") } else { format!("{label} · Embedded") })
}

pub fn display_name(family: &str) -> &str {
    if crate::i18n::current_code().starts_with("zh") { chinese_label(family).unwrap_or(family) } else { family }
}
