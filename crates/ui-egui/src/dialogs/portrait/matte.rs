#[cfg(not(target_arch = "wasm32"))]
pub(super) mod stroke_files;

use super::{Action, Politeness, PreviewTask, Thumbnail, announce};
use photocraft_engine::{
    Session,
    portrait_cmds::matte::{EnabledMatte, MatteResult, MatteReview, PaintControls, PenSample, StrokeGuide},
};

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum View {
    Before,
    #[default]
    After,
    Coverage,
}

#[derive(Default)]
struct Comparison {
    view: View,
    before: Option<Thumbnail>,
    coverage: Option<Thumbnail>,
}

#[derive(Default)]
struct Refresh {
    live: bool,
    due: Option<f64>,
}

impl Refresh {
    fn schedule(&mut self, now: f64, ready: bool) {
        self.due = (self.live && ready).then_some(now + 0.25);
    }

    fn take_due(&mut self, now: f64) -> bool {
        if self.due.is_some_and(|at| now >= at) {
            self.due = None;
            return true;
        }
        false
    }
}

pub(super) struct Form {
    #[cfg(not(target_arch = "wasm32"))]
    files: stroke_files::Files,
    defaults: Option<PaintControls>,
    comparison: Comparison,
    refresh: Refresh,
    review: MatteReview,
    chosen: bool,
    reference: Option<usize>,
    pad: Option<Pad>,
    pub(super) tablet: bool,
    pub(super) enabled: Option<EnabledMatte>,
    preview: Option<Thumbnail>,
    running: Option<PreviewTask<MatteResult>>,
}

impl Form {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn new(review: MatteReview) -> Self {
        Self {
            files: stroke_files::Files::default(),
            defaults: None,
            comparison: Comparison::default(),
            refresh: Refresh::default(),
            review,
            reference: None,
            pad: None,
            tablet: false,
            chosen: false,
            enabled: None,
            preview: None,
            running: None,
        }
    }

    pub(super) fn ready(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.files.pending() {
            return false;
        }
        self.enabled.is_some() && self.preview.is_some() && self.comparison.view == View::After
    }

    pub(super) fn enable(&mut self, s: &Session) -> Result<(), String> {
        if !self.chosen || self.enabled.is_some() {
            return Err("Choose the target first.".into());
        }
        let enabled = self.review.enable(s)?;
        self.pad = enabled.stroke_guide(s)?.map(Pad::new);
        self.defaults = enabled.paint_controls();
        self.enabled = Some(enabled);
        Ok(())
    }

    fn invalidate(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.files.reset();
        self.refresh.due = None;
        self.comparison = Comparison::default();
        self.running = None;
        self.preview = None;
        if let Some(tool) = &mut self.enabled {
            tool.invalidate();
        }
    }

    pub(super) fn preview(&mut self, s: &Session, ctx: &egui::Context) -> Result<(), String> {
        self.invalidate();
        let enabled = self.enabled.as_mut().ok_or("Enable the tool first.")?;
        let job = if let Some(pad) = &self.pad { enabled.start_strokes(s, &pad.strokes)? } else { enabled.start(s)? };
        let wake = ctx.clone();
        self.running = Some(
            PreviewTask::start_reviewed(&self.review.package().status.digest, move |stop| job.render(&stop), move || wake.request_repaint())
                .inspect_err(|_| self.invalidate())?,
        );
        Ok(())
    }

    pub(super) fn poll(&mut self, s: &Session) -> Option<Result<(), String>> {
        let result = self.running.as_ref()?.poll()?;
        self.running = None;
        Some(
            result
                .and_then(|r| self.enabled.as_mut().ok_or("Enable the tool first.")?.accept(s, r))
                .map(|(size, rgba)| {
                    if let Some(pair) = self.enabled.as_mut().and_then(EnabledMatte::take_comparison) {
                        self.comparison.before = Some(Thumbnail::Pixels(size, pair.before));
                        self.comparison.coverage = pair.coverage.map(|bytes| Thumbnail::Pixels(size, bytes));
                    }
                    self.preview = Some(Thumbnail::Pixels(size, rgba));
                })
                .inspect_err(|_| self.invalidate()),
        )
    }

