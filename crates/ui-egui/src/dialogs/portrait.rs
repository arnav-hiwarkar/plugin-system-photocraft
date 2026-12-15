use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
use craft::ui::patterns::form_dialogs::FormDialog;
use photocraft_engine::portrait_cmds::{Enabled, Review};
use serde_json::json;

use crate::PhotocraftApp;

enum Action {
    #[cfg(not(target_arch = "wasm32"))]
    Choose,
    Bundle,
    Enable,
    Preview,
}

#[derive(Default)]
struct Portrait {
    review: Option<Review>,
    enabled: Option<Enabled>,
    action: Option<Action>,
    radius: usize,
    detail: f32,
    tone: f32,
    preview: Option<egui::TextureHandle>,
    error: Option<String>,
}

pub(super) fn open(app: &mut PhotocraftApp) -> Result<DialogId, String> {
    if app.session.active().is_none_or(|d| d.doc.selection.is_none()) {
        return Err(tl!("Select the area to retouch first. You can paint a selection in Quick Mask.").into());
    }
    Ok(app.framework.dialogs.open(Portrait::default()))
}

impl Portrait {
    fn imported(&mut self, review: Result<Review, String>) {
        *self = Self::default();
        match review {
            Ok(review) => self.review = Some(review),
            Err(error) => self.error = Some(error),
        }
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        ui.set_width(380.0);
        if self.enabled.is_none() {
            ui.label(tl!("Off"));
            ui.horizontal_wrapped(|ui| {
                #[cfg(not(target_arch = "wasm32"))]
                if ui.button(tl!("Choose .craftplugin…")).clicked() {
                    self.action = Some(Action::Choose);
                }
                if ui.button(tl!("Import bundled Portrait")).clicked() {
                    self.action = Some(Action::Bundle);
                }
            });
            if let Some(review) = &self.review {
                let offer = review.package();
                let [a, b, c] = offer.status.version;
                ui.label(format!("{}  {a}.{b}.{c}", offer.status.id));
                ui.label(format!("SHA-256  {}", offer.status.digest));
                ui.label(review.label.as_str());
                ui.label(tl!(offer.permission));
                if ui.button(tl!("Enable for this selection")).clicked() {
                    self.action = Some(Action::Enable);
                }
            }
        } else {
            ui.label(tl!("Enabled for this selection only"));
            let radius = ui.add(egui::Slider::new(&mut self.radius, 1..=8).text(tl!("Radius")).suffix(" px"));
            let detail = ui.add(egui::Slider::new(&mut self.detail, 0.0..=200.0).text(tl!("Detail")).suffix("%"));
            let tone = ui.add(egui::Slider::new(&mut self.tone, 0.0..=200.0).text(tl!("Tone")).suffix("%"));
            if radius.changed() || detail.changed() || tone.changed() {
                self.preview = None;
            }
            if ui.button(tl!("Preview")).clicked() {
                self.action = Some(Action::Preview);
            }
            if let Some(texture) = &self.preview {
                ui.add(egui::Image::from_texture(texture).max_size(egui::vec2(380.0, 260.0)).alt_text(tl!("Retouched layer inside the selection bounds")));
            }
        }
        if let Some(error) = &self.error {
            ui.label(error.as_str());
        }
    }

    fn update(&mut self, session: &mut photocraft_engine::Session, ctx: &egui::Context, action: Action) -> Result<(), String> {
        self.error = None;
        match action {
            #[cfg(not(target_arch = "wasm32"))]
            Action::Choose => return Ok(()),
            Action::Bundle => self.imported(session.import_bundled_portrait()),
            Action::Enable => {
                let review = self.review.take().ok_or("Import a Portrait package first.")?;
                if session.active().is_none_or(|d| d.doc.selection.is_none()) {
                    return Err(tl!("Select an area and import again.").into());
                }
                let enabled = review.enable(session).map_err(|e| e.to_string())?;
                (self.radius, self.detail, self.tone) = enabled.controls(session).map_err(|e| e.to_string())?;
                self.enabled = Some(enabled);
            }
            Action::Preview => {
                self.preview = None;
                let enabled = self.enabled.as_mut().ok_or("Enable Portrait first.")?;
                let params = json!({"radius":self.radius,"detail":self.detail,"tone":self.tone});
                let result = enabled.preview(session, &params).map_err(|e| e.to_string())?;
                let image = egui::ColorImage::from_rgba_unmultiplied(result.size, &result.rgba);
                self.preview = Some(ctx.load_texture("Portrait Retouch", image, egui::TextureOptions::LINEAR));
            }
        }
        Ok(())
    }
}

impl StackDialog for Portrait {
    type Result = Enabled;

    fn id(&self) -> DialogId {
        dialog_id("photocraft.portrait")
    }

    fn show(&mut self, ui: &mut egui::Ui, _stack: &DialogStack) -> Option<DialogResult<Enabled>> {
        let mut ready = self.preview.is_some();
        let shown = FormDialog::new(tl!("Portrait Retouch").to_string(), Bind::bound(&mut ready))
            .alt_resets(false)
            .ok_label(tl!("Apply").to_string())
            .ok_enabled(self.preview.is_some())
            .ok_reason(tl!("Preview the current settings first.").to_string())
            .show(ui, |ui, _, ready| {
                self.body(ui);
                *ready = self.preview.is_some();
                *ready
            });
        if shown.accepted.is_some() && self.preview.is_some() {
            return self.enabled.take().map(DialogResult::Ok);
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }
}

pub(super) fn take(app: &mut PhotocraftApp, ctx: &egui::Context) {
    if let Some(result) = app.framework.dialogs.take::<Portrait>() {
        if let DialogResult::Ok(enabled) = result
            && let Err(e) = enabled.apply(&mut app.session)
        {
            crate::notices::error(app, e.to_string());
        }
        ctx.request_repaint();
        return;
    }
    let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() else { return };
    if let Some(enabled) = &dialog.enabled
        && let Err(e) = enabled.controls(&app.session)
    {
        dialog.imported(Err(e.to_string()));
        ctx.request_repaint();
        return;
    }
    let Some(action) = dialog.action.take() else { return };
    ctx.request_repaint();
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(action, Action::Choose) {
        use craft::host::{PickKind, PickRequest, Picked};
        *dialog = Portrait::default();
        let Some(serial) = app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) else { return };
        let request = PickRequest::new(PickKind::Open, "file").filter("Portrait", &["craftplugin"]);
        if let Err(e) = app.ask_file(request, move |app, picked| {
            if app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) != Some(serial) {
                return Ok(json!(null));
            }
            let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() else { return Ok(json!(null)) };
            let Picked::Paths(paths) = picked else { return Err("Choose a local Portrait file.".into()) };
            let [path] = paths.as_slice() else { return Err("Choose one Portrait file.".into()) };
            dialog.imported(app.session.import_portrait_file(path));
            Ok(json!(null))
        }) {
            crate::notices::error(app, e);
        }
        return;
    }
    if let Err(e) = dialog.update(&mut app.session, ctx, action) {
        dialog.error = Some(e);
    }
}
