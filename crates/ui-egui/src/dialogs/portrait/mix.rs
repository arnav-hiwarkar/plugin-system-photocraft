use super::{Action, Politeness, PreviewTask, Thumbnail, announce};
use photocraft_engine::{
    Session,
    portrait_cmds::mix::{Enabled, Preview, Review},
};

pub(super) struct Form {
    review: Review,
    approved: bool,
    pub(super) enabled: Option<Enabled>,
    running: Option<PreviewTask<Preview>>,
    image: Option<Thumbnail>,
}

impl Form {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn new(review: Review) -> Self {
        Self { review, approved: false, enabled: None, running: None, image: None }
    }

    pub(super) fn ready(&self) -> bool {
        self.enabled.is_some() && self.running.is_none() && self.image.is_some()
    }

    pub(super) fn enable(&mut self, s: &Session) -> Result<(), String> {
        if !self.approved || self.enabled.is_some() {
            return Err("Approve both layers first.".into());
        }
        self.enabled = Some(self.review.enable(s)?);
        Ok(())
    }

    fn invalidate(&mut self) {
        self.running = None;
        self.image = None;
        if let Some(enabled) = &mut self.enabled {
            enabled.invalidate();
        }
    }

    pub(super) fn start(&mut self, s: &Session, ctx: &egui::Context) -> Result<(), String> {
        self.invalidate();
        let enabled = self.enabled.as_mut().ok_or("Enable the blend first.")?;
        let job = enabled.start(s)?;
        let wake = ctx.clone();
        self.running = Some(
            PreviewTask::start_reviewed(&self.review.package().status.digest, move |stop| job.render(&stop), move || wake.request_repaint())
                .inspect_err(|_| enabled.invalidate())?,
        );
        Ok(())
    }

    pub(super) fn poll(&mut self, s: &Session) -> Option<Result<(), String>> {
        let outcome = self.running.as_ref()?.poll()?;
        self.running = None;
        Some(
            outcome
                .and_then(|preview| self.enabled.as_mut().ok_or("Enable the blend first.")?.accept(s, preview))
                .map(|(size, rgba)| self.image = Some(Thumbnail::Pixels(size, rgba)))
                .inspect_err(|_| self.invalidate()),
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
        ui.label(tl!("Read both layers across the canvas. A selection scales the source once. Outside it, the backdrop remains."));
        ui.label(tl!("Apply hides both originals and adds one editable blended layer above them. Undo restores both."));
        if self.enabled.is_none() {
            ui.strong(tl!("Off"));
            ui.checkbox(&mut self.approved, tl!("Approve these layers, coverage and output"));
            if ui.add_enabled(self.approved, egui::Button::new(tl!("Enable for this target"))).clicked() {
                *action = Some(Action::MixEnable);
            }
        } else if self.running.is_some() {
            ui.label(tl!("Rendering private preview…"));
            if ui.button(tl!("Stop preview")).clicked() {
                self.invalidate();
                announce(ui.ctx(), tl!("Preview stopped.").to_string(), Politeness::Polite);
            }
        } else {
            if ui.button(tl!("Preview blend")).clicked() {
                self.invalidate();
                *action = Some(Action::MixPreview);
            }
            if let Some(image) = &mut self.image {
                let caption = ui.label(tl!("Blended layer alone · 8-bit display preview with transparency. HDR values remain in the 32-bit layer."));
                let texture = image.texture(ui.ctx(), "Layer blend", egui::TextureOptions::LINEAR);
                ui.add(egui::Image::new(&texture).max_width(ui.available_width()).max_height(360.).maintain_aspect_ratio(true)).labelled_by(caption.id);
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tl!("Disable and discard preview")).clicked() {
                self.invalidate();
                *action = Some(Action::Discard);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if ui.button(tl!("Choose .craftplugin…")).clicked() {
                self.invalidate();
                *action = Some(Action::Choose);
            }
        });
    }
}
