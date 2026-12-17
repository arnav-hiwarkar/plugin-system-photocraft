use super::{Action, Politeness, PreviewTask, Thumbnail, announce};
use photocraft_engine::{
    Session,
    portrait_cmds::fusion::{Enabled, Preview, Review},
};

pub(super) struct Form {
    review: Review,
    approved: bool,
    manual: bool,
    offsets: [[i32; 2]; 2],
    pub(super) enabled: Option<Enabled>,
    running: Option<PreviewTask<Preview>>,
    image: Option<Thumbnail>,
}

impl Form {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn new(review: Review) -> Self {
        Self { offsets: review.offsets(), manual: false, review, approved: false, enabled: None, running: None, image: None }
    }

    pub(super) fn ready(&self) -> bool {
        self.enabled.is_some() && self.running.is_none() && self.image.is_some()
    }

    pub(super) fn enable(&mut self, s: &Session) -> Result<(), String> {
        if !self.approved || self.enabled.is_some() {
            return Err("Approve all three exposures first.".into());
        }
        self.enabled = Some(self.review.enable(s, self.manual.then_some(self.offsets))?);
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
        let enabled = self.enabled.as_mut().ok_or("Enable the HDR merge first.")?;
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
                .and_then(|preview| self.enabled.as_mut().ok_or("Enable the HDR merge first.")?.accept(s, preview))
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
        ui.label(tl!("Read all three full canvas exposures. Preserve middle alpha and hidden color."));
        ui.label(tl!("Apply hides the originals and inserts one editable 32-bit layer above them. Undo restores all three."));
        ui.label(tl!("Offsets sample each outer layer from the middle pixel. Positive X goes right and positive Y goes down."));
        if self.enabled.is_none() {
            let mut changed = ui.checkbox(&mut self.manual, tl!("Override package alignment with fixed offsets")).changed();
            if self.manual {
                for (name, pair) in [tl!("Bottom"), tl!("Top")].into_iter().zip(&mut self.offsets) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(name);
                        for (axis, value) in ["X", "Y"].into_iter().zip(pair) {
                            let label = ui.label(axis);
                            changed |= ui.add(egui::DragValue::new(value).suffix(" px")).labelled_by(label.id).changed();
                        }
                    });
                }
            }
            if changed {
                self.approved = false;
            }
            ui.strong(tl!("Off"));
            ui.checkbox(&mut self.approved, tl!("Approve this order, alignment and output"));
            if ui.add_enabled(self.approved, egui::Button::new(tl!("Enable for this target"))).clicked() {
                *action = Some(Action::FusionEnable);
            }
        } else if self.running.is_some() {
            ui.label(tl!("Rendering private preview…"));
            if ui.button(tl!("Stop preview")).clicked() {
                self.invalidate();
                announce(ui.ctx(), tl!("Preview stopped.").to_string(), Politeness::Polite);
            }
        } else {
            if ui.button(tl!("Preview HDR merge")).clicked() {
                self.invalidate();
                *action = Some(Action::FusionPreview);
            }
            if let Some(alignment) = self.enabled.as_ref().and_then(Enabled::alignment) {
                for ((label, [x, y]), score) in [tl!("Bottom"), tl!("Top")].into_iter().zip(alignment.offsets).zip(alignment.confidence) {
                    let quality = if alignment.manual { tl!("Manual").to_string() } else { format!("{} {score:.3}", tl!("Confidence")) };
                    ui.label(format!("{label} · X {x:+} · Y {y:+} px · {quality}"));
                }
                if ui.button(tl!("Correct offsets and review again")).clicked() {
                    self.invalidate();
                    self.enabled = None;
                    self.approved = false;
                    self.manual = true;
                    self.offsets = alignment.offsets;
                }
            }
            if let Some([low, high]) = self.enabled.as_ref().and_then(Enabled::visible_range) {
                ui.label(format!("{} {low:.4} … {high:.4}", tl!("Visible linear RGB range")));
            }
            if let Some(image) = &mut self.image {
                let caption = ui.label(tl!("Merged layer alone · 8-bit display clips shadows and highlights. The 32-bit layer retains the full range."));
                let texture = image.texture(ui.ctx(), "HDR merge", egui::TextureOptions::LINEAR);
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
