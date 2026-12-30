//! Colour key settings stay attached to the original selection.
use crate::{FigApp, i18n::tr};
use figcraft_doc::NodeId;
use serde_json::json;

pub(crate) struct Settings {
    uid: u64,
    ids: Vec<NodeId>,
    tolerance: u8,
    holes: bool,
}

pub(crate) fn open(app: &mut FigApp) {
    let Ok(doc) = app.session.ds() else { return };
    let ids = app.session.selection();
    if ids.is_empty() || ids.iter().any(|id| doc.doc.node(*id).and_then(figcraft_engine::cmd::image::top_image_fill).is_none()) {
        app.toast(tr("Select image layers first"));
        return;
    }
    app.ui.plain_background = Some(Settings { uid: doc.uid, ids, tolerance: 8, holes: true });
}

pub(crate) fn show(app: &mut FigApp, ctx: &egui::Context) {
    let Some(mut settings) = app.ui.plain_background.take() else { return };
    if app.ui.home || !app.session.ds().is_ok_and(|doc| doc.uid == settings.uid) || app.session.selection() != settings.ids {
        return;
    }
    let mut keep = true;
    let mut apply = false;
    let mut cancel = false;
    crate::dialogs::window(tr("Remove solid background…"), ctx).id(egui::Id::unique("image-matte")).open(&mut keep).show(ctx, |ui| {
        ui.set_width(324.);
        ui.label(tr("Use a still image with a uniform border. Higher tolerance removes more similar colours."));
        ui.add_space(8.);
        ui.add(egui::Slider::new(&mut settings.tolerance, 0..=100).suffix("%").text(tr("Colour tolerance")));
        ui.checkbox(&mut settings.holes, tr("Clear matching colours inside letters and shapes"));
        ui.add_space(8.);
        ui.horizontal(|ui| {
            cancel = ui.button(tr("Cancel")).clicked();
            apply = crate::widgets::button(ui, tr("Remove background"), true, true).clicked();
        });
    });
    if apply {
        let params = json!({"ids":settings.ids, "holes":settings.holes, "tolerance": f64::from(settings.tolerance)/100.});
        if app.run_user("image.removeBackground", params).is_none() {
            app.ui.plain_background = Some(settings);
        }
    } else if keep && !cancel {
        app.ui.plain_background = Some(settings);
    }
}
