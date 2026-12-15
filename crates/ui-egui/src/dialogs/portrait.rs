use craft::ui::contract::{Bind, Politeness, announce};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
use craft::ui::patterns::form_dialogs::FormDialog;
use photocraft_engine::color_cmds::ColorExt;
use photocraft_engine::portrait_cmds::{Control, Enabled, Parity, Preview, PreviewBackend, PreviewTask, Review, Settings};
use serde_json::json;

use crate::PhotocraftApp;

enum Action {
    #[cfg(not(target_arch = "wasm32"))]
    Choose,
    Bundle,
    Grade,
    Mend,
    Enable,
    Preview,
}

enum Thumbnail {
    Pixels([usize; 2], Vec<u8>),
    Uploaded(egui::TextureHandle),
}

impl Thumbnail {
    fn texture(&mut self, ctx: &egui::Context, name: &str, options: egui::TextureOptions) -> egui::TextureHandle {
        match self {
            Self::Uploaded(texture) => texture.clone(),
            Self::Pixels(size, pixels) => {
                let image = egui::ColorImage::from_rgba_unmultiplied(*size, pixels);
                let texture = ctx.load_texture(name, image, options);
                *self = Self::Uploaded(texture.clone());
                texture
            }
        }
    }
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
    display_key: Option<u64>,
    gpu: bool,
    compare: bool,
    report: Option<String>,
    reveal: bool,
    before: Option<Thumbnail>,
    show_before: bool,
    copy: bool,
    references: [Option<usize>; 2],
    donors: Vec<(String, Option<egui::TextureHandle>)>,
    scope: Option<String>,
    error: Option<String>,
    running: Option<PreviewTask<Preview>>,
    extent: [f32; 4],
    zoom: u8,
    pan: egui::Vec2,
    brushes: Vec<String>,
    values: Vec<f32>,
    grade: Option<f32>,
    repair: Option<(usize, f32, f32)>,
    closeup: Option<Thumbnail>,
    inspect: bool,
    changed: usize,
    brush: usize,
    pressure: f32,
    drawing: bool,
    point: Option<usize>,
    moving: bool,
    strokes: Vec<Vec<[f32; 3]>>,
    dirty: bool,
}

pub(super) fn open(app: &mut PhotocraftApp) -> Result<DialogId, String> {
    if app.session.active().is_none_or(|d| d.doc.selection.is_none()) {
        return Err(tl!("Select the area to retouch first. You can paint a selection in Quick Mask.").into());
    }
    Ok(app.framework.dialogs.open(Portrait::default()))
}

