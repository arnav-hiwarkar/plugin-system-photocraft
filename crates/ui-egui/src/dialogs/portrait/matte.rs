use super::{Action, Politeness, PreviewTask, Thumbnail, announce};
use photocraft_engine::{
    Session,
    portrait_cmds::matte::{EnabledMatte, MatteResult, MatteReview, PenSample, StrokeGuide},
};

pub(super) struct Form {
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
        Self { review, reference: None, pad: None, tablet: false, chosen: false, enabled: None, preview: None, running: None }
    }

    pub(super) fn ready(&self) -> bool {
        self.enabled.is_some() && self.preview.is_some()
    }

    pub(super) fn enable(&mut self, s: &Session) -> Result<(), String> {
        if !self.chosen || self.enabled.is_some() {
            return Err("Choose the target first.".into());
        }
        let enabled = self.review.enable(s)?;
        self.pad = enabled.stroke_guide(s)?.map(Pad::new);
        self.enabled = Some(enabled);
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
        let enabled = self.enabled.as_mut().ok_or("Enable the tool first.")?;
        let job = if let Some(pad) = &self.pad { enabled.start_strokes(s, &pad.strokes)? } else { enabled.start(s)? };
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
                .and_then(|r| self.enabled.as_mut().ok_or("Enable the tool first.")?.accept(s, r))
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
        let sources = self.review.alpha_choices();
        let develop = sources.is_some();
        if (!self.review.is_curves() || develop) && !self.review.regenerating_pattern() {
            ui.label(offer.tool.command.permission());
        }
        ui.label(self.review.settings());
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
                ui.checkbox(&mut self.chosen, self.review.destination());
            });
            if ui.add_enabled(self.chosen, egui::Button::new(tl!("Enable for this target"))).clicked() {
                *action = Some(Action::MatteEnable);
            }
        } else {
            ui.strong(self.review.destination());
            if let Some(pad) = &mut self.pad
                && pad.show(ui, self.tablet, retouch)
            {
                self.invalidate();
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
            if let Some(image) = &mut self.preview {
                if let Some(proposal) = self.enabled.as_ref().and_then(EnabledMatte::match_proposal) {
                    ui.label(proposal);
                    ui.label(tl!("Confidence reflects sample coverage and channel spread. Check the color match visually."));
                }
                let caption = ui.label(if self.review.is_filter() {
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
    origin: egui::Vec2,
    image: Thumbnail,
    extent: egui::Vec2,
    pressure: bool,
    tilt: bool,
    strokes: Vec<Vec<PenSample>>,
    drawing: bool,
    error: Option<String>,
}

impl Pad {
    fn new(guide: StrokeGuide) -> Self {
        Self {
            origin: egui::vec2(guide.origin[0], guide.origin[1]),
            image: Thumbnail::Pixels(guide.size, guide.rgba),
            extent: egui::vec2(guide.extent[0], guide.extent[1]),
            pressure: guide.pressure,
            tilt: guide.tilt,
            strokes: Vec::new(),
            drawing: false,
            error: None,
        }
    }

    fn ready(&self) -> bool {
        !self.drawing && !self.strokes.is_empty() && self.error.is_none()
    }

    fn record(&mut self, mut sample: PenSample) -> Result<bool, String> {
        if !self.drawing {
            if self.strokes.len() >= 64 {
                return Err(tl!("Remove a stroke before drawing more.").to_string());
            }
            self.strokes.push(Vec::new());
            self.drawing = true;
        }
        if self.pressure && sample.pressure.is_none() {
            return Err(tl!("Remove the last stroke and use a pressure pen with tablet pressure enabled.").to_string());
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

    fn show(&mut self, ui: &mut egui::Ui, tablet: bool, retouch: bool) -> bool {
        if retouch {
            ui.label(tl!("Original selection · draw where you want the correction. Lines show stroke paths."));
        } else {
            ui.label(tl!("Paint on the sampled selection. White allows full coverage. Lines show paths. Preview shows the resulting mask."));
        }
        if self.pressure {
            ui.label(tl!("Pen pressure required."));
        }
        if self.tilt {
            ui.label(tl!("Tilt the pen during each stroke to confirm tilt support."));
        }
        let texture = self.image.texture(ui.ctx(), "Brush selection", egui::TextureOptions::NEAREST);
        let scale = (ui.available_width().max(1.) / self.extent.x).min(240. / self.extent.y);
        let response = ui.add(
            egui::Image::from_texture(texture)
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
            match self.record(sample) {
                Ok(edit) => changed = edit,
                Err(e) => {
                    announce(ui.ctx(), e.clone(), Politeness::Polite);
                    self.error = Some(e);
                    changed = true;
                }
            }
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
        let painter = ui.painter_at(rect);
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
        if let Some(error) = &self.error {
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
                self.strokes.pop();
                self.error = None;
                changed = true;
            }
            if ui.button(tl!("Clear strokes")).clicked() {
                self.strokes.clear();
                self.error = None;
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
