use super::{Action, PhotocraftApp, Politeness, Portrait, PreviewTask, ReferencePreview, Thumbnail, announce, dialog_id};
use craft::host::{PickKind, PickRequest, Picked};
use photocraft_engine::{
    Session,
    portrait_cmds::place::{Preview, Review},
};
use serde_json::json;
use std::sync::Arc;

pub(super) enum Request {
    Choose,
    Preview,
    Verify,
}

pub(super) struct Form {
    review: Review,
    position: [u32; 2],
    thumbnail: Option<Thumbnail>,
    approved: bool,
    running: Option<PreviewTask<(Preview, ReferencePreview)>>,
    staged: Option<(Preview, Thumbnail)>,
    picker: Arc<()>,
}

impl Form {
    pub(super) fn new(review: Review) -> Self {
        Self { review, position: [0, 0], thumbnail: None, approved: false, running: None, staged: None, picker: Arc::new(()) }
    }
    pub(super) fn check(&self, s: &Session) -> Result<(), String> {
        self.review.check(s)?;
        if let Some((p, _)) = &self.staged {
            p.check(s)?;
        }
        Ok(())
    }
    pub(super) fn reset(&mut self) {
        self.running = None;
        self.staged = None;
        self.approved = false;
        self.picker = Arc::new(());
    }
    pub(super) fn ready(&self) -> bool {
        self.approved && self.staged.is_some()
    }
    pub(super) fn accept(&mut self) -> Option<Box<Preview>> {
        if !self.ready() {
            return None;
        }
        self.staged.take().map(|(p, _)| Box::new(p))
    }
    pub(super) fn poll(&mut self, s: &Session) -> Option<Result<(), String>> {
        let result = self.running.as_ref()?.poll()?;
        self.running = None;
        Some(
            result
                .and_then(|(p, img)| {
                    p.check(s)?;
                    self.staged = Some((p, Thumbnail::Pixels(img.size, img.rgba)));
                    Ok(())
                })
                .inspect_err(|_| self.reset()),
        )
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let offer = self.review.package();
        let [a, b, c] = offer.status.version;
        ui.heading(&offer.tool.title);
        ui.label(format!("{} · {a}.{b}.{c}", offer.status.id));
        ui.monospace(&offer.status.digest);
        ui.label(offer.tool.command.permission());
        ui.strong(self.review.destination());
        ui.label(tl!("Choose one still 8-bit sRGB PNG for thumbnail review. Up to 16 MiB, 4096 per side and 8,388,608 pixels. Untagged pixels use sRGB."));
        ui.label(tl!("Apply adds an editable top layer. Selection is ignored. No file link is saved."));
        if ui.button(if self.thumbnail.is_some() { tl!("Change or relink PNG…") } else { tl!("Choose PNG…") }).clicked() {
            self.reset();
            *action = Some(Action::Place(Request::Choose));
        }
        if let Some((details, limits)) = self.review.details()
            && let Some(image) = &mut self.thumbnail
        {
            let caption = ui.label(details);
            let texture = image.texture(ui.ctx(), "Chosen PNG", egui::TextureOptions::LINEAR);
            ui.add(egui::Image::new(&texture).max_width(ui.available_width()).max_height(144.)).labelled_by(caption.id);
            if ui.button(tl!("Check file again")).clicked() {
                *action = Some(Action::Place(Request::Verify));
            }
            let old = self.position;
            ui.add(egui::Slider::new(&mut self.position[0], 0..=limits[0]).text(tl!("Left (px)")));
            ui.add(egui::Slider::new(&mut self.position[1], 0..=limits[1]).text(tl!("Top (px)")));
            if ui.button(tl!("Center on canvas")).clicked() {
                self.position = limits.map(|n| n / 2);
            }
            if old != self.position {
                self.reset();
            }
            if self.running.is_some() {
                ui.label(tl!("Rendering private preview…"));
                if ui.button(tl!("Stop preview")).clicked() {
                    self.reset();
                    announce(ui.ctx(), tl!("Preview stopped.").to_string(), Politeness::Polite);
                }
            } else {
                if ui.checkbox(&mut self.approved, tl!("Allow this PNG at this position. Recheck the file for preview and Apply.")).changed() && !self.approved
                {
                    self.reset();
                }
                if ui.add_enabled(self.approved, egui::Button::new(tl!("Preview placement"))).clicked() {
                    self.staged = None;
                    *action = Some(Action::Place(Request::Preview));
                }
                if let Some((_, image)) = &mut self.staged {
                    let caption = ui.label(tl!("New layer alone · canvas preview · nearest pixel sampling"));
                    let texture = image.texture(ui.ctx(), "Placement", egui::TextureOptions::LINEAR);
                    ui.add(egui::Image::new(&texture).max_width(ui.available_width()).max_height(360.)).labelled_by(caption.id);
                }
            }
        } else {
            ui.strong(tl!("Off"));
        }
        if ui.button(tl!("Disable and discard preview")).clicked() {
            self.reset();
            *action = Some(Action::Discard);
        }
    }
}