fn reference_title(slot: usize) -> &'static str {
    if slot == 0 { tl!("Read only · Reference 1") } else { tl!("Read only · Reference 2") }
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
                if ui.button(tl!("Import bundled Mend")).clicked() {
                    self.action = Some(Action::Mend);
                }
                if ui.button(tl!("Import bundled Grade")).clicked() {
                    self.action = Some(Action::Grade);
                }
            });
            if let Some(review) = &self.review {
                let offer = review.package();
                let [a, b, c] = offer.status.version;
                ui.label(format!("{}  {a}.{b}.{c}", offer.status.id));
                ui.label(format!("SHA-256  {}", offer.status.digest));
                ui.label(review.label.as_str());
                ui.label(tl!(offer.permission));
                if let Some(summary) = offer.field_summary() {
                    ui.label(summary);
                }
                if matches!(offer.settings, Settings::Mend { .. }) {
                    ui.label(tl!("Select damage plus clean surroundings. Only the painted area is repaired."));
                } else if offer.required.optics {
                    ui.label(tl!("Uses selected pixels only, in linear light. The selection bounds can cover up to 9,437,184 pixels at 8 bits or 2,097,152 pixels across 128 tiles at 16 or 32 bits."));
                } else if matches!(offer.settings, Settings::Grade { .. }) {
                    ui.label(tl!("Applies a color table to the selected pixels. Preserves opacity."));
                } else if offer.required.field_v1 {
                    ui.label(tl!("Applies a custom color field inside the mask."));
                }
                if offer.required.mask_paint {
                    ui.label(tl!("Uses a brush mask for painted coverage."));
                }
                if offer.required.pressure {
                    ui.label(tl!("Uses pen pressure while you paint the preview mask."));
                }
                if offer.required.reference {
                    ui.strong(tl!("Read and write only the selected pixels on the target above."));
                    let count = if offer.required.second_reference {
                        ui.label(tl!("Choose two different read-only layers for the same selection. Maximum selection bounds are 2,097,152 pixels."));
                        2
                    } else {
                        ui.label(tl!("Choose a read-only reference for the same selection. Maximum selection bounds are 4,194,304 pixels."));
                        1
                    };
                    if review.references().count() < count {
                        ui.label(tl!("Too few eligible layers. Add visible top-level RGB8 Normal pixel layers at full opacity without masks, clipping or styles and import again."));
                    } else {
                        for slot in 0..count {
                            let title = reference_title(slot);
                            let chosen = self.references[slot].and_then(|index| review.references().nth(index));
                            ui.strong(format!("{title}  {}", chosen.unwrap_or(tl!("Choose a layer"))));
                            ui.push_id(("reference", slot), |ui| {
                                for (index, label) in review.references().enumerate() {
                                    let mut selected = self.references[slot] == Some(index);
                                    let available = self.references[1 - slot] != Some(index);
                                    if ui.add_enabled(available, egui::Checkbox::new(&mut selected, format!("{title} · {label}"))).changed() {
                                        self.references[slot] = selected.then_some(index);
                                    }
                                }
                            });
                        }
                    }
                } else if review.can_copy() {
                    ui.checkbox(&mut self.copy, tl!("Apply to a new raster copy"));
                    if self.copy {
                        ui.label(tl!("Apply creates a corrected layer above this one and hides the original. Undo restores the original."));
                    } else {
                        ui.label(tl!("Apply changes pixels on the selected layer."));
                    }
                } else if !matches!(offer.settings, Settings::Mend { .. }) {
                    ui.label(tl!("Apply changes the selected layer. A new copy requires a visible unlinked top-level Normal layer without clipping, masks or styles at full opacity."));
                }
                let ready = (!offer.required.reference || self.references[0].is_some()) && (!offer.required.second_reference || self.references[1].is_some());
                if ui.add_enabled(ready, egui::Button::new(tl!("Enable for this selection"))).clicked() {
                    self.action = Some(Action::Enable);
                }
            }
        } else {
            ui.label(tl!("Enabled for this selection only"));
            if let Some(scope) = &self.scope {
                ui.label(scope.as_str());
            }
            if self.copy {
                ui.strong(tl!("Output to a new copy. Original will be hidden."));
            }
            if self.running.is_some() {
                ui.label(tl!("Rendering a private preview…"));
                ui.spinner();
                if ui.button(tl!("Stop preview")).clicked() {
                    self.running = None;
                    self.preview_error(ui.ctx(), tl!("Preview stopped. Adjust settings or preview again.").into());
                }
                return;
            }
            if let Some(enabled) = &self.enabled
                && !self.values.is_empty()
            {
                ui.horizontal(|ui| {
                    ui.label(tl!("Package controls"));
                    if ui.button(tl!("Reset controls")).clicked() {
                        self.values = enabled.package().defaults();
                        self.dirty = true;
                    }
                });
                ui.push_id("package controls", |ui| {
                    if !enabled.package().variations.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(tl!("Variations"));
                            for choice in &enabled.package().variations {
                                if ui.add_enabled(choice.values() != self.values.as_slice(), egui::Button::new(choice.name.as_str())).clicked() {
                                    self.dirty |= choice.select(&mut self.values);
                                }
                            }
                        });
                    }
                    self.dirty |= enabled.package().edit_srgb(&mut self.values, |label, rgb| {
                        ui.horizontal(|ui| {
                            let name = ui.label(label);
                            ui.color_edit_button_srgb(rgb).labelled_by(name.id).changed()
                        })
                        .inner
                    });
                    for (index, control) in enabled.package_controls().iter().enumerate() {
                        if enabled.package().control_visible(index, &self.values)
                            && let Some(value) = self.values.get_mut(index)
                        {
                            self.dirty |= ui.push_id(index, |ui| photocraft_engine::portrait_cmds::control_widget!(ui, control, value)).inner;
                        }
                    }
                });
            }
            if let Some((reach, texture, strength)) = &mut self.repair {
                self.dirty |= ui.add(egui::Slider::new(reach, 1..=128).text(tl!("Donor reach")).suffix(" px")).changed();
                self.dirty |= ui.add(egui::Slider::new(texture, 0.0..=1.0).text(tl!("Texture"))).changed();
                self.dirty |= ui.add(egui::Slider::new(strength, 0.0..=1.0).text(tl!("Repair strength"))).changed();
                if self.preview.is_none() {
                    ui.label(tl!("Preview the source, paint the damage and preview again."));
                }
            } else if let Some(strength) = &mut self.grade {
                self.dirty |= ui.add(egui::Slider::new(strength, 0.0..=1.0).text(tl!("Grade strength"))).changed();
            } else {
                let inputs = self.enabled.as_ref().and_then(|enabled| enabled.package().field);
                if inputs.is_none_or(|info| info.reads_mean || info.reads_source) {
                    self.dirty |= ui.add(egui::Slider::new(&mut self.radius, 1..=8).text(tl!("Radius")).suffix(" px")).changed();
                }
                if inputs.is_none_or(|info| info.reads_source) {
                    self.dirty |= ui.add(egui::Slider::new(&mut self.detail, 0.0..=200.0).text(tl!("Detail")).suffix("%")).changed();
                    self.dirty |= ui.add(egui::Slider::new(&mut self.tone, 0.0..=200.0).text(tl!("Tone")).suffix("%")).changed();
                }
            }
            if self.enabled.as_ref().is_some_and(Enabled::offers_gpu_preview) {
                self.dirty |= ui.checkbox(&mut self.gpu, tl!("Try GPU for preview")).changed();
                if self.gpu {
                    self.dirty |= ui.checkbox(&mut self.compare, tl!("Show detailed GPU differences")).changed();
                    ui.label(tl!("Experimental. Runs CPU too and uses it for any difference. Above 2,097,152 pixels only CPU runs."));
                }
            }
            if ui.button(tl!("Preview")).clicked() {
                self.action = Some(Action::Preview);
                self.dirty = true;
            }
            if self.preview.is_some() {
                if self.error.is_some() && self.dirty {
                    ui.strong(tl!("Previous preview · Apply unavailable"));
                }
                if let Some(report) = &self.report {
                    let status = ui.label(report);
                    if std::mem::take(&mut self.reveal) {
                        status.scroll_to_me(Some(egui::Align::TOP));
                    }
                }
                if !self.donors.is_empty() {
                    ui.columns(self.donors.len(), |columns| {
                        for (column, (label, texture)) in columns.iter_mut().zip(&self.donors) {
                            if let Some(texture) = texture {
                                column.label(label);
                                column.add(egui::Image::from_texture(texture).max_size(egui::vec2(144.0, 96.0)).alt_text(label.as_str()));
                            }
                        }
                    });
                }
                self.paint_mask(ui);
                if !self.dirty && self.repair.is_none() {
                    if self.changed == 0 {
                        ui.label(if self.copy {
                            tl!("No color changes. Apply will create an identical copy.")
                        } else {
                            tl!("No color changes. Adjust the controls and preview again.")
                        });
                    } else {
                        ui.label(format!("{} {}", tl!("Changed pixels"), self.changed));
                    }
                }
                if self.dirty && ui.button(tl!("Update preview")).clicked() {
                    self.action = Some(Action::Preview);
                }
                if self.dirty {
                    ui.label(tl!("Preview again to see the new settings and brush mask."));
                }
            }
        }
        if let Some(error) = &self.error {
            let message = ui.label(error.as_str());
            if std::mem::take(&mut self.reveal) {
                message.scroll_to_me(None);
            }
        }
    }

    fn paint_mask(&mut self, ui: &mut egui::Ui) {
        let Some(enabled) = &self.enabled else { return };
        let mut points = Control::points(enabled.package_controls());
        points.retain(|point| [point.x, point.y].into_iter().all(|axis| enabled.package().control_visible(axis, &self.values)));
        if self.point.is_some_and(|x| !points.iter().any(|point| point.x == x)) {
            self.point = None;
            self.moving = false;
        }
        if !points.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(tl!("Preview tool"));
                if ui.selectable_label(self.point.is_none(), tl!("Paint mask")).clicked() {
                    self.point = None;
                    self.moving = false;
                }
                for point in &points {
                    if ui.selectable_label(self.point == Some(point.x), point.label.as_str()).clicked() {
                        self.point = Some(point.x);
                        self.drawing = false;
                        self.inspect = false;
                        self.show_before = false;
                        self.moving = false;
                    }
                }
            });
        }
        let handle = points.iter().find(|point| self.point == Some(point.x));
        if let Some(point) = handle {
            ui.label(format!("{} · {}", point.label, tl!("Click or drag to position. Release to preview. You can also use the X and Y sliders.")));
            if let Ok([x, y]) = self.values.get_disjoint_mut([point.x, point.y]) {
                let [_, _, width, height] = self.extent;
                ui.horizontal_wrapped(|ui| {
                    ui.label(tl!("Move 1 px"));
                    for (label, dx, dy) in
                        [(tl!("Move left"), -1.0, 0.0), (tl!("Move right"), 1.0, 0.0), (tl!("Move up"), 0.0, -1.0), (tl!("Move down"), 0.0, 1.0)]
                    {
                        let next = ((*x + dx / width).clamp(0.0, 1.0), (*y + dy / height).clamp(0.0, 1.0));
                        if ui.add_enabled(next != (*x, *y), egui::Button::new(label)).clicked() {
                            (*x, *y) = next;
                            self.dirty = true;
                        }
                    }
                });
                ui.label(format!("{}  X {:.2} px  Y {:.2} px", tl!("From selection origin"), *x * width, *y * height));
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label(tl!("Brush"));
                if let Some(name) = self.brushes.get(self.brush)
                    && ui.button(name.as_str()).on_hover_text(tl!("Next preset for all strokes")).clicked()
                {
                    self.brush = (self.brush + 1) % self.brushes.len();
                    self.dirty |= !self.strokes.is_empty();
                }
                if ui.add_enabled(!self.strokes.is_empty(), egui::Button::new(tl!("Undo stroke"))).clicked() {
                    self.strokes.pop();
                    self.dirty = true;
                }
                if ui.add_enabled(!self.strokes.is_empty(), egui::Button::new(tl!("Clear strokes"))).clicked() {
                    self.strokes.clear();
                    self.dirty = true;
                }
            });
            if self.repair.is_some() {
                ui.label(tl!("Paint only the damage. Leave clean pixels around it."));
            } else {
                ui.label(tl!("Paint on the preview to limit the effect to your strokes."));
            }
        }
        if handle.is_none()
            && let Some(closeup) = &mut self.closeup
        {
            let label = if self.repair.is_some() { tl!("Compare the last stroke up close") } else { tl!("Compare the strongest change up close") };
            ui.add_enabled(!self.dirty, egui::Checkbox::new(&mut self.inspect, label));
            if self.inspect && !self.dirty {
                self.show_before = false;
                ui.label(tl!("Before (left) and after (right)"));
                let closeup = closeup.texture(ui.ctx(), "Plugin comparison", egui::TextureOptions::NEAREST);
                ui.add(egui::Image::from_texture(&closeup).fit_to_exact_size(closeup.size_vec2() * 2.0).alt_text(tl!("Before (left) and after (right)")));
                self.drawing = false;
                return;
            }
        }
        if handle.is_none() && self.before.is_some() {
            ui.checkbox(&mut self.show_before, tl!("Show original pixels"));
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(tl!("Preview zoom"));
            for (level, label) in [(0, tl!("Fit")), (1, "2×"), (2, "4×"), (3, "8×")] {
                ui.selectable_value(&mut self.zoom, level, label);
            }
            if self.zoom > 0 && ui.button(tl!("Center view")).clicked() {
                self.pan = egui::Vec2::ZERO;
            }
        });
        if self.zoom > 0 {
            ui.add(egui::Slider::new(&mut self.pan.x, -100.0..=100.0).text(tl!("Pan horizontally")).suffix("%"));
            ui.add(egui::Slider::new(&mut self.pan.y, -100.0..=100.0).text(tl!("Pan vertically")).suffix("%"));
        }
        let original =
            if self.show_before { self.before.as_mut().map(|image| image.texture(ui.ctx(), "Plugin source", egui::TextureOptions::LINEAR)) } else { None };
        let Some(texture) = original.as_ref().or(self.preview.as_ref()) else { return };
        let [left, top, width, height] = self.extent;
        let extent = egui::vec2(width, height);
        let zoom = 2.0_f32.powi(i32::from(self.zoom));
        let span = extent / zoom;
        let offset = (extent - span) * (egui::Vec2::splat(0.5) + self.pan / 200.0);
        let step = (width.max(height) / 384.0).ceil();
        let sample_uv = |p: egui::Vec2| ((p - egui::Vec2::splat(0.5)) / step + egui::Vec2::splat(0.5)) / texture.size_vec2();
        let uv = egui::Rect::from_min_max(sample_uv(offset).to_pos2(), sample_uv(offset + span).to_pos2());
        let fit = (ui.available_width().min(380.0) / width).min(244.0 / height);
        let response = ui.add(
            egui::Image::from_texture(texture)
                .uv(uv)
                .maintain_aspect_ratio(false)
                .fit_to_exact_size(extent * fit)
                .sense(egui::Sense::click_and_drag())
                .alt_text(if handle.is_some() {
                    tl!("Position the selected control on the preview.")
                } else {
                    tl!("Selected pixels. Paint here to mask the effect.")
                }),
        );
        let view = response.rect;
        if !view.is_positive() {
            return;
        }
        let rect = egui::Rect::from_min_size(view.min - offset / span * view.size(), view.size() * zoom);
        let painter = ui.painter_at(view);
        if let Some(point) = handle {
            let theme = crate::theme::Tokens::get(ui.ctx());
            for other in points.iter().filter(|other| other.x != point.x) {
                if let (Some(x), Some(y)) = (self.values.get(other.x), self.values.get(other.y)) {
                    let center = rect.min + egui::vec2(*x * rect.width(), *y * rect.height());
                    painter.circle_stroke(center, 4.0, egui::Stroke::new(3.0, theme.field));
                    painter.circle_stroke(center, 4.0, egui::Stroke::new(1.0, theme.text));
                }
            }
            let Ok([x, y]) = self.values.get_disjoint_mut([point.x, point.y]) else { return };
            let down = response.is_pointer_button_down_on();
            let released = self.moving && !down;
            let clicked = response.clicked() && response.interact_pointer_pos().is_some();
            if (down || released || clicked)
                && rect.is_positive()
                && let Some(pos) = response.interact_pointer_pos()
            {
                self.dirty = true;
                let pos = view.clamp(pos);
                *x = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                *y = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
            }
            self.moving = down;
            if released || clicked {
                self.dirty = true;
                self.action = Some(Action::Preview);
            }
            let center = rect.min + egui::vec2(*x * rect.width(), *y * rect.height());
            painter.circle_stroke(center, 7.0, egui::Stroke::new(4.0, theme.field));
            painter.circle_stroke(center, 7.0, egui::Stroke::new(2.0, theme.text));
            painter.circle_filled(center, 2.5, theme.accent);
            return;
        }
        let position = response.interact_pointer_pos().filter(|p| view.contains(*p));
        if (response.is_pointer_button_down_on() || response.clicked())
            && let Some(point) = position
        {
            if !self.drawing {
                if self.strokes.len() >= 64 {
                    self.error = Some(tl!("At most 64 strokes. Undo or clear strokes to continue.").into());
                    return;
                }
                self.strokes.push(Vec::new());
            }
            let x = left + (point.x - rect.left()) * width / rect.width();
            let y = top + (point.y - rect.top()) * height / rect.height();
            if let Some(stroke) = self.strokes.last_mut()
                && stroke.last().is_none_or(|p| (p[0] - x).abs() + (p[1] - y).abs() >= 0.5)
            {
                if stroke.len() < 256 {
                    stroke.push([x, y, self.pressure.clamp(0.0, 1.0)]);
                    self.dirty = true;
                } else {
                    self.error = Some(tl!("Stroke limit reached. Lift and start another stroke.").into());
                }
            }
            self.drawing = response.is_pointer_button_down_on();
        } else {
            self.drawing = false;
        }
        if self.dirty {
            let to_screen = |p: &[f32; 3]| rect.min + egui::vec2((p[0] - left) * rect.width() / width, (p[1] - top) * rect.height() / height);
            let color = ui.visuals().selection.stroke.color;
            for stroke in &self.strokes {
                if let Some(p) = stroke.first() {
                    painter.circle_filled(to_screen(p), 2.0, color);
                }
                if stroke.len() > 1 {
                    painter.add(egui::Shape::line(stroke.iter().map(to_screen).collect(), egui::Stroke::new(1.5, color)));
                }
            }
        }
    }

    fn preview_error(&mut self, ctx: &egui::Context, error: String) {
        announce(ctx, error.clone(), Politeness::Polite);
        self.report = None;
        self.reveal = true;
        self.dirty = true;
        self.drawing = false;
        self.moving = false;
        self.inspect = false;
        self.show_before = false;
        self.error = Some(error);
    }

    fn ready(&self) -> bool {
        !self.show_before
            && !self.moving
            && self.preview.is_some()
            && (self.copy || self.changed > 0)
            && (self.repair.is_none() || !self.strokes.is_empty())
            && !self.dirty
            && self.running.is_none()
    }

    fn completed(&mut self, session: &photocraft_engine::Session, ctx: &egui::Context, mut preview: Preview) -> Result<(), String> {
        let enabled = self.enabled.as_mut().ok_or("Enable the package first.")?;
        let rgba = std::mem::take(&mut preview.rgba);
        let before = std::mem::take(&mut preview.before);
        let closeup = preview.closeup.take();
        let result = enabled.accept(session, preview).map_err(|e| e.to_string())?;
        for ((_, texture), donor) in self.donors.iter_mut().zip(&result.donors) {
            if texture.is_none() {
                let image = egui::ColorImage::from_rgba_unmultiplied(donor.size, &donor.rgba);
                *texture = Some(ctx.load_texture("Read-only reference", image, egui::TextureOptions::LINEAR));
            }
        }
        self.extent = result.extent();
        let backend = match result.backend {
            PreviewBackend::Cpu => tl!("Last preview · CPU"),
            PreviewBackend::Gpu => tl!("Last preview · GPU"),
            PreviewBackend::CpuFallback => tl!("Last preview · GPU requested, rendered on CPU"),
        };
        let report = match result.parity {
            Some(Parity::Mismatch) => format!("{backend} · {}", tl!("GPU pixels differed. Using the CPU result.")),
            Some(Parity::CpuOnlyForSize) => format!("{backend} · {}", tl!("Selection too large for comparison.")),
            Some(Parity::Compared { differing: 0, .. }) => format!("{backend} · {}", tl!("GPU and CPU match exactly.")),
            Some(Parity::Compared { differing, max_delta }) => {
                format!("{backend}\n{} {differing} · {} {max_delta}/255", tl!("Pixels that differ"), tl!("Largest channel difference"))
            }
            None => backend.to_owned(),
        };
        announce(ctx, report.clone(), Politeness::Polite);
        self.report = Some(report);
        self.reveal = true;
        self.changed = result.changed;
        self.show_before = false;
        if !before.is_empty() {
            self.before = Some(Thumbnail::Pixels(result.size, before));
        }
        self.closeup = closeup.map(|(size, pixels)| Thumbnail::Pixels(size, pixels));
        let image = egui::ColorImage::from_rgba_unmultiplied(result.size, &rgba);
        if let Some(texture) = &mut self.preview {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.preview = Some(ctx.load_texture("Portrait Retouch", image, egui::TextureOptions::LINEAR));
        }
        self.dirty = false;
        Ok(())
    }

    fn update(&mut self, session: &mut photocraft_engine::Session, ctx: &egui::Context, action: Action) -> Result<(), String> {
        self.error = None;
        match action {
            #[cfg(not(target_arch = "wasm32"))]
            Action::Choose => return Ok(()),
            Action::Mend => self.imported(session.import_bundled_mend()),
            Action::Grade => self.imported(session.import_bundled_grade()),
            Action::Bundle => self.imported(session.import_bundled_portrait()),
            Action::Enable => {
                let mut review = self.review.take().ok_or("Import a Portrait, Mend or Grade package first.")?;
                if session.active().is_none_or(|d| d.doc.selection.is_none()) {
                    return Err(tl!("Select an area and import again.").into());
                }
                if let [Some(first), second] = self.references {
                    review.choose_reference(first).map_err(|e| e.to_string())?;
                    if let Some(index) = second {
                        review.choose_second_reference(index).map_err(|e| e.to_string())?;
                    }
                    let mut scope = format!("{}  {}", tl!("Read and write"), review.label);
                    for (slot, choice) in self.references.iter().enumerate() {
                        if let Some(index) = choice {
                            let label = review.references().nth(*index).ok_or("Choose a listed reference layer.")?;
                            let title = format!("{}  {label}", reference_title(slot));
                            scope.push_str(&format!("\n{title}"));
                            self.donors.push((title, None));
                        }
                    }
                    self.scope = Some(scope);
                }
                let enabled = review.enable_for(session, self.copy).map_err(|e| e.to_string())?;
                match enabled.controls(session).map_err(|e| e.to_string())? {
                    Settings::Portrait { radius, detail_gain, tone_gain } => {
                        (self.radius, self.detail, self.tone) = (radius, detail_gain * 100.0, tone_gain * 100.0);
                    }
                    Settings::Mend { reach, texture, strength } => self.repair = Some((reach, texture, strength)),
                    Settings::Grade { strength, .. } => self.grade = Some(strength),
                    _ => return Err(tl!("Choose a Portrait, Mend or Grade package.").into()),
                }
                self.values = enabled.package().defaults();
                self.brushes = enabled.brushes().map(str::to_owned).collect();
                self.enabled = Some(enabled);
            }
            Action::Preview => {
                self.dirty = true;
                let enabled = self.enabled.as_mut().ok_or("Enable the package first.")?;
                let params = match (self.repair, self.grade) {
                    (Some((reach, texture, strength)), _) => {
                        json!({"reach":reach,"texture":texture,"strength":strength,"strokes":self.strokes,"brush":self.brushes.get(self.brush)})
                    }
                    (_, Some(strength)) => json!({"strength":strength,"strokes":self.strokes,"brush":self.brushes.get(self.brush)}),
                    (None, None) => {
                        json!({"radius":self.radius,"detail":self.detail,"tone":self.tone,"strokes":self.strokes,"brush":self.brushes.get(self.brush)})
                    }
                };
                let job = enabled.start_with(session, &params, &self.values).map_err(|e| e.to_string())?;
                let job = if self.gpu && self.compare {
                    job.with_gpu_comparison()
                } else if self.gpu {
                    job.with_gpu_preview()
                } else {
                    job
                };
                let wake = ctx.clone();
                let transform = if enabled.package().required.optics {
                    let color = session.color();
                    let doc = &session.active().ok_or("Open a document.")?.doc;
                    let display = color.main_display;
                    self.display_key = Some(color.display_signature_for(doc, display));
                    let canvas = color.canvas_display_for(doc, display).map_err(|e| e.to_string())?;
                    let proof = color.proof_ref(doc.id).is_some_and(|p| p.enabled);
                    if proof || canvas.transform.is_some() { Some(color.display_transform_for(doc, display).map_err(|e| e.to_string())?) } else { None }
                } else {
                    None
                };
                self.running = Some(PreviewTask::start_interruptible(
                    move |stop| {
                        let mut preview = job.render_interruptible(stop.clone())?;
                        if let Some(t) = transform {
                            let convert = |rgba: &mut [u8]| -> Result<(), String> {
                                let mut row = [0.0f32; 4096];
                                for chunk in rgba.chunks_mut(row.len()) {
                                    if stop.load(std::sync::atomic::Ordering::Acquire) {
                                        return Err("Preview cancelled.".into());
                                    }
                                    let values = &mut row[..chunk.len()];
                                    for (v, byte) in values.iter_mut().zip(chunk.iter()) {
                                        *v = f32::from(*byte) / 255.0;
                                    }
                                    t.apply(values, 4).map_err(|e| e.to_string())?;
                                    for (dst, src) in chunk.chunks_exact_mut(4).zip(values.chunks_exact(4)) {
                                        if dst[3] != 0 {
                                            for i in 0..3 {
                                                dst[i] = (src[i].clamp(0.0, 1.0) * 255.0).round() as u8;
                                            }
                                        }
                                    }
                                }
                                Ok(())
                            };
                            convert(&mut preview.rgba)?;
                            convert(&mut preview.before)?;
                            if let Some((_, pixels)) = &mut preview.closeup {
                                convert(pixels)?;
                            }
                        }
                        Ok(preview)
                    },
                    move || wake.request_repaint(),
                )?);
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
        let injected = craft::ui::runtime::windows::WindowHost::of(ui.ctx()).injected_pass();
        if injected {
            ui.disable();
        }
        let mut ready = self.ready();
        let shown = FormDialog::new(tl!("Plugin Package").to_string(), Bind::bound(&mut ready))
            .alt_resets(false)
            .enter_confirms(false)
            .ok_label(tl!("Apply").to_string())
            .ok_enabled(self.ready())
            .ok_reason(
                if self.show_before {
                    tl!("Switch off Show original pixels to review the result.")
                } else if self.preview.is_some() && !self.dirty && self.changed == 0 && !self.copy {
                    if self.repair.is_some() {
                        tl!("Paint a repair and preview it first.")
                    } else {
                        tl!("No color changes. Adjust the controls and preview again.")
                    }
                } else {
                    tl!("Preview the current settings first.")
                }
                .to_string(),
            )
            .show(ui, |ui, _, ready| {
                ui.set_width(400.0);
                let height = (ui.ctx().content_rect().height() - 190.0).clamp(100.0, 680.0);
                egui::ScrollArea::vertical().id_salt(("package", self.enabled.is_some(), self.running.is_some())).max_height(height).show(ui, |ui| {
                    self.body(ui);
                    if let Some(focus) = ui.memory(|m| m.focused()).and_then(|id| ui.ctx().read_response(id))
                        && focus.gained_focus()
                        && focus.layer_id == ui.layer_id()
                        && ui.min_rect().contains(focus.rect.center())
                    {
                        focus.scroll_to_me(None);
                    }
                });
                *ready = self.ready();
                *ready
            });
        if injected {
            self.action = None;
            return None;
        }
        if shown.accepted.is_some() && self.ready() {
            return self.enabled.take().map(DialogResult::Ok);
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }
}

pub(super) fn take(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let automated = app.automation_input || app.control_invoked || app.programmatic_playback || app.session.authorize.is_some();
    if let Some(result) = app.framework.dialogs.take::<Portrait>() {
        if let DialogResult::Ok(enabled) = result {
            if automated {
                crate::notices::error(app, tl!("Apply the package yourself in the editor window.").to_string());
            } else if let Err(e) = enabled.apply(&mut app.session) {
                crate::notices::error(app, e.to_string());
            }
        }
        ctx.request_repaint();
        return;
    }
    let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() else { return };
    if let Some(enabled) = &dialog.enabled
        && let Err(e) = enabled.controls(&app.session)
    {
        let error = e.to_string();
        announce(ctx, error.clone(), Politeness::Polite);
        dialog.imported(Err(error));
        dialog.reveal = true;
        ctx.request_repaint();
        return;
    }
    if let Some(old) = dialog.display_key
        && let Some(d) = app.session.active()
    {
        let color = app.session.color();
        if old != color.display_signature_for(&d.doc, color.main_display) {
            dialog.running = None;
            dialog.display_key = None;
            dialog.preview = None;
            dialog.before = None;
            dialog.closeup = None;
            dialog.preview_error(ctx, tl!("Display or proof settings changed. Preview again.").into());
            ctx.request_repaint();
            return;
        }
    }
    dialog.pressure = app.stylus.pressure();
    if let Some(rx) = &dialog.running {
        let Some(outcome) = rx.poll() else { return };
        dialog.running = None;
        if let Err(e) = outcome.and_then(|preview| dialog.completed(&app.session, ctx, preview)) {
            dialog.preview_error(ctx, e);
        }
        ctx.request_repaint();
        return;
    }
    let Some(action) = dialog.action.take() else { return };
    if automated {
        dialog.error = Some(tl!("Review and enable the package yourself in the editor window.").to_string());
        return;
    }
    ctx.request_repaint();
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(action, Action::Choose) {
        use craft::host::{PickKind, PickRequest, Picked};
        *dialog = Portrait::default();
        let Some(serial) = app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) else { return };
        let request = PickRequest::new(PickKind::Open, "file").filter("Plugin package", &["craftplugin"]);
        if let Err(e) = app.ask_file(request, move |app, picked| {
            if app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) != Some(serial) {
                return Ok(json!(null));
            }
            let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() else { return Ok(json!(null)) };
            let Picked::Paths(paths) = picked else { return Err("Choose a local plugin file.".into()) };
            let [path] = paths.as_slice() else { return Err("Choose one plugin file.".into()) };
            dialog.imported(app.session.import_portrait_file(path));
            Ok(json!(null))
        }) {
            crate::notices::error(app, e);
        }
        return;
    }
    if let Err(e) = dialog.update(&mut app.session, ctx, action) {
        if dialog.enabled.is_some() {
            dialog.preview_error(ctx, e);
        } else {
            announce(ctx, e.clone(), Politeness::Polite);
            dialog.imported(Err(e));
            dialog.reveal = true;
        }
    }
}