    fn paint_panel(&mut self, ui: &mut egui::Ui, retouch: bool) -> bool {
        let (Some(pad), Some(defaults), Some(tool)) = (&mut self.pad, &self.defaults, &mut self.enabled) else { return false };
        let Some(mut controls) = tool.paint_controls() else { return false };
        ui.label(tl!("Brush settings replay all strokes. Click a value to type."));
        ui.add(egui::Slider::new(&mut controls.radius, 0.5..=64.).text(tl!("Radius")).suffix(" px"));
        ui.add(egui::Slider::new(&mut controls.hardness, 0.0..=1.).text(tl!("Hardness")));
        ui.add(egui::Slider::new(&mut controls.flow, 0.0..=1.).text(tl!("Flow")));
        if let Some(r) = &mut controls.retouch {
            ui.add(egui::Slider::new(&mut r.detail_radius, 1..=r.tone_radius - 1).text(tl!("Detail radius")).suffix(" px"));
            ui.add(egui::Slider::new(&mut r.tone_radius, r.detail_radius + 1..=256).text(tl!("Tone radius")).suffix(" px"));
            ui.add(egui::Slider::new(&mut r.tone_smoothing, 0.0..=1.).text(tl!("Tone smoothing")));
            ui.add(egui::Slider::new(&mut r.texture_gain, 0.0..=2.).text(tl!("Texture gain")));
        }
        if ui.button(tl!("Reset to package defaults")).clicked() {
            controls.clone_from(defaults);
        }
        let radius = controls.radius;
        let edited = tool.paint_controls().as_ref() != Some(&controls);
        if edited && let Err(e) = tool.set_paint_controls(controls) {
            ui.label(e);
        }
        let was_drawing = pad.drawing;
        let paths_changed = pad.show(ui, self.tablet, retouch, radius);
        let changed = paths_changed || edited;
        #[cfg(not(target_arch = "wasm32"))]
        if paths_changed {
            self.files.forget_previous();
        }
        let released = was_drawing && !pad.drawing;
        let ready = pad.ready();
        if changed {
            self.invalidate();
        }
        let now = ui.input(|i| i.time);
        let toggled = ui.checkbox(&mut self.refresh.live, tl!("Auto-preview after edits")).changed();
        if changed || released || toggled {
            self.refresh.schedule(now, ready && self.running.is_none() && self.preview.is_none());
        }
        if !ui.is_enabled() {
            return false;
        }
        if self.refresh.take_due(now) {
            return ready;
        }
        if let Some(due) = self.refresh.due {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(due - now));
        }
        false
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let update = self.review.pattern_update();
        if let Some(saved) = &update {
            let (id, [a, b, c], digest) = saved.package();
            ui.heading(tl!("Saved Pattern"));
            ui.label(format!("{id} · {a}.{b}.{c}"));
            ui.monospace(format!("SHA-256 {digest}"));
            ui.label(saved.description());
            ui.separator();
            ui.heading(tl!("Proposed update"));
            ui.label(tl!("Keeps your tile size, seed and relief unless you edit them. Colors, cells, detail, threshold and feather come from the newer version. PhotoCraft renders the whole document privately for comparison."));
        }
        let offer = self.review.package();
        let [a, b, c] = offer.status.version;
        ui.heading(&offer.tool.title);
        ui.label(format!("{} · {a}.{b}.{c}", offer.status.id));
        ui.monospace(format!("SHA-256 {}", offer.status.digest));
        let sources = self.review.alpha_choices();
        let develop = sources.is_some();
        if (!self.review.is_curves() || develop) && !self.review.regenerating_pattern() {
            ui.label(offer.tool.command.permission());
        }
        if self.pad.is_some() {
            ui.label(tl!("Package defaults"));
        }
        ui.label(self.review.settings());
        if update.is_some() {
            let changes = self.review.pattern_changes();
            if changes.is_empty() {
                ui.label(tl!("Settings unchanged. Apply still replaces the saved package version and digest."));
            } else {
                ui.strong(tl!("Changed settings · saved → proposed"));
                for change in changes {
                    ui.label(change);
                }
            }
        }
        let retouch = self.review.is_retouch();
        let pattern = self.review.pattern_period();
        let matching = self.review.match_references().next().is_some();
        if matching {
            ui.label(tl!(
                "Choose a reference. Match compares selected pixels on both layers. One undo removes the clipped Curves layer and its editable selection mask."
            ));
            if self.enabled.is_none() {
                let mut selected = None;
                for (index, label) in self.review.match_references().enumerate() {
                    if ui.radio_value(&mut self.reference, Some(index), format!("{} · {label}", tl!("Reference"))).changed() {
                        selected = Some(index);
                    }
                }
                if let Some(index) = selected {
                    self.chosen = false;
                    if let Err(error) = self.review.choose_match_reference(index) {
                        self.reference = None;
                        ui.label(error);
                    }
                }
            }
        } else if let Some(sources) = sources {
            ui.label(tl!("Choose two different saved channels in order. The selection stays unchanged. One undo removes the new alpha and all adjustments with their separate masks."));
            if self.enabled.is_none()
                && let Some((choices, name)) = self.review.alpha_inputs()
            {
                for (slot, label) in choices.iter_mut().zip([tl!("First alpha"), tl!("Second alpha")]) {
                    for (index, source) in &sources {
                        if ui.radio_value(slot, Some(*index), format!("{label} · {source}")).changed() {
                            self.chosen = false;
                        }
                    }
                }
                let label = ui.label(tl!("New channel name"));
                if ui.add(egui::TextEdit::singleline(name).char_limit(64)).labelled_by(label.id).changed() {
                    self.chosen = false;
                }
            }
        } else if self.review.is_finish() {
            ui.label(tl!("Read selected pixels and selection coverage. PhotoCraft privately previews the whole document. Each new layer has its own editable mask. One undo removes all additions."));
        } else if self.review.is_curves() {
            ui.label(tl!(
                "The package uses selection coverage only. PhotoCraft renders the document privately for preview. Each adjustment has its own editable copy of the same mask. One undo removes all listed adjustments."
            ));
        } else if self.review.is_filter() {
            ui.label(tl!("Read selection coverage and fully selected pixels only. Partial selection and gaps stay transparent. One undo removes the new layer. Hide the source to inspect transparency."));
        } else if let Some(mut period) = pattern {
            if self.enabled.is_none()
                && let Some(available) = self.review.pattern_regeneration_available()
            {
                match available {
                    Ok(()) => {
                        let mut regenerate = self.review.regenerating_pattern();
                        if ui.checkbox(&mut regenerate, tl!("Regenerate this layer and its four saved channels")).changed() {
                            self.chosen = false;
                            if let Err(error) = self.review.set_pattern_regeneration(regenerate) {
                                ui.label(error);
                            }
                            ui.ctx().request_repaint();
                            return;
                        }
                    }
                    Err(error) => {
                        ui.label(error);
                    }
                }
            }
            if self.review.regenerating_pattern() {
                ui.label(tl!(
                    "Preview checks all five outputs for edits. Apply replaces their pixels in one undo step. Masks and layer settings stay unchanged."
                ));
            } else {
                ui.label(tl!("Generate across the whole canvas, ignoring selections. One undo removes the RGBA layer and four saved channels."));
            }
            ui.label(tl!("Height is linear from 0 to 1. Tile normals point right, down and out along +X, +Y and +Z. Each channel stores (component + 1) / 2."));
            if self.enabled.is_none() {
                if let Some((mut seed, mut relief)) = self.review.pattern_controls() {
                    let seed_label = ui.label(tl!("Seed"));
                    let seed_edit = ui.add(egui::DragValue::new(&mut seed)).labelled_by(seed_label.id);
                    let relief_edit = ui.add(egui::Slider::new(&mut relief, 0.0..=1.0).text(tl!("Relief")));
                    if seed_edit.changed() || relief_edit.changed() {
                        self.chosen = false;
                        if let Err(error) = self.review.set_pattern_controls(seed, relief) {
                            ui.label(error);
                            return;
                        }
                    }
                }
                let [width, height] = self.review.canvas_size();
                let x = ui.add(egui::Slider::new(&mut period[0], 1..=width).text(tl!("Tile width")).suffix(" px"));
                let y = ui.add(egui::Slider::new(&mut period[1], 1..=height).text(tl!("Tile height")).suffix(" px"));
                if x.changed() || y.changed() {
                    self.chosen = false;
                    if let Err(error) = self.review.set_pattern_period(period) {
                        ui.label(error);
                        return;
                    }
                }
            }
        } else if self.review.channel().is_some() {
            ui.label(tl!("Create one saved alpha channel. The layer, mask, selection and existing channels stay unchanged."));
            if self.enabled.is_none()
                && let Some(channel) = self.review.channel_mut()
            {
                use photocraft_doc::ColorIndicates;
                let label = ui.label(tl!("New channel name"));
                let name = ui.add(egui::TextEdit::singleline(&mut channel.name).char_limit(64)).labelled_by(label.id);
                let masked = ui.radio_value(&mut channel.indicates, ColorIndicates::MaskedAreas, tl!("Masked Areas · white selects"));
                let selected = ui.radio_value(&mut channel.indicates, ColorIndicates::SelectedAreas, tl!("Selected Areas · black selects"));
                if name.changed() || masked.changed() || selected.changed() {
                    self.chosen = false;
                }
            }
        } else if retouch {
            ui.label(tl!("Paint on selected pixels. Apply adds one clipped layer in one undo step. The source stays unchanged."));
        } else {
            ui.label(tl!("Read the active layer, raw mask and selection locally. Apply writes only the chosen destination in one undo step."));
        }
        ui.separator();
        if self.enabled.is_none() {
            ui.strong(tl!("Off"));
            ui.add_enabled_ui(!matching || self.reference.is_some(), |ui| {
                if update.is_some() {
                    ui.label(self.review.destination());
                    ui.checkbox(&mut self.chosen, tl!("Update this layer and its four channels to the version shown"));
                } else {
                    ui.checkbox(&mut self.chosen, self.review.destination());
                }
            });
            if ui
                .add_enabled(self.chosen, egui::Button::new(if update.is_some() { tl!("Enable this update") } else { tl!("Enable for this target") }))
                .clicked()
            {
                *action = Some(Action::MatteEnable);
            }
        } else {
            ui.strong(self.review.destination());
            if self.paint_panel(ui, retouch) {
                *action = Some(Action::MattePreview);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if !retouch && self.running.is_none() && action.is_none() {
                self.stroke_files(ui, action);
                if self.files.pending() {
                    return;
                }
            }
            if self.running.is_some() {
                ui.label(tl!("Rendering private preview…"));
                if ui.button(tl!("Stop preview")).clicked() {
                    self.invalidate();
                    announce(ui.ctx(), tl!("Preview stopped.").to_string(), Politeness::Polite);
                }
            } else if ui
                .add_enabled(
                    self.pad.as_ref().is_none_or(Pad::ready),
                    egui::Button::new(if self.review.is_filter() {
                        tl!("Preview filtered layer")
                    } else if self.review.is_curves() || self.review.is_finish() {
                        tl!("Preview color and mask")
                    } else if update.is_some() {
                        tl!("Preview update")
                    } else if pattern.is_some() {
                        tl!("Preview pattern")
                    } else if retouch {
                        tl!("Preview retouch")
                    } else {
                        tl!("Preview coverage")
                    }),
                )
                .clicked()
            {
                self.invalidate();
                *action = Some(Action::MattePreview);
            }
            if self.comparison.before.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.comparison.view, View::Before, tl!("Before"));
                    ui.selectable_value(&mut self.comparison.view, View::After, tl!("After"));
                    if self.comparison.coverage.is_some() {
                        ui.selectable_value(&mut self.comparison.view, View::Coverage, tl!("Coverage"));
                    }
                });
            }
            let image = match self.comparison.view {
                View::After => &mut self.preview,
                View::Before => &mut self.comparison.before,
                View::Coverage => &mut self.comparison.coverage,
            };
            if let Some(image) = image {
                if let Some(proposal) = self.enabled.as_ref().and_then(EnabledMatte::match_proposal) {
                    ui.label(proposal);
                    ui.label(tl!("Confidence reflects sample coverage and channel spread. Check the color match visually."));
                }
                let caption = ui.label(if update.is_some() {
                    if self.comparison.view == View::Before {
                        tl!("Current document composite · return to After to apply.")
                    } else {
                        tl!("Updated document composite · Apply replaces all five planes and saves the new version. Undo restores the original.")
                    }
                } else if self.comparison.view == View::Before {
                    if retouch { tl!("Original selected pixels · return to After to apply.") } else { tl!("Original raw mask · a new mask starts black. Return to After to apply.") }
                } else if self.comparison.view == View::Coverage {
                    tl!("Correction weight including selection · return to After to apply.")
                } else if self.review.is_filter() {
                    tl!("Fully selected bounds · isolated output above, alpha below. White is opaque.")
                } else if self.review.is_finish() {
                    tl!("Full canvas · combined color above, generated mask below. White reveals each result and black protects the image.")
                } else if develop {
                    tl!("Full canvas · combined color without proofing or gamut warnings above, saved alpha and adjustment masks below. White applies each adjustment.")
                } else if self.review.is_curves() {
                    tl!("Full canvas · combined color without proofing or gamut warnings above, selection mask below. White applies each adjustment, black protects the image.")
                } else if let Some(channel) = self.review.channel() {
                    if channel.indicates == photocraft_doc::ColorIndicates::SelectedAreas {
                        tl!("Saved channel · black is fully selected, white is empty.")
                    } else {
                        tl!("Saved channel · white is fully selected, black is empty.")
                    }
                } else if pattern.is_some() {
                    tl!("Top row, color with transparency and alpha. Bottom row, height and encoded XYZ normals.")
                } else if retouch {
                    tl!("Corrected selection · source alpha preserved")
                } else {
                    tl!("Raw coverage · black is empty, white is full. Mask density and feather are unchanged.")
                });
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

struct Pad {
    numeric: bool,
    pixel: [i32; 2],
    force: f32,
    angle: [f32; 2],
    origin: egui::Vec2,
    image: Thumbnail,
    extent: egui::Vec2,
    pressure: bool,
    tilt: bool,
    strokes: Vec<Vec<PenSample>>,
    drawing: bool,
    // A rejected first sample leaves the existing paths valid for preview, saving and undo.
    rejected: Option<String>,
    error: Option<String>,
}

impl Pad {
    fn new(guide: StrokeGuide) -> Self {
        Self {
            numeric: false,
            pixel: std::array::from_fn(|i| (guide.origin[i] + guide.extent[i] * 0.5) as i32),
            force: 1.,
            angle: [0.; 2],
            origin: egui::vec2(guide.origin[0], guide.origin[1]),
            image: Thumbnail::Pixels(guide.size, guide.rgba),
            extent: egui::vec2(guide.extent[0], guide.extent[1]),
            pressure: guide.pressure,
            tilt: guide.tilt,
            strokes: Vec::new(),
            drawing: false,
            rejected: None,
            error: None,
        }
    }

    fn ready(&self) -> bool {
        !self.drawing && !self.strokes.is_empty() && self.error.is_none()
    }

    fn record(&mut self, mut sample: PenSample) -> Result<bool, String> {
        if !self.drawing && self.strokes.len() >= 64 {
            return Err(tl!("Remove a stroke before drawing more.").to_string());
        }
        if self.pressure && sample.pressure.is_none() {
            return Err(if self.drawing {
                tl!("Remove the last stroke and use a pressure pen with tablet pressure enabled.").to_string()
            } else {
                tl!("Use a pressure pen with tablet pressure enabled or place a dab by number.").to_string()
            });
        }
        if !self.drawing {
            self.strokes.push(Vec::new());
            self.drawing = true;
            self.rejected = None;
        }
        let stroke = self.strokes.last_mut().ok_or("Missing stroke.")?;
        if sample.tilt == Some([0.; 2]) && !stroke.iter().any(|p| p.tilt.is_some()) {
            sample.tilt = None;
        }
        if sample.tilt.is_some() && !stroke.iter().any(|p| p.tilt.is_some()) {
            for p in stroke.iter_mut().filter(|p| p.pressure.is_some() && p.tilt.is_none()) {
                p.tilt = Some([0.; 2]);
            }
        }
        if stroke.last() == Some(&sample) {
            return Ok(false);
        }
        if stroke.len() >= 256 {
            return Err(tl!("Stroke exceeds 256 samples. Remove it and draw shorter strokes.").to_string());
        }
        stroke.push(sample);
        Ok(true)
    }

    fn record_pointer(&mut self, sample: PenSample, report: impl FnOnce(String)) -> bool {
        match self.record(sample) {
            Ok(edit) => edit,
            Err(message) => {
                if self.rejected.as_ref() != Some(&message) {
                    report(message.clone());
                }
                if self.drawing {
                    self.error = Some(message);
                } else {
                    self.rejected = Some(message);
                }
                false
            }
        }
    }

    fn remove_strokes(&mut self, all: bool) {
        if all {
            self.strokes.clear();
        } else {
            self.strokes.pop();
        }
        self.drawing = false;
        self.rejected = None;
        self.error = None;
    }

    fn add_dab(&mut self) -> Result<bool, String> {
        let sample = PenSample {
            x: self.pixel[0] as f32 + 0.5,
            y: self.pixel[1] as f32 + 0.5,
            pressure: (self.pressure || self.tilt).then_some(self.force),
            tilt: self.tilt.then_some(self.angle),
        };
        if self.tilt && self.angle == [0.; 2] {
            return Err(tl!("Enter a nonzero tilt for this brush.").to_string());
        }
        let result = self.record(sample);
        self.drawing = false;
        result
    }

    fn show(&mut self, ui: &mut egui::Ui, tablet: bool, retouch: bool, radius: f32) -> bool {
        if retouch {
            ui.label(tl!("Original selection · draw where you want the correction. Lines show stroke paths."));
        } else {
            ui.label(tl!("Paint on the sampled selection. White allows full coverage. Lines show paths. Preview shows the resulting mask."));
        }
        if self.pressure {
            ui.label(tl!("Use pen pressure or enter a dab by number."));
        }
        if self.tilt {
            ui.label(tl!("Tilt the pen during each stroke or enter tilt by number."));
        }
        let texture = self.image.texture(ui.ctx(), "Brush selection", egui::TextureOptions::NEAREST);
        let scale = (ui.available_width().max(1.) / self.extent.x).min(240. / self.extent.y);
        let response = ui.add(
            egui::Image::from_texture(&texture)
                .maintain_aspect_ratio(false)
                .fit_to_exact_size(self.extent * scale)
                .sense(egui::Sense::click_and_drag())
                .alt_text(tl!("Paint editable brush paths on the selection.")),
        );
        let rect = response.rect;
        let frame = craft::ui::runtime::pointer::frame(ui.ctx());
        let down = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        let mut changed = false;
        if self.error.is_none()
            && (!self.drawing || ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) || frame.sample.is_some())
            && (down || (!self.drawing && response.clicked_by(egui::PointerButton::Primary)))
            && let Some(pos) = response.interact_pointer_pos().filter(|p| rect.contains(*p))
        {
            let pen = frame.sample.filter(|_| tablet);
            let point = self.origin + (pos - rect.min) / scale;
            let sample = PenSample {
                x: point.x,
                y: point.y,
                pressure: pen.map(|p| p.pressure),
                tilt: pen.filter(|_| frame.kind == craft::behavior::PointerKind::Pen).map(|p| p.tilt.map(|v| (v / std::f32::consts::FRAC_PI_2).clamp(-1., 1.))),
            };
            changed = self.record_pointer(sample, |message| {
                announce(ui.ctx(), message, Politeness::Polite);
            });
        }
        if !down && self.drawing {
            self.drawing = false;
            if self.error.is_none() && self.tilt && self.strokes.last().is_some_and(|stroke| stroke.iter().any(|p| p.tilt.is_none())) {
                let error = tl!("Missing tilt. Remove the last stroke and try again with a tilt pen.").to_string();
                announce(ui.ctx(), error.clone(), Politeness::Polite);
                self.error = Some(error);
            }
            ui.ctx().request_repaint();
        }
        ui.checkbox(&mut self.numeric, tl!("Place a dab by number"));
        if self.numeric {
            ui.label(tl!("Document pixels from zero. Each dab adds one stroke."));
            for (i, label) in [tl!("X pixel"), tl!("Y pixel")].into_iter().enumerate() {
                let first = self.origin[i] as i32;
                let last = first + self.extent[i] as i32 - 1;
                ui.add(egui::Slider::new(&mut self.pixel[i], first..=last).text(label));
            }
            if self.pressure || self.tilt {
                ui.add(egui::Slider::new(&mut self.force, 0.0..=1.).text(tl!("Dab pressure")));
            }
            if self.tilt {
                ui.add(egui::Slider::new(&mut self.angle[0], -1.0..=1.).text(tl!("Tilt X")));
                ui.add(egui::Slider::new(&mut self.angle[1], -1.0..=1.).text(tl!("Tilt Y")));
            }
            let valid = !self.tilt || self.angle != [0.; 2];
            if !valid {
                ui.label(tl!("Set a nonzero tilt for this brush."));
            }
            if ui.add_enabled(valid && !self.drawing && self.strokes.len() < 64 && self.error.is_none(), egui::Button::new(tl!("Add dab"))).clicked() {
                match self.add_dab() {
                    Ok(edit) => changed |= edit,
                    Err(error) => self.error = Some(error),
                }
            }
        }
        let painter = ui.painter_at(rect);
        let center = response.hover_pos().or_else(|| {
            self.numeric.then(|| {
                let pixel = egui::vec2(self.pixel[0] as f32 + 0.5, self.pixel[1] as f32 + 0.5);
                rect.min + (pixel - self.origin) * scale
            })
        });
        if let Some(center) = center {
            for (width, color) in [(3., ui.visuals().extreme_bg_color), (1., ui.visuals().strong_text_color())] {
                painter.circle_stroke(center, (radius * scale).max(1.), egui::Stroke::new(width, color));
            }
        }
        for stroke in &self.strokes {
            let path: Vec<_> = stroke.iter().map(|p| rect.min + (egui::vec2(p.x, p.y) - self.origin) * scale).collect();
            for (width, color) in [(4., ui.visuals().extreme_bg_color), (2., ui.visuals().strong_text_color())] {
                if let [p] = path.as_slice() {
                    painter.circle_filled(*p, width, color);
                } else {
                    painter.add(egui::Shape::line(path.clone(), egui::Stroke::new(width, color)));
                }
            }
        }
        if let Some(error) = self.error.as_ref().or(self.rejected.as_ref()) {
            ui.label(error);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} / 64 {}", self.strokes.len(), tl!("strokes")));
            if let Some(p) = self.strokes.last().and_then(|s| s.last())
                && let Some(pressure) = p.pressure
            {
                ui.label(format!("{} {:.0}%", tl!("Pressure"), 100. * pressure));
                if let Some([x, y]) = p.tilt {
                    ui.label(format!("{} {x:.2}, {y:.2}", tl!("Tilt")));
                }
            }
            if ui.add_enabled(!self.strokes.is_empty(), egui::Button::new(tl!("Remove last stroke"))).clicked() {
                self.remove_strokes(false);
                announce(ui.ctx(), tl!("Last stroke removed.").to_string(), Politeness::Polite);
                changed = true;
            }
            if ui.button(tl!("Clear strokes")).clicked() {
                self.remove_strokes(true);
                announce(ui.ctx(), tl!("Strokes cleared.").to_string(), Politeness::Polite);
                changed = true;
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_edits_replace_the_deadline_and_clear_cancels_it() {
        let mut refresh = Refresh { live: true, due: None };
        refresh.schedule(1., true);
        refresh.schedule(1.2, true);
        assert!(!refresh.take_due(1.3));
        assert!(refresh.take_due(1.5));
        assert!(!refresh.take_due(2.));
        refresh.schedule(3., true);
        refresh.schedule(3.1, false);
        assert!(!refresh.take_due(4.));
    }

    #[test]
    fn numbered_dabs_keep_document_coordinates_and_explicit_dynamics() {
        let mut pad = Pad::new(StrokeGuide { origin: [17., 9.], size: [1, 1], rgba: vec![255; 4], extent: [1., 1.], pressure: true, tilt: true });
        assert!(pad.add_dab().is_err());
        assert!(pad.strokes.is_empty());
        pad.force = 0.35;
        pad.angle = [-0.25, 0.5];
        pad.add_dab().unwrap();
        assert!(pad.ready());
        assert_eq!(pad.strokes[0][0], PenSample { x: 17.5, y: 9.5, pressure: Some(pad.force), tilt: Some(pad.angle) });
        pad.add_dab().unwrap();
        assert_eq!(pad.strokes.len(), 2);
        pad.remove_strokes(false);
        assert_eq!(pad.strokes.len(), 1);
        assert!(pad.ready());
        pad.remove_strokes(true);
        assert!(!pad.ready());
    }

    #[test]
    fn pad_keeps_device_values_and_never_truncates_a_long_stroke_silently() {
        let mut pad = Pad::new(StrokeGuide { origin: [0., 0.], size: [1, 1], rgba: vec![255; 4], extent: [512., 512.], pressure: true, tilt: true });
        let p = PenSample { x: 0., y: 0., pressure: Some(0.33), tilt: Some([0., 0.]) };
        assert!(pad.record(p).unwrap());
        assert!(!pad.record(p).unwrap());
        assert_eq!(pad.strokes[0][0].tilt, None);
        let tilted = PenSample { x: 1., tilt: Some([0.1, -0.2]), ..p };
        assert!(pad.record(tilted).unwrap());
        assert_eq!(pad.strokes[0], vec![p, tilted]);
        for i in 2..256 {
            assert!(pad.record(PenSample { x: i as f32, ..tilted }).unwrap());
        }
        assert!(pad.record(p).is_err());
        assert_eq!(pad.strokes[0].len(), 256);
        assert!(pad.record(PenSample { pressure: None, ..p }).is_err());
    }
}