pub(super) fn request(app: &mut PhotocraftApp, ctx: &egui::Context, request: Request) -> Result<(), String> {
    let serial = app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")).ok_or("Dialog closed.")?;
    let dialog = app.framework.dialogs.get_mut::<Portrait>().ok_or("Dialog closed.")?;
    let form = dialog.place.as_mut().ok_or("Review closed.")?;
    dialog.error = None;
    form.check(&app.session)?;
    match request {
        Request::Verify => {
            form.review.verify().inspect_err(|_| form.reset())?;
            announce(ctx, tl!("PNG matches the thumbnail.").to_string(), Politeness::Polite);
            return Ok(());
        }
        Request::Preview => {
            if !form.approved {
                return Err("Approve the PNG and position first.".into());
            }
            let job = form.review.start(&mut app.session, form.position)?;
            let wake = ctx.clone();
            form.running =
                Some(PreviewTask::start_reviewed(&form.review.package().status.digest, move |stop| job.render(&stop), move || wake.request_repaint())?);
            return Ok(());
        }
        Request::Choose => form.reset(),
    }
    let token = Arc::downgrade(&form.picker);
    let ctx = ctx.clone();
    let picker = PickRequest::new(PickKind::Open, "file").filter("PNG", &["png"]).title(tl!("Choose a PNG for thumbnail review"));
    let document = app.session.plugin_document().clone();
    let current = move |app: &PhotocraftApp| {
        Arc::ptr_eq(&document, app.session.plugin_document())
            && app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) == Some(serial)
            && token.upgrade().is_some()
    };
    app.ask_owned_file(picker, current, move |app, picked| {
        if app.automation_input || app.control_invoked || app.programmatic_playback || app.session.authorize.is_some() {
            return Err(tl!("Choose the image yourself in the editor.").into());
        }
        let dialog = app.framework.dialogs.get_mut::<Portrait>().ok_or("Dialog closed.")?;
        let form = dialog.place.as_mut().ok_or("Review closed.")?;
        let path = match picked {
            Picked::Paths(mut paths) if paths.len() == 1 => paths.pop().ok_or("Choose one PNG.")?,
            _ => return Err(tl!("Choose one local PNG.").into()),
        };
        form.reset();
        form.thumbnail = None;
        match form.review.choose(&mut app.session, &path) {
            Ok(image) => {
                form.thumbnail = Some(Thumbnail::Pixels(image.size, image.rgba));
                form.position = form.review.details().map_or([0, 0], |(_, limits)| limits.map(|n| n / 2));
                announce(&ctx, tl!("Review the PNG and its position.").to_string(), Politeness::Polite);
            }
            Err(e) => {
                announce(&ctx, e.clone(), Politeness::Polite);
                dialog.error = Some(e);
            }
        }
        ctx.request_repaint();
        Ok(json!(null))
    })?;
    Ok(())
}
