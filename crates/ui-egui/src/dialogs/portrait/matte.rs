use super::{Action, Politeness, PreviewTask, Thumbnail, announce};
use photocraft_engine::{
    Session,
    portrait_cmds::matte::{EnabledMatte, MatteResult, MatteReview},
};

pub(super) struct Form {
    review: MatteReview,
    chosen: bool,
    pub(super) enabled: Option<EnabledMatte>,
    preview: Option<Thumbnail>,
    running: Option<PreviewTask<MatteResult>>,
}

impl Form {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn new(review: MatteReview) -> Self {
        Self { review, chosen: false, enabled: None, preview: None, running: None }
    }

    pub(super) fn ready(&self) -> bool {
        self.enabled.is_some() && self.preview.is_some()
    }

    pub(super) fn enable(&mut self, s: &Session) -> Result<(), String> {
        if !self.chosen || self.enabled.is_some() {
            return Err("Choose the target first.".into());
        }
        self.enabled = Some(self.review.enable(s)?);
        Ok(())
    }

    fn invalidate(&mut self) {
        self.running = None;
        self.preview = None;
        if let Some(tool) = &mut self.enabled {
            tool.invalidate();
        }
    }

    pub(super) fn preview(&mut self, s: &Session, ctx: &egui::Context) -> Result<(), String> {
        self.invalidate();
        let job = self.enabled.as_mut().ok_or("Enable the mask tool first.")?.start(s)?;
        let wake = ctx.clone();
        self.running =
            Some(PreviewTask::start_interruptible(move |stop| job.render(&stop), move || wake.request_repaint()).inspect_err(|_| self.invalidate())?);
        Ok(())
    }

    pub(super) fn poll(&mut self, s: &Session) -> Option<Result<(), String>> {
        let result = self.running.as_ref()?.poll()?;
        self.running = None;
        Some(
            result
                .and_then(|r| self.enabled.as_mut().ok_or("Enable the mask tool first.")?.accept(s, r))
                .map(|(size, rgba)| self.preview = Some(Thumbnail::Pixels(size, rgba)))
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
        ui.label(self.review.settings());
        ui.label(tl!("Read the active layer, raw mask and selection locally. Apply writes only the chosen destination in one undo step."));
        ui.separator();
        if self.enabled.is_none() {
            ui.strong(tl!("Off"));
            ui.checkbox(&mut self.chosen, self.review.destination());
            if ui.add_enabled(self.chosen, egui::Button::new(tl!("Enable for this target"))).clicked() {
                *action = Some(Action::MatteEnable);
            }
        } else {
            ui.strong(self.review.destination());
            if self.running.is_some() {
                ui.label(tl!("Rendering private preview…"));
                if ui.button(tl!("Stop preview")).clicked() {
                    self.invalidate();
                    announce(ui.ctx(), tl!("Preview stopped.").to_string(), Politeness::Polite);
                }
            } else if ui.button(tl!("Preview coverage")).clicked() {
                self.invalidate();
                *action = Some(Action::MattePreview);
            }
            if let Some(image) = &mut self.preview {
                let caption = ui.label(tl!("Raw coverage · black is empty, white is full. Mask density and feather are unchanged."));
                let texture = image.texture(ui.ctx(), "Coverage preview", egui::TextureOptions::LINEAR);
                ui.add(egui::Image::new(&texture).max_width(ui.available_width()).max_height(360.0).maintain_aspect_ratio(true)).labelled_by(caption.id);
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
