#[cfg(not(target_arch = "wasm32"))]
mod art;
mod card;
mod fusion;
mod guides;
#[cfg(not(target_arch = "wasm32"))]
mod inspection;
mod matte;
mod mix;
#[cfg(not(target_arch = "wasm32"))]
mod place;
#[cfg(not(target_arch = "wasm32"))]
mod presets;
#[cfg(not(target_arch = "wasm32"))]
mod removal;
use craft::ui::contract::{Bind, Politeness, announce};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, StackDialog, dialog_id};
use craft::ui::patterns::form_dialogs::FormDialog;
use photocraft_engine::color_cmds::ColorExt;
use photocraft_engine::portrait_cmds::{Control, Enabled, Parity, Preview, PreviewBackend, PreviewTask, ReferencePreview, Review, Settings};
use photocraft_engine::portrait_cmds::{HighlightReview, RangeProof};
#[cfg(not(target_arch = "wasm32"))]
use photocraft_engine::portrait_cmds::{PresetFiles, PresetPicker, library, library_panel, matte::PatternRecovery, preset_files};
use serde_json::json;

use crate::PhotocraftApp;

enum Accepted {
    #[cfg(not(target_arch = "wasm32"))]
    Art(Box<photocraft_engine::portrait_cmds::art::Preview>),
    #[cfg(not(target_arch = "wasm32"))]
    Place(Box<place::Form>),
    Fusion(Box<photocraft_engine::portrait_cmds::fusion::Enabled>),
    Mix(Box<photocraft_engine::portrait_cmds::mix::Enabled>),
    Guides(Box<photocraft_engine::portrait_cmds::guides::Enabled>),
    Matte(Box<photocraft_engine::portrait_cmds::matte::EnabledMatte>),
    Pixels(Box<Enabled>),
    Variables(Box<photocraft_engine::portrait_cmds::card::EnabledCard>),
}

enum Action {
    #[cfg(not(target_arch = "wasm32"))]
    InspectDocument,
    #[cfg(not(target_arch = "wasm32"))]
    Removal(removal::Request),
    #[cfg(not(target_arch = "wasm32"))]
    Art(art::Request),
    #[cfg(not(target_arch = "wasm32"))]
    Place(place::Request),
    FusionEnable,
    MixEnable,
    FusionPreview,
    MixPreview,
    GuideEnable,
    GuidePreview,
    #[cfg(not(target_arch = "wasm32"))]
    StrokeFile(matte::stroke_files::Request),
    #[cfg(not(target_arch = "wasm32"))]
    PresetFile(PresetPicker),
    MatteEnable,
    MattePreview,
    CardEnable,
    CardPreview,
    #[cfg(not(target_arch = "wasm32"))]
    Choose,
    #[cfg(not(target_arch = "wasm32"))]
    LocatePattern,
    #[cfg(not(target_arch = "wasm32"))]
    RecoverPattern(Box<library::Entry>),
    #[cfg(not(target_arch = "wasm32"))]
    UpdatePattern,
    #[cfg(not(target_arch = "wasm32"))]
    ChooseFolder,
    #[cfg(not(target_arch = "wasm32"))]
    ReviewEntry(Box<library::Entry>),
    Bundle,
    Diffusion,
    Discard,
    Grade,
    Mend,
    Enable,
    Preview,
    Verify,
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

#[derive(Clone, Copy)]
struct Workspace {
    width: f32,
    height: f32,
    left: bool,
    divider: f32,
    traces: bool,
}

impl Default for Workspace {
    fn default() -> Self {
        Self { width: 85.0, height: 90.0, left: false, divider: 50.0, traces: false }
    }
}

fn pan_drag(pan: egui::Vec2, delta: egui::Vec2, size: egui::Vec2, zoom: f32) -> egui::Vec2 {
    (pan - delta / size * (200.0 / (zoom - 1.0))).clamp(egui::Vec2::splat(-100.0), egui::Vec2::splat(100.0))
}

fn pane(ui: &mut egui::Ui, id: &'static str, height: f32, body: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical().id_salt(id).max_height(height).auto_shrink([false, id == "review"]).show(ui, |ui| {
        body(ui);
        if let Some(focus) = ui.memory(|m| m.focused()).and_then(|id| ui.ctx().read_response(id))
            && focus.gained_focus()
            && focus.layer_id == ui.layer_id()
            && ui.min_rect().contains(focus.rect.center())
        {
            focus.scroll_to_me(None);
        }
    });
}
#[derive(Default, PartialEq, Eq)]
enum ReviewState {
    #[default]
    Pending,
    Provisional,
    Correction,
    Exact,
}

#[derive(Default)]
struct HighlightView {
    review: Option<HighlightReview>,
    expanded: bool,
    stops: f32,
    clip: bool,
    image: Option<Result<Thumbnail, String>>,
}

impl HighlightView {
    fn show(&mut self, ui: &mut egui::Ui) {
        let Some(review) = &self.review else { return };
        ui.checkbox(&mut self.expanded, tl!("Compare highlights in SDR"));
        if !self.expanded {
            return;
        }
        let [x, y] = review.position;
        ui.label(format!("{}  X {x}  Y {y}", tl!("Peak linear RGB channel · before or after")));
        let mut changed = ui.add(egui::Slider::new(&mut self.stops, -16.0..=16.0).text(tl!("Highlight exposure (EV)"))).changed();
        changed |= ui.checkbox(&mut self.clip, tl!("Clip highlights instead of rolling off")).changed();
        if ui.button(tl!("Reset highlight view")).clicked() {
            self.stops = 0.0;
            self.clip = false;
            changed = true;
        }
        if changed {
            self.image = None;
        }
        let image = self.image.get_or_insert_with(|| review.rgba(self.stops, !self.clip, || false).map(|rgba| Thumbnail::Pixels(review.size, rgba)));
        match image {
            Ok(pair) => {
                let label = tl!("Before (left) and after (right)");
                ui.label(label);
                let texture = pair.texture(ui.ctx(), "Optical highlights", egui::TextureOptions::NEAREST);
                let size = texture.size_vec2();
                let scale = (ui.available_width() / size.x).min(3.0);
                ui.add(egui::Image::from_texture(&texture).fit_to_exact_size(size * scale).alt_text(label));
            }
            Err(error) => {
                ui.label(error.as_str());
            }
        }
        ui.label(tl!("This view uses its own exposure. It leaves the document and Apply unchanged."));
    }
}

#[derive(Default)]
struct RangeView {
    highlights: HighlightView,
    expanded: bool,
    marked: usize,
    proof: Option<RangeProof>,
    map: Option<Thumbnail>,
    original: bool,
    shadows: bool,
    stops: f32,
}

fn range_level(block: Option<[f32; 2]>, shadows: bool, white: f32) -> u8 {
    match block {
        None => 0,
        Some([low, high]) if (shadows && low < 0.0) || (!shadows && high > white) => 255,
        Some(_) => 104,
    }
}

impl RangeView {
    fn show(&mut self, ui: &mut egui::Ui) {
        let Some(proof) = &self.proof else { return };
        self.highlights.show(ui);
        ui.checkbox(&mut self.expanded, tl!("Inspect linear RGB range"));
        if self.expanded {
            ui.label(format!("{} {}", tl!("Visible selected pixels"), proof.pixels));
            for (label, range) in [(tl!("Before"), &proof.before), (tl!("After"), &proof.after)] {
                if let Some([low, high]) = range.extrema {
                    ui.strong(format!("{label}  {low} … {high}"));
                    ui.label(format!("{} {} · {} {}", tl!("Below 0"), range.below_black, tl!("Above 1"), range.above_white));
                }
            }
            if proof.pixels == 0 {
                return;
            }
            let mut changed = ui.checkbox(&mut self.original, tl!("Map original instead of result")).changed();
            changed |= ui.checkbox(&mut self.shadows, tl!("Find negative channels")).changed();
            if !self.shadows {
                changed |= ui.add(egui::Slider::new(&mut self.stops, -16.0..=16.0).text(tl!("Map exposure (EV)"))).changed();
                if ui.button(tl!("Reset map exposure")).clicked() {
                    self.stops = 0.0;
                    changed = true;
                }
            }
            let white = (-self.stops).exp2();
            let legend = if self.shadows {
                tl!("White marks blocks with a channel below 0.").to_string()
            } else {
                format!("{} {white}", tl!("White marks blocks with a channel above"))
            };
            ui.label(legend.as_str());
            ui.label(format!("{} {} × {}", tl!("Pixels per full block"), proof.block_side, proof.block_side));
            if changed || self.map.is_none() {
                let range = if self.original { &proof.before } else { &proof.after };
                let mut marked = 0;
                let rgba = range
                    .blocks()
                    .flat_map(|block| {
                        let v = range_level(block, self.shadows, white);
                        marked += usize::from(v == 255);
                        [v, v, v, 255]
                    })
                    .collect();
                self.marked = marked;
                self.map = Some(Thumbnail::Pixels(proof.size, rgba));
            }
            if let Some(map) = &mut self.map {
                let texture = map.texture(ui.ctx(), "Linear RGB range", egui::TextureOptions::NEAREST);
                let size = texture.size_vec2();
                let scale = ui.available_width().min(256.0) / size.x.max(size.y);
                ui.label(format!("{} {}", tl!("Marked blocks"), self.marked));
                ui.add(egui::Image::from_texture(&texture).fit_to_exact_size(size * scale).alt_text(legend.as_str()));
            }
            ui.label(tl!("Gray indicates other sampled blocks. Black indicates no coverage. Map exposure leaves the pixel totals and document unchanged."));
        }
    }
}

#[derive(Default)]
struct Portrait {
    automated: bool,
    document: std::sync::Arc<()>,
    #[cfg(not(target_arch = "wasm32"))]
    package_picker: std::sync::Arc<()>,
    #[cfg(not(target_arch = "wasm32"))]
    library: library::Library,
    #[cfg(not(target_arch = "wasm32"))]
    pattern: Option<Result<PatternRecovery, String>>,
    card: Option<card::Form>,
    #[cfg(not(target_arch = "wasm32"))]
    art: Option<art::Form>,
    #[cfg(not(target_arch = "wasm32"))]
    place: Option<place::Form>,
    fusion: Option<fusion::Form>,
    mix: Option<mix::Form>,
    guides: Option<guides::Form>,
    #[cfg(not(target_arch = "wasm32"))]
    inspection: Option<inspection::Form>,
    #[cfg(not(target_arch = "wasm32"))]
    removal: Option<removal::Form>,
    matte: Option<matte::Form>,
    range: RangeView,
    high_depth: bool,
    review: Option<Review>,
    enabled: Option<Enabled>,
    #[cfg(not(target_arch = "wasm32"))]
    presets: PresetFiles,
    action: Option<Action>,
    radius: usize,
    detail: f32,
    tone: f32,
    preview: Option<egui::TextureHandle>,
    display_key: Option<u64>,
    gpu: bool,
    live: bool,
    edited: bool,
    refresh: Option<f64>,
    obsolete: bool,
    state: ReviewState,
    actual_size: bool,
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
    running: Option<PreviewTask<(Preview, Vec<ReferencePreview>)>>,
    extent: [f32; 4],
    zoom: u8,
    pan_tool: bool,
    split: bool,
    wiping: bool,
    pan: egui::Vec2,
    brushes: Vec<String>,
    values: Vec<f32>,
    grade: Option<f32>,
    repair: Option<(usize, f32, f32)>,
    closeup: Option<Thumbnail>,
    native_change: Option<photocraft_engine::portrait_cmds::NativeChange>,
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
    if app.session.active().is_none() {
        return Err(tl!("Open a document first.").into());
    }
    #[cfg(target_arch = "wasm32")]
    if app.session.active().is_some_and(|d| d.doc.selection.is_none() && d.doc.variables.defs.is_empty()) {
        return Err(tl!("Select an area to retouch or define template variables under Image › Variables.").into());
    }
    let ctx = app.ctx().clone();
    dismiss_stale(app, &ctx);
    let high_depth = app.session.active().is_some_and(|d| d.doc.depth != photocraft_color::SampleType::U8);
    Ok(app.framework.dialogs.open(Portrait {
        document: app.session.plugin_document().clone(),
        #[cfg(not(target_arch = "wasm32"))]
        pattern: app.session.saved_pattern(),
        high_depth,
        ..Portrait::default()
    }))
}

fn reference_title(slot: usize) -> &'static str {
    if slot == 0 { tl!("Read only · Reference 1") } else { tl!("Read only · Reference 2") }
}

impl Portrait {
    fn reset(&mut self) {
        *self = Self {
            #[cfg(not(target_arch = "wasm32"))]
            library: std::mem::take(&mut self.library),
            #[cfg(not(target_arch = "wasm32"))]
            pattern: self.pattern.take(),
            document: self.document.clone(),
            high_depth: self.high_depth,
            ..Self::default()
        };
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_package(
        &mut self,
        session: &mut photocraft_engine::Session,
        import: impl FnOnce(&mut photocraft_engine::Session) -> Result<Option<photocraft_engine::portrait_cmds::card::CardReview>, String>,
    ) -> Result<(), String> {
        self.reset();
        let result = import(session).and_then(|card| {
            if let Some(review) = card {
                self.card = Some(card::Form::new(review));
            } else if let Some(review) = session.review_inspection()? {
                self.inspection = Some(inspection::Form::new(review));
            } else if let Some(review) = session.review_empty_layer()? {
                self.removal = Some(removal::Form::new(review));
            } else if let Some(review) = session.review_place()? {
                self.place = Some(place::Form::new(review));
            } else if let Some(review) = session.review_art()? {
                self.art = Some(art::Form::new(review));
            } else if let Some(review) = session.review_fusion()? {
                self.fusion = Some(fusion::Form::new(review));
            } else if let Some(review) = session.review_mix()? {
                self.mix = Some(mix::Form::new(review));
            } else if let Some(review) = session.review_guides()? {
                self.guides = Some(guides::Form::new(review));
            } else if let Some(review) = session.review_matte()? {
                self.matte = Some(matte::Form::new(review));
            } else {
                self.review = Some(session.review_portrait()?);
            }
            Ok(())
        });
        if result.is_err() {
            session.clear_plugin_review();
        }
        result
    }

    fn imported(&mut self, review: Result<Review, String>) {
        self.reset();
        match review {
            Ok(review) => self.review = Some(review),
            Err(error) => self.error = Some(error),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn pattern_summary(&mut self, ui: &mut egui::Ui) {
        let Some(hint) = &self.pattern else { return };
        ui.strong(tl!("Saved pattern on the selected layer"));
        ui.label(tl!("The layer and channels remain editable without a package."));
        match hint {
            Err(error) => {
                ui.label(error.as_str());
            }
            Ok(saved) => {
                let (id, [major, minor, patch], digest) = saved.package();
                let ([width, height], seed, relief) = saved.settings();
                ui.label(format!("{id} · {major}.{minor}.{patch}"));
                ui.monospace(format!("SHA-256 {digest}"));
                ui.label(format!("{} {width} × {height} px · {} {seed} · {} {relief}", tl!("Tile"), tl!("Seed"), tl!("Relief")));
                ui.label(tl!("Review the exact original to restore saved settings. Preview checks for edits before replacement."));
                if let Some(catalog) = self.library.report() {
                    match saved.library_entry(catalog) {
                        Ok(entry) => {
                            ui.label(format!("{} · {}", tl!("Exact library match"), entry.descriptor.title));
                            if let Some(suite) = &entry.suite {
                                let [a, b, c] = suite.version;
                                ui.label(format!("{} · {} {a}.{b}.{c}", tl!("Suite"), suite.id));
                            }
                            let path = entry.path.display().to_string();
                            ui.add(egui::Label::new(path.as_str()).truncate()).on_hover_text(path);
                            if ui.button(tl!("Review original from library")).clicked() {
                                self.action = Some(Action::RecoverPattern(Box::new(entry.clone())));
                            }
                        }
                        Err(reason) => {
                            ui.label(reason);
                        }
                    }
                } else if self.library.busy() {
                    // The library panel polls later in this frame. Refresh the summary on completion.
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
                } else {
                    ui.label(tl!("Use Choose folder below to look for the original in a local library."));
                }
                if ui.button(tl!("Locate original .craftplugin…")).clicked() {
                    self.action = Some(Action::LocatePattern);
                }
                if ui.button(tl!("Choose newer Pattern version…")).clicked() {
                    self.action = Some(Action::UpdatePattern);
                }
            }
        }
        ui.separator();
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(form) = &self.removal {
            form.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(form) = &mut self.inspection {
            form.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(form) = &mut self.art {
            form.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(form) = &mut self.place {
            form.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        if let Some(form) = &mut self.fusion {
            form.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        if let Some(form) = &mut self.mix {
            form.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        if let Some(form) = &mut self.guides {
            form.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        if let Some(form) = &mut self.matte {
            form.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        if let Some(card) = &mut self.card {
            card.show(ui, &mut self.action);
            if let Some(error) = &self.error {
                ui.label(error);
            }
            return;
        }
        if self.enabled.is_none() {
            #[cfg(not(target_arch = "wasm32"))]
            if self.review.is_none() {
                self.pattern_summary(ui);
            }
            ui.horizontal_wrapped(|ui| {
                ui.strong(tl!("Off"));
                #[cfg(target_arch = "wasm32")]
                ui.label(tl!("Choose a package for a selection or template variables."));
                #[cfg(not(target_arch = "wasm32"))]
                ui.label(tl!("Choose a package to inspect layers or work with paths, masks, selections or template variables."));
            });
            ui.horizontal_wrapped(|ui| {
                #[cfg(not(target_arch = "wasm32"))]
                if ui.button(tl!("Choose .craftplugin…")).clicked() {
                    self.action = Some(Action::Choose);
                }
                if ui.button(tl!("Import bundled Diffusion")).clicked() {
                    self.action = Some(Action::Diffusion);
                }
                if self.high_depth {
                    return;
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
            if self.high_depth {
                ui.label(tl!("Choose a pattern, mask tool or optical Grade for 16-bit or float RGB. Diffusion adds warm light around highlights."));
            } else if self.review.is_none() {
                ui.label(tl!("Diffusion softens highlights. Portrait adjusts detail, Mend repairs painted areas and Grade changes color."));
            }
            #[cfg(not(target_arch = "wasm32"))]
            if self.review.is_none() {
                use library::{Host, Route};
                ui.separator();
                if let Some(action) = library_panel!(ui, &mut self.library, Host::PhotoCraft, &[Route::Selection, Route::Card, Route::Tool]) {
                    self.action = Some(match action {
                        library::Action::ChooseFolder => Action::ChooseFolder,
                        library::Action::Review(entry) => Action::ReviewEntry(Box::new(entry)),
                    });
                }
            } else if ui.button(tl!("Back to packages")).clicked() {
                self.action = Some(Action::Discard);
            }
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
            if let Some(enabled) = &self.enabled {
                ui.strong(enabled.package().status.id.as_str());
            }
            ui.label(tl!("Enabled for this selection only"));
            if let Some(scope) = &self.scope {
                ui.label(scope.as_str());
            }
            if self.copy {
                ui.strong(tl!("Output to a new copy. Original will be hidden."));
            }
            if self.running.is_none() && ui.button(tl!("Disable and discard preview")).clicked() {
                self.dirty = true;
                self.action = Some(Action::Discard);
                return;
            }
            if let Some(enabled) = &self.enabled
                && !self.values.is_empty()
            {
                ui.horizontal(|ui| {
                    ui.label(tl!("Package controls"));
                    if ui.button(tl!("Reset controls")).clicked() {
                        self.values = enabled.package().defaults();
                        self.edited = true;
                    }
                });
                ui.push_id("package controls", |ui| {
                    if !enabled.package().variations.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(tl!("Variations"));
                            for choice in &enabled.package().variations {
                                if ui.add_enabled(choice.values() != self.values.as_slice(), egui::Button::new(choice.name.as_str())).clicked() {
                                    self.edited |= choice.select(&mut self.values);
                                }
                            }
                        });
                    }
                    self.edited |= photocraft_engine::portrait_cmds::color_panel!(ui, enabled.package(), &mut self.values);
                    let status = &enabled.package().status;
                    let controls: &[Control] = enabled.package_controls();
                    let values: &mut [f32] = &mut self.values;
                    self.edited |= photocraft_engine::portrait_cmds::control_panel!(ui, ("photocraft.selection", &status.id, &status.digest), controls, values);
                    self.edited |= photocraft_engine::portrait_cmds::preference_panel!(ui, status, controls, values);
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let response = preset_files!(ui, &mut self.presets, status, controls, values);
                        self.edited |= response.changed;
                        if let Some(picker) = response.picker {
                            self.action = Some(Action::PresetFile(picker));
                        }
                    }
                });
            }
            if let Some((reach, texture, strength)) = &mut self.repair {
                self.edited |= ui.add(egui::Slider::new(reach, 1..=128).text(tl!("Donor reach")).suffix(" px")).changed();
                self.edited |= ui.add(egui::Slider::new(texture, 0.0..=1.0).text(tl!("Texture"))).changed();
                self.edited |= ui.add(egui::Slider::new(strength, 0.0..=1.0).text(tl!("Repair strength"))).changed();
                if self.preview.is_none() {
                    ui.label(tl!("Preview the source, paint the damage and preview again."));
                }
            } else if let Some(strength) = &mut self.grade {
                self.edited |= ui.add(egui::Slider::new(strength, 0.0..=1.0).text(tl!("Grade strength"))).changed();
            } else {
                let inputs = self.enabled.as_ref().and_then(|enabled| enabled.package().field);
                if inputs.is_none_or(|info| info.reads_mean || info.reads_source) {
                    self.edited |= ui.add(egui::Slider::new(&mut self.radius, 1..=8).text(tl!("Radius")).suffix(" px")).changed();
                }
                if inputs.is_none_or(|info| info.reads_source) {
                    self.edited |= ui.add(egui::Slider::new(&mut self.detail, 0.0..=200.0).text(tl!("Detail")).suffix("%")).changed();
                    self.edited |= ui.add(egui::Slider::new(&mut self.tone, 0.0..=200.0).text(tl!("Tone")).suffix("%")).changed();
                }
            }
            if self.enabled.as_ref().is_some_and(Enabled::offers_gpu_preview) {
                self.edited |= ui.checkbox(&mut self.live, tl!("Live GPU preview")).changed();
                if self.live && self.high_depth {
                    ui.label(tl!("Adjust controls or paint to refresh. Verify linear samples on CPU before Apply. The thumbnail shows 8-bit display color."));
                } else if self.live {
                    ui.label(tl!("Adjust controls or paint to refresh. Verify provisional results on CPU before Apply. Unsupported previews use CPU."));
                } else {
                    self.edited |= ui.checkbox(&mut self.gpu, tl!("Check GPU against CPU")).changed();
                    if self.gpu {
                        self.edited |= ui.checkbox(&mut self.compare, tl!("Show detailed GPU differences")).changed();
                        if self.high_depth {
                            ui.label(tl!("Compares linear samples before the final mask blend. Only CPU pixels can be applied."));
                        } else {
                            ui.label(tl!("Runs CPU too. Above 2,097,152 pixels only CPU runs."));
                        }
                    }
                }
            }
            if self.running.is_some() {
                ui.spinner();
                if ui.button(tl!("Stop preview")).clicked() {
                    self.running = None;
                    self.refresh = None;
                    self.obsolete = false;
                    self.preview_error(ui.ctx(), tl!("Preview stopped. Adjust settings or preview again.").into());
                }
            } else if self.state == ReviewState::Provisional && !self.dirty && !self.edited {
                if ui.button(tl!("Verify on CPU")).clicked() {
                    self.action = Some(Action::Verify);
                    self.dirty = true;
                }
            } else if ui.button(tl!("Preview")).clicked() {
                self.action = Some(Action::Preview);
                self.dirty = true;
            }
            if self.state == ReviewState::Correction
                && !self.dirty
                && !self.edited
                && !self.show_before
                && ui.button(tl!("Accept corrected CPU preview")).clicked()
                && let Some(enabled) = &mut self.enabled
            {
                enabled.acknowledge_correction();
                self.state = ReviewState::Exact;
            }
            if self.preview.is_some() {
                if self.dirty || self.edited {
                    ui.strong(tl!("Previous preview · Apply unavailable"));
                }
                if let Some(report) = &self.report {
                    let status = ui.label(report);
                    if std::mem::take(&mut self.reveal) {
                        status.scroll_to_me(Some(egui::Align::TOP));
                    }
                }
                if !self.dirty && !self.edited && self.running.is_none() {
                    self.range.show(ui);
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

                if !self.dirty && self.state != ReviewState::Provisional && self.repair.is_none() {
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
                if self.dirty && self.running.is_none() && !self.live && ui.button(tl!("Update preview")).clicked() {
                    self.action = Some(Action::Preview);
                }
                if self.dirty && !self.live && self.running.is_none() {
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

    fn workspace(&mut self, ui: &mut egui::Ui) {
        let screen = ui.ctx().content_rect().size();
        let max_width = (screen.x - 90.0).max(260.0);
        let max_height = (screen.y - 210.0).max(120.0);
        if self.enabled.is_none() {
            ui.set_width(max_width.min(480.0));
            pane(ui, "review", max_height.min(680.0), |ui| self.body(ui));
            return;
        }
        let key = egui::Id::unique("photocraft.selection.layout");
        let mut layout = ui.ctx().data(|data| data.get_temp::<Workspace>(key)).unwrap_or_default();
        let width = max_width * layout.width / 100.0;
        let width = width.max(max_width.min(420.0));
        let height = (max_height * layout.height / 100.0).max(120.0);
        ui.set_width(width);
        ui.horizontal_wrapped(|ui| {
            ui.strong(tl!("Inspector"));
            ui.add_enabled_ui(width >= 740.0, |ui| {
                ui.selectable_value(&mut layout.left, true, tl!("Left"));
                ui.selectable_value(&mut layout.left, false, tl!("Right"));
            });
            ui.add(egui::Slider::new(&mut layout.width, 50.0..=100.0).text(tl!("Workspace width")).suffix("%"));
            ui.add(egui::Slider::new(&mut layout.height, 40.0..=100.0).text(tl!("Height")).suffix("%"));
            if ui.button(tl!("Reset layout")).clicked() {
                layout = Workspace::default();
            }
        });
        ui.separator();
        if width < 740.0 {
            ui.label(tl!("Inspector above preview. Widen the workspace to dock it beside the image."));
            pane(ui, "stacked", height, |ui| {
                self.body(ui);
                if self.preview.is_some() {
                    self.paint_mask(ui, &mut layout, height);
                }
            });
        } else {
            ui.horizontal_top(|ui| {
                let settings = (width * 0.36).clamp(330.0, 440.0);
                let canvas = width - settings - ui.spacing().item_spacing.x;
                for is_inspector in [layout.left, !layout.left] {
                    let size = egui::vec2(if is_inspector { settings } else { canvas }, height);
                    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(size.x);
                        if is_inspector {
                            pane(ui, "inspector", height, |ui| self.body(ui));
                        } else if self.preview.is_some() {
                            pane(ui, "canvas", height, |ui| self.paint_mask(ui, &mut layout, height));
                        } else {
                            ui.vertical_centered(|ui| {
                                ui.add_space(height * 0.35);
                                if self.running.is_some() {
                                    ui.spinner();
                                } else if ui.button(tl!("Preview selection")).clicked() {
                                    self.action = Some(Action::Preview);
                                    self.dirty = true;
                                }
                            });
                        }
                    });
                }
            });
        }
        if std::mem::take(&mut self.edited) {
            self.dirty = true;
            self.state = ReviewState::Pending;
            if self.running.is_some() {
                self.obsolete = true;
                if let Some(enabled) = &mut self.enabled {
                    enabled.cancel_pending();
                }
            }
            if matches!(self.action, Some(Action::Verify)) {
                self.action = None;
            }
            self.refresh = self.live.then(|| ui.input(|i| i.time) + 0.12);
            ui.ctx().request_repaint();
        }
        if ui.is_enabled() {
            ui.ctx().data_mut(|data| data.insert_temp(key, layout));
        }
    }

    fn paint_mask(&mut self, ui: &mut egui::Ui, layout: &mut Workspace, height_limit: f32) {
        let Some(enabled) = &self.enabled else { return };
        let mut points = Control::points(enabled.package_controls());
        points.retain(|point| [point.x, point.y].into_iter().all(|axis| enabled.package().control_visible(axis, &self.values)));
        if self.point.is_some_and(|x| !points.iter().any(|point| point.x == x)) {
            self.point = None;
            self.moving = false;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(tl!("Preview tool"));
            if ui.selectable_label(self.pan_tool, tl!("Pan")).clicked() {
                self.pan_tool = true;
                self.point = None;
                self.drawing = false;
                self.moving = false;
            }
            if ui.selectable_label(!self.pan_tool && self.point.is_none(), tl!("Paint mask")).clicked() {
                self.pan_tool = false;
                self.point = None;
                self.moving = false;
            }
            for point in &points {
                if ui.selectable_label(self.point == Some(point.x), point.label.as_str()).clicked() {
                    self.point = Some(point.x);
                    self.pan_tool = false;
                    self.drawing = false;
                    self.inspect = false;
                    self.show_before = false;
                    self.moving = false;
                }
            }
        });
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
                            self.edited = true;
                        }
                    }
                });
                ui.label(format!("{}  X {:.2} px  Y {:.2} px", tl!("From selection origin"), *x * width, *y * height));
            }
        } else if self.pan_tool {
            ui.label(tl!("Zoom in and drag to pan. Double-click to fit."));
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label(tl!("Brush"));
                if let Some(name) = self.brushes.get(self.brush)
                    && ui.button(name.as_str()).on_hover_text(tl!("Next preset for all strokes")).clicked()
                {
                    self.brush = (self.brush + 1) % self.brushes.len();
                    self.edited |= !self.strokes.is_empty();
                }
                if ui.add_enabled(!self.strokes.is_empty(), egui::Button::new(tl!("Undo stroke"))).clicked() {
                    self.strokes.pop();
                    self.edited = true;
                }
                if ui.add_enabled(!self.strokes.is_empty(), egui::Button::new(tl!("Clear strokes"))).clicked() {
                    self.strokes.clear();
                    self.edited = true;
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
                if let Some(change) = self.native_change {
                    let [x, y] = change.position;
                    ui.label(format!("{}  X {x}  Y {y}", tl!("Strongest change · document RGB")));
                    for (label, [r, g, b, _]) in [(tl!("Before"), change.before), (tl!("After"), change.after)] {
                        ui.label(format!("{label}  {r}  {g}  {b}"));
                    }
                }
                ui.label(tl!("Before (left) and after (right)"));
                let closeup = closeup.texture(ui.ctx(), "Plugin comparison", egui::TextureOptions::NEAREST);
                ui.checkbox(&mut self.actual_size, tl!("Actual size · one display pixel per sample"));
                let scale = if self.actual_size { ui.ctx().pixels_per_point().recip() } else { 2.0 };
                ui.add(egui::Image::from_texture(&closeup).fit_to_exact_size(closeup.size_vec2() * scale).alt_text(tl!("Before (left) and after (right)")));
                self.drawing = false;
                return;
            }
        }
        if handle.is_none() && self.before.is_some() {
            ui.horizontal_wrapped(|ui| {
                if ui.checkbox(&mut self.show_before, tl!("Show original pixels")).changed() {
                    self.split = false;
                }
                if ui.checkbox(&mut self.split, tl!("Split comparison")).changed() {
                    self.show_before = false;
                }
            });
            if self.split {
                ui.add(egui::Slider::new(&mut layout.divider, 5.0..=95.0).text(tl!("Original on left")).suffix("%"));
                ui.label(tl!("Drag the divider to compare. The result is on the right."));
            }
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
        if !self.strokes.is_empty() {
            ui.checkbox(&mut layout.traces, tl!("Keep stroke paths visible"));
        }
        let split = self.split && handle.is_none() && self.before.is_some();
        let original = if self.show_before || split {
            self.before.as_mut().map(|image| image.texture(ui.ctx(), "Plugin source", egui::TextureOptions::LINEAR))
        } else {
            None
        };
        let Some(texture) = original.as_ref().filter(|_| self.show_before).or(self.preview.as_ref()) else { return };
        let [left, top, width, height] = self.extent;
        let extent = egui::vec2(width, height);
        let zoom = 2.0_f32.powi(i32::from(self.zoom));
        let span = extent / zoom;
        let offset = (extent - span) * (egui::Vec2::splat(0.5) + self.pan / 200.0);
        let step = (width.max(height) / 384.0).ceil();
        let sample_uv = |p: egui::Vec2| ((p - egui::Vec2::splat(0.5)) / step + egui::Vec2::splat(0.5)) / texture.size_vec2();
        let uv = egui::Rect::from_min_max(sample_uv(offset).to_pos2(), sample_uv(offset + span).to_pos2());
        let fit = (ui.available_width() / width).min((height_limit - 180.0).max(180.0) / height);
        let response = ui
            .vertical_centered(|ui| {
                ui.add(
                    egui::Image::from_texture(texture)
                        .tint(if split { egui::Color32::TRANSPARENT } else { egui::Color32::WHITE })
                        .uv(uv)
                        .maintain_aspect_ratio(false)
                        .fit_to_exact_size(extent * fit)
                        .sense(egui::Sense::click_and_drag())
                        .alt_text(if self.pan_tool {
                            tl!("Drag to pan the magnified selection.")
                        } else if handle.is_some() {
                            tl!("Position the selected control on the preview.")
                        } else {
                            tl!("Selected pixels. Paint here to mask the effect.")
                        }),
                )
            })
            .inner;
        let view = response.rect;
        if !view.is_positive() {
            return;
        }
        let rect = egui::Rect::from_min_size(view.min - offset / span * view.size(), view.size() * zoom);
        let painter = ui.painter_at(view);
        let theme = crate::theme::Tokens::get(ui.ctx());
        let was_wiping = self.wiping;
        if split && let Some(source) = original.as_ref() {
            let x = view.left() + view.width() * layout.divider / 100.0;
            let mut clip = view;
            clip.max.x = x;
            painter.with_clip_rect(clip).image(source.id(), view, uv, egui::Color32::WHITE);
            clip = view;
            clip.min.x = x;
            painter.with_clip_rect(clip).image(texture.id(), view, uv, egui::Color32::WHITE);
            let line = [egui::pos2(x, view.top()), egui::pos2(x, view.bottom())];
            painter.line_segment(line, egui::Stroke::new(3.0, theme.field));
            painter.line_segment(line, egui::Stroke::new(1.0, theme.text));
            let grip = egui::pos2(x, view.center().y);
            painter.circle_filled(grip, 6.0, theme.field);
            painter.circle_stroke(grip, 6.0, egui::Stroke::new(1.5, theme.text));
            if response.hover_pos().is_some_and(|pos| (pos.x - x).abs() <= 12.0) || self.wiping {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if response.is_pointer_button_down_on()
                && !self.drawing
                && let Some(pos) = response.interact_pointer_pos()
                && (self.wiping || ui.input(|i| i.pointer.press_origin().is_some_and(|start| (start.x - x).abs() <= 12.0)))
            {
                layout.divider = ((pos.x - view.left()) * 100.0 / view.width()).clamp(5.0, 95.0);
                self.wiping = true;
            } else {
                self.wiping = false;
            }
        } else {
            self.wiping = false;
        }
        if let Some(point) = handle {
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
                self.edited = true;
                let pos = view.clamp(pos);
                *x = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                *y = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
            }
            self.moving = down;
            if released || clicked {
                self.edited = true;
                self.action = Some(Action::Preview);
            }
            let center = rect.min + egui::vec2(*x * rect.width(), *y * rect.height());
            painter.circle_stroke(center, 7.0, egui::Stroke::new(4.0, theme.field));
            painter.circle_stroke(center, 7.0, egui::Stroke::new(2.0, theme.text));
            painter.circle_filled(center, 2.5, theme.accent);
            return;
        }
        let position = response.interact_pointer_pos().filter(|p| view.contains(*p));
        let divider_gesture = was_wiping
            || self.wiping
            || (split && response.clicked() && position.is_some_and(|p| (p.x - view.left() - view.width() * layout.divider / 100.0).abs() <= 12.0));
        if self.pan_tool && !divider_gesture {
            if response.double_clicked() {
                self.zoom = 0;
                self.pan = egui::Vec2::ZERO;
            } else if self.zoom > 0 {
                self.pan = pan_drag(self.pan, response.drag_delta(), view.size(), zoom);
            }
        }
        if !self.pan_tool
            && !divider_gesture
            && (response.is_pointer_button_down_on() || response.clicked())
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
                    self.edited = true;
                } else {
                    self.error = Some(tl!("Stroke limit reached. Lift and start another stroke.").into());
                }
            }
            self.drawing = response.is_pointer_button_down_on();
        } else {
            self.drawing = false;
        }
        if self.dirty || self.edited || layout.traces {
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
        self.state = ReviewState::Pending;
        if let Some(enabled) = &mut self.enabled {
            enabled.cancel_pending();
        }
        self.reveal = true;
        self.dirty = true;
        self.drawing = false;
        self.moving = false;
        self.inspect = false;
        self.show_before = false;
        self.error = Some(error);
    }

    fn pending_preset(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.presets.pending()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    fn ready(&self) -> bool {
        if self.action.is_some() || self.pending_preset() {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(form) = &self.art {
            return form.ready();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(form) = &self.place {
            return form.ready();
        }
        if let Some(form) = &self.fusion {
            return form.ready();
        }
        if let Some(form) = &self.mix {
            return form.ready();
        }
        if let Some(form) = &self.guides {
            return form.ready();
        }
        if let Some(form) = &self.matte {
            return form.ready();
        }
        if let Some(card) = &self.card {
            return card.ready();
        }
        self.state == ReviewState::Exact
            && !self.show_before
            && !self.moving
            && self.preview.is_some()
            && (self.copy || self.changed > 0)
            && (self.repair.is_none() || !self.strokes.is_empty())
            && !self.dirty
            && self.running.is_none()
    }

    fn completed(
        &mut self,
        session: &photocraft_engine::Session,
        ctx: &egui::Context,
        (mut preview, thumbnails): (Preview, Vec<ReferencePreview>),
    ) -> Result<(), String> {
        let enabled = self.enabled.as_mut().ok_or("Enable the package first.")?;
        let rgba = std::mem::take(&mut preview.rgba);
        let before = std::mem::take(&mut preview.before);
        let closeup = preview.closeup.take();
        let proof = preview.range_proof.take();
        let highlights = preview.highlights.take();
        let result = enabled.accept(session, preview).map_err(|e| e.to_string())?;
        self.range.highlights.review = highlights;
        self.range.highlights.image = None;
        self.range.proof = proof;
        self.range.map = None;
        for ((_, texture), donor) in self.donors.iter_mut().zip(thumbnails) {
            if texture.is_none() {
                let image = egui::ColorImage::from_rgba_unmultiplied(donor.size, &donor.rgba);
                *texture = Some(ctx.load_texture("Read-only reference", image, egui::TextureOptions::LINEAR));
            }
        }
        self.extent = result.extent();
        self.state = if result.is_provisional() {
            ReviewState::Provisional
        } else if result.needs_review() {
            ReviewState::Correction
        } else {
            ReviewState::Exact
        };
        let backend = match result.backend {
            PreviewBackend::Provisional => tl!("Provisional GPU preview · Verify on CPU before Apply"),
            PreviewBackend::Cpu => tl!("Exact preview · CPU"),
            PreviewBackend::CpuRemix => tl!("Exact CPU preview · Reused optical passes"),
            PreviewBackend::Gpu => tl!("Exact CPU preview · GPU verified"),
            PreviewBackend::CpuFallback => tl!("Exact CPU preview · GPU fallback"),
        };
        let report = match result.parity {
            Some(Parity::Linear { differing: 0, .. }) => format!("{backend} · {}", tl!("Linear samples match exactly.")),
            Some(Parity::Linear { differing, peak }) => {
                format!("{backend}\n{} {differing} · {} {peak:.3e}", tl!("Pixels that differ"), tl!("Largest premultiplied linear difference"))
            }
            Some(Parity::Mismatch) => format!("{backend} · {}", tl!("GPU pixels differed. Using the CPU result.")),
            Some(Parity::CpuOnlyForSize) => format!("{backend} · {}", tl!("Selection too large for comparison.")),
            Some(Parity::Compared { differing: 0, .. }) => format!("{backend} · {}", tl!("GPU and CPU match exactly.")),
            Some(Parity::Compared { differing, max_delta }) => {
                format!("{backend}\n{} {differing} · {} {max_delta}/255", tl!("Pixels that differ"), tl!("Largest channel difference"))
            }
            None => backend.to_owned(),
        };
        let [_, _, width, height] = self.extent;
        let report = format!("{report} · {} {width} × {height}", tl!("Full-resolution area"));
        announce(ctx, report.clone(), Politeness::Polite);
        self.report = Some(report);
        self.reveal = !self.live || result.needs_review();
        self.changed = result.changed;
        self.show_before = false;
        if result.needs_review() {
            self.split = false;
            self.inspect = false;
        }
        self.before = (!before.is_empty()).then_some(Thumbnail::Pixels(result.size, before));
        self.native_change = result.native_change;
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
            Action::Removal(request) => {
                let message = self.removal.as_mut().ok_or("Review an empty layer package first.")?.update(session, request)?;
                announce(ctx, message, Politeness::Polite);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Action::InspectDocument => {
                self.inspection.as_mut().ok_or("Review an inspection package first.")?.start(session, ctx)?;
            }
            Action::FusionEnable | Action::FusionPreview => {
                let form = self.fusion.as_mut().ok_or("Import an HDR merge first.")?;
                if matches!(action, Action::FusionEnable) {
                    form.enable(session)?;
                    announce(ctx, tl!("HDR merge enabled for this target.").to_string(), Politeness::Polite);
                } else {
                    form.start(session, ctx)?;
                    announce(ctx, tl!("Rendering private preview…").to_string(), Politeness::Polite);
                }
            }
            Action::MixEnable | Action::MixPreview => {
                let form = self.mix.as_mut().ok_or("Import a layer blend first.")?;
                if matches!(action, Action::MixEnable) {
                    form.enable(session)?;
                    announce(ctx, tl!("Mix enabled for this target.").to_string(), Politeness::Polite);
                } else {
                    form.start(session, ctx)?;
                    announce(ctx, tl!("Rendering private preview…").to_string(), Politeness::Polite);
                }
            }
            Action::GuideEnable | Action::GuidePreview => {
                let form = self.guides.as_mut().ok_or("Import a guide layout first.")?;
                if matches!(action, Action::GuideEnable) {
                    form.enable(session)?;
                    announce(ctx, tl!("Guides enabled for this target.").to_string(), Politeness::Polite);
                } else {
                    form.start(session, ctx)?;
                    announce(ctx, tl!("Planning guides…").to_string(), Politeness::Polite);
                }
            }
            Action::MatteEnable | Action::MattePreview => {
                let form = self.matte.as_mut().ok_or("Import a tool first.")?;
                if matches!(action, Action::MatteEnable) {
                    form.enable(session)?;
                    announce(ctx, tl!("Mask tool enabled for this target.").to_string(), Politeness::Polite);
                } else {
                    form.preview(session, ctx)?;
                    announce(ctx, tl!("Rendering private preview…").to_string(), Politeness::Polite);
                }
            }
            Action::CardEnable | Action::CardPreview => {
                let form = self.card.as_mut().ok_or("Import a card first.")?;
                if matches!(action, Action::CardEnable) {
                    form.enable(session)?;
                    announce(ctx, tl!("Variables enabled. Review the current values.").to_string(), Politeness::Polite);
                } else {
                    form.preview(session, ctx)?;
                    announce(ctx, tl!("Rendering private preview…").to_string(), Politeness::Polite);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Action::StrokeFile(_)
            | Action::PresetFile(_)
            | Action::Choose
            | Action::LocatePattern
            | Action::UpdatePattern
            | Action::ChooseFolder
            | Action::Place(_)
            | Action::Art(_) => return Ok(()),
            #[cfg(not(target_arch = "wasm32"))]
            Action::RecoverPattern(entry) => {
                self.reset();
                let saved = self.pattern.as_ref().and_then(|hint| hint.as_ref().ok()).ok_or("Select the original pattern layer.")?;
                let catalog = self.library.report().ok_or("Wait for the library scan to finish.")?;
                let review = saved.recover_from_library(session, catalog, &entry)?;
                self.matte = Some(matte::Form::new(review));
                announce(ctx, tl!("Original pattern found. Review saved settings before enabling.").to_string(), Politeness::Polite);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Action::ReviewEntry(entry) => {
                self.open_package(session, |s| s.import_package_entry(&entry))?;
                announce(ctx, tl!("Package off. Review permissions before enabling.").to_string(), Politeness::Polite);
            }
            Action::Diffusion => self.imported(session.import_bundled_diffusion()),
            Action::Discard => {
                session.clear_plugin_review();
                self.reset();
                announce(ctx, tl!("Package disabled. Preview discarded.").to_string(), Politeness::Polite);
            }
            Action::Mend => self.imported(session.import_bundled_mend()),
            Action::Grade => self.imported(session.import_bundled_grade()),
            Action::Bundle => self.imported(session.import_bundled_portrait()),
            Action::Enable => {
                let mut review = self.review.take().ok_or("Import a Portrait, Mend or Grade package first.")?;
                if session.active().is_none_or(|d| d.doc.selection.is_none()) {
                    return Err(tl!("Select an area and import again.").into());
                }
                let destination = if self.copy {
                    tl!("Read selection and create a copy · one undo")
                } else if matches!(review.package().settings, Settings::Mend { .. }) {
                    tl!("Read selection and add a repair layer · one undo")
                } else {
                    tl!("Read and write selection · one undo")
                };
                let mut scope = format!("{destination}  {}", review.label);
                if let [Some(first), second] = self.references {
                    review.choose_reference(first).map_err(|e| e.to_string())?;
                    if let Some(index) = second {
                        review.choose_second_reference(index).map_err(|e| e.to_string())?;
                    }
                    for (slot, choice) in self.references.iter().enumerate() {
                        if let Some(index) = choice {
                            let label = review.references().nth(*index).ok_or("Choose a listed reference layer.")?;
                            let title = format!("{}  {label}", reference_title(slot));
                            scope.push_str(&format!("\n{title}"));
                            self.donors.push((title, None));
                        }
                    }
                }
                self.scope = Some(scope);
                let enabled = review.enable_for(session, self.copy).map_err(|e| e.to_string())?;
                match enabled.controls(session).map_err(|e| e.to_string())? {
                    Settings::Portrait { radius, detail_gain, tone_gain } => {
                        (self.radius, self.detail, self.tone) = (radius, detail_gain * 100.0, tone_gain * 100.0);
                    }
                    Settings::Mend { reach, texture, strength } => self.repair = Some((reach, texture, strength)),
                    Settings::Grade { strength, .. } => self.grade = Some(strength),
                    _ => return Err(tl!("Choose a Portrait, Mend or Grade package.").into()),
                }
                self.live = enabled.offers_gpu_preview();
                self.values = enabled.package().defaults();
                self.brushes = enabled.brushes().map(str::to_owned).collect();
                announce(ctx, format!("{} · {destination}", tl!("Enabled for this selection only")), Politeness::Polite);
                self.enabled = Some(enabled);
            }
            Action::Preview | Action::Verify => {
                self.refresh = None;
                let verify = matches!(action, Action::Verify);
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
                let job = if verify { enabled.verify_draft(session) } else { enabled.start_with(session, &params, &self.values) }.map_err(|e| e.to_string())?;
                let mut job = if verify {
                    job
                } else if self.live {
                    job.with_gpu_draft()
                } else if self.gpu && self.compare {
                    job.with_gpu_comparison()
                } else if self.gpu {
                    job.with_gpu_preview()
                } else {
                    job
                };
                let wake = ctx.clone();
                let mut transform = {
                    let color = session.color();
                    let doc = &session.active().ok_or("Open a document.")?.doc;
                    let display = color.main_display;
                    self.display_key = Some(color.display_signature_for(doc, display));
                    let canvas = color.canvas_display_for(doc, display).map_err(|e| e.to_string())?;
                    let proof = color.proof_ref(doc.id).is_some_and(|p| p.enabled);
                    if proof || canvas.transform.is_some() { Some(color.display_transform_for(doc, display).map_err(|e| e.to_string())?) } else { None }
                };
                job.use_native_display(&mut transform);
                let need_thumbnails = self.donors.iter().any(|(_, texture)| texture.is_none());
                self.running = Some(PreviewTask::start_reviewed(
                    &enabled.package().status.digest,
                    move |stop| {
                        let mut preview = job.render_interruptible(stop.clone())?;
                        let mut thumbnails = if need_thumbnails { preview.donors.clone() } else { Vec::new() };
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
                            for donor in &mut thumbnails {
                                convert(&mut donor.rgba)?;
                            }
                            if let Some((_, pixels)) = &mut preview.closeup {
                                convert(pixels)?;
                            }
                        }
                        Ok((preview, thumbnails))
                    },
                    move || wake.request_repaint(),
                )?);
            }
        }
        Ok(())
    }
}

impl StackDialog for Portrait {
    type Result = (std::sync::Arc<()>, Accepted);

    fn id(&self) -> DialogId {
        dialog_id("photocraft.portrait")
    }

    fn show(&mut self, ui: &mut egui::Ui, _stack: &DialogStack) -> Option<DialogResult<Self::Result>> {
        if self.automated || craft::ui::runtime::windows::WindowHost::of(ui.ctx()).injected_pass() {
            self.action = None;
            return None;
        }
        let mut ready = self.ready();
        let form = FormDialog::new(tl!("Plugin Package").to_string(), Bind::bound(&mut ready));
        #[cfg(not(target_arch = "wasm32"))]
        let form = if self.inspection.is_some() || self.removal.is_some() {
            form.buttons(craft::ui::patterns::form_dialogs::FormButtons::Close).history(false)
        } else {
            form
        };
        let shown = form
            .alt_resets(false)
            .enter_confirms(false)
            .ok_label(tl!("Apply").to_string())
            .ok_enabled(self.ready())
            .ok_reason(
                if self.pending_preset() {
                    tl!("Finish or cancel the preset choice before applying.")
                } else if self.state == ReviewState::Provisional {
                    tl!("Verify the provisional preview on CPU first.")
                } else if self.state == ReviewState::Correction {
                    tl!("Review and accept the corrected CPU preview first.")
                } else if self.show_before {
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
                self.workspace(ui);
                *ready = self.ready();
                *ready
            });
        if shown.accepted.is_some() && self.ready() {
            let document = self.document.clone();
            let accept = |value| DialogResult::Ok((document, value));
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(form) = &mut self.art {
                return form.accept().map(|p| accept(Accepted::Art(p)));
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(form) = self.place.take() {
                return Some(accept(Accepted::Place(Box::new(form))));
            }
            if let Some(form) = &mut self.fusion {
                return form.enabled.take().map(|tool| accept(Accepted::Fusion(Box::new(tool))));
            }
            if let Some(form) = &mut self.mix {
                return form.enabled.take().map(|tool| accept(Accepted::Mix(Box::new(tool))));
            }
            if let Some(form) = &mut self.guides {
                return form.enabled.take().map(|tool| accept(Accepted::Guides(Box::new(tool))));
            }
            if let Some(form) = &mut self.matte {
                return form.enabled.take().map(|tool| accept(Accepted::Matte(Box::new(tool))));
            }
            if let Some(form) = &mut self.card {
                return form.enabled.take().map(|card| accept(Accepted::Variables(Box::new(card))));
            }
            return self.enabled.take().map(|enabled| accept(Accepted::Pixels(Box::new(enabled))));
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }
}

fn automated_review(app: &PhotocraftApp, ctx: &egui::Context) -> bool {
    app.automation_input
        || app.control_invoked
        || app.programmatic_playback
        || app.session.authorize.is_some()
        || craft::ui::runtime::windows::WindowHost::of(ctx).injected_pass()
}

pub(super) fn has_review(app: &PhotocraftApp) -> bool {
    app.framework.dialogs.is_open::<Portrait>() || app.session.plugin_review_status().is_some()
}

// Drop the entire form, including pending offers, pending tasks, overlays and textures.
// Drain its cancellation here so it cannot clear a later document's new import.
pub(super) fn dismiss_stale(app: &mut PhotocraftApp, ctx: &egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    app.retire_stale_pick();
    let automated = automated_review(app, ctx);
    if let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() {
        dialog.automated = automated;
        if automated {
            dialog.action = None;
        }
        // File confirmations run inside the shared panel, before the normal post-frame guard.
        #[cfg(not(target_arch = "wasm32"))]
        if dialog.presets.pending() && dialog.enabled.as_ref().is_none_or(|enabled| enabled.controls(&app.session).is_err()) {
            dialog.presets.reset();
        }
    }
    let current = app.session.plugin_document();
    if app.framework.dialogs.get_mut::<Portrait>().is_some_and(|dialog| !std::sync::Arc::ptr_eq(&dialog.document, current)) {
        app.framework.dialogs.cancel::<Portrait>(ctx);
        let _ = app.framework.dialogs.take::<Portrait>();
        ctx.request_repaint();
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>()
        && !automated
        && let Some(Err(error)) = dialog
            .inspection
            .as_ref()
            .map(|form| form.review.check(&app.session))
            .or_else(|| dialog.removal.as_ref().map(|form| form.review.check(&app.session)))
    {
        app.session.clear_plugin_review();
        announce(ctx, error.clone(), Politeness::Polite);
        dialog.imported(Err(error));
        dialog.reveal = true;
        ctx.request_repaint();
    }
}

pub(super) fn quit(app: &mut PhotocraftApp) {
    app.session.retire_plugin_document();
    let ctx = app.ctx().clone();
    dismiss_stale(app, &ctx);
    let _ = app.framework.dialogs.take::<Portrait>();
}

pub(super) fn take(app: &mut PhotocraftApp, ctx: &egui::Context) {
    dismiss_stale(app, ctx);
    let automated = automated_review(app, ctx);
    if let Some(result) = app.framework.dialogs.take::<Portrait>() {
        if let DialogResult::Ok((document, enabled)) = result {
            if !std::sync::Arc::ptr_eq(&document, app.session.plugin_document()) {
                ctx.request_repaint();
                return;
            }
            if automated {
                crate::notices::error(app, tl!("Apply the package yourself in the editor window.").to_string());
            } else {
                let outcome = match enabled {
                    #[cfg(not(target_arch = "wasm32"))]
                    Accepted::Art(tool) => tool.apply(&mut app.session),
                    #[cfg(not(target_arch = "wasm32"))]
                    Accepted::Place(mut form) => {
                        let Some(tool) = form.accept() else {
                            app.session.clear_plugin_review();
                            return;
                        };
                        let result = tool.apply(&mut app.session);
                        if let Err(error) = &result
                            && form.check(&app.session).is_ok()
                        {
                            form.reset();
                            announce(ctx, error.to_string(), Politeness::Polite);
                            app.framework.dialogs.open(Portrait {
                                document: app.session.plugin_document().clone(),
                                place: Some(*form),
                                error: Some(error.to_string()),
                                ..Portrait::default()
                            });
                            ctx.request_repaint();
                            return;
                        }
                        result
                    }
                    Accepted::Fusion(tool) => tool.apply(&mut app.session),
                    Accepted::Mix(tool) => tool.apply(&mut app.session),
                    Accepted::Guides(tool) => tool.apply(&mut app.session),
                    Accepted::Matte(tool) => tool.apply(&mut app.session),
                    Accepted::Pixels(enabled) => enabled.apply(&mut app.session),
                    Accepted::Variables(card) => card.apply(&mut app.session),
                };
                if let Err(e) = outcome {
                    crate::notices::error(app, e.to_string());
                }
            }
        }
        app.session.clear_plugin_review();
        ctx.request_repaint();
        return;
    }
    let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() else { return };
    #[cfg(not(target_arch = "wasm32"))]
    if automated && (dialog.inspection.is_some() || dialog.removal.is_some()) {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if dialog.action.is_none()
        && let Some(outcome) = dialog.inspection.as_mut().and_then(|form| form.poll(&app.session))
    {
        let message = outcome.unwrap_or_else(|error| {
            dialog.error = Some(error.clone());
            error
        });
        announce(ctx, message, Politeness::Polite);
        ctx.request_repaint();
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(form) = &dialog.art
        && let Err(error) = form.check(&app.session)
    {
        app.session.clear_plugin_review();
        announce(ctx, error.clone(), Politeness::Polite);
        dialog.imported(Err(error));
        ctx.request_repaint();
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(form) = &mut dialog.place {
        if let Err(error) = form.check(&app.session) {
            app.session.clear_plugin_review();
            announce(ctx, error.clone(), Politeness::Polite);
            dialog.imported(Err(error));
            ctx.request_repaint();
            return;
        }
        if dialog.action.is_none()
            && let Some(result) = form.poll(&app.session)
        {
            match result {
                Ok(()) => announce(ctx, tl!("Private placement preview ready.").to_string(), Politeness::Polite),
                Err(error) => {
                    announce(ctx, error.clone(), Politeness::Polite);
                    dialog.error = Some(error);
                }
            }
            ctx.request_repaint();
            return;
        }
    }
    if let Some(Err(error)) = dialog
        .guides
        .as_ref()
        .and_then(|form| form.enabled.as_ref())
        .map(|tool| tool.check(&app.session))
        .or_else(|| dialog.fusion.as_ref().and_then(|form| form.enabled.as_ref()).map(|tool| tool.check(&app.session)))
        .or_else(|| dialog.mix.as_ref().and_then(|form| form.enabled.as_ref()).map(|tool| tool.check(&app.session)))
        .or_else(|| dialog.matte.as_ref().and_then(|form| form.enabled.as_ref()).map(|tool| tool.check(&app.session)))
    {
        app.session.clear_plugin_review();
        announce(ctx, error.clone(), Politeness::Polite);
        dialog.imported(Err(error));
        ctx.request_repaint();
        return;
    }
    if let Some(enabled) = dialog.card.as_ref().and_then(|form| form.enabled.as_ref())
        && let Err(error) = enabled.check(&app.session)
    {
        announce(ctx, error.clone(), Politeness::Polite);
        dialog.imported(Err(error));
        ctx.request_repaint();
        return;
    }
    // A queued replacement or discard wins even if the old worker has finished.
    if dialog.action.is_none()
        && let Some(outcome) = dialog
            .guides
            .as_mut()
            .and_then(|form| form.poll(&app.session))
            .or_else(|| dialog.fusion.as_mut().and_then(|form| form.poll(&app.session)))
            .or_else(|| dialog.mix.as_mut().and_then(|form| form.poll(&app.session)))
            .or_else(|| dialog.matte.as_mut().and_then(|form| form.poll(&app.session)))
            .or_else(|| dialog.card.as_mut().and_then(|form| form.poll(&app.session)))
    {
        match outcome {
            Ok(()) => announce(ctx, tl!("Private preview ready.").to_string(), Politeness::Polite),
            Err(error) => {
                announce(ctx, error.clone(), Politeness::Polite);
                dialog.error = Some(error);
            }
        }
        ctx.request_repaint();
        return;
    }
    dialog.high_depth = app.session.active().is_some_and(|d| d.doc.depth != photocraft_color::SampleType::U8);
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
            dialog.action = None;
            dialog.obsolete = false;
            dialog.refresh = None;
            for (_, texture) in &mut dialog.donors {
                *texture = None;
            }
            dialog.preview = None;
            dialog.before = None;
            dialog.closeup = None;
            dialog.native_change = None;
            dialog.range = RangeView::default();
            dialog.preview_error(ctx, tl!("Display or proof settings changed. Preview again.").into());
            ctx.request_repaint();
            return;
        }
    }
    if let Some(form) = &mut dialog.matte {
        form.tablet = app.stylus.use_pressure;
    }
    dialog.pressure = app.stylus.pressure();
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(Action::PresetFile(picker)) = &dialog.action {
        let picker = picker.clone();
        dialog.action = None;
        dialog.error = None;
        if let Err(error) = presets::request(app, ctx, picker) {
            announce(ctx, error.clone(), Politeness::Polite);
            if let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() {
                dialog.error = Some(error);
            }
        }
        ctx.request_repaint();
        return;
    }
    if let Some(rx) = &dialog.running {
        let Some(outcome) = rx.poll() else { return };
        let task = dialog.running.take();
        if std::mem::take(&mut dialog.obsolete) {
            ctx.request_repaint();
            return;
        }
        if let Err(e) = outcome.and_then(|preview| dialog.completed(&app.session, ctx, preview)) {
            dialog.preview_error(ctx, e);
        }
        drop(task);
        ctx.request_repaint();
        return;
    }
    if dialog.action.is_none()
        && let Some(deadline) = dialog.refresh
    {
        let remaining = deadline - ctx.input(|i| i.time);
        if remaining > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining.min(0.12)));
            return;
        }
        dialog.refresh = None;
        dialog.action = Some(Action::Preview);
    }
    let Some(action) = dialog.action.take() else { return };
    if automated {
        dialog.error = Some(tl!("Review and enable the package yourself in the editor window.").to_string());
        return;
    }
    ctx.request_repaint();
    #[cfg(not(target_arch = "wasm32"))]
    if let Action::StrokeFile(request) = action {
        if let Err(e) = matte::stroke_files::request(app, ctx, request) {
            announce(ctx, e.clone(), Politeness::Polite);
            if let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() {
                dialog.error = Some(e);
            }
        }
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Action::Place(request) = action {
        if let Err(e) = place::request(app, ctx, request) {
            announce(ctx, e.clone(), Politeness::Polite);
            if let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() {
                dialog.error = Some(e);
            }
        }
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Action::Art(request) = action {
        if let Err(e) = art::request(app, ctx, request) {
            announce(ctx, e.clone(), Politeness::Polite);
            if let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() {
                dialog.error = Some(e);
            }
        }
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(action, Action::Choose | Action::LocatePattern | Action::UpdatePattern | Action::ChooseFolder) {
        use craft::host::{PickKind, PickRequest, Picked};
        let folder = matches!(action, Action::ChooseFolder);
        let update = matches!(action, Action::UpdatePattern);
        let recovery = if update || matches!(action, Action::LocatePattern) {
            let Some(Ok(saved)) = &dialog.pattern else { return };
            Some(saved.clone())
        } else {
            None
        };
        if !folder && std::sync::Arc::weak_count(&dialog.package_picker) == 0 {
            dialog.reset();
            app.session.clear_plugin_review();
        }
        let owner = std::sync::Arc::downgrade(&dialog.package_picker);
        let Some(serial) = app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) else { return };
        let document = app.session.plugin_document().clone();
        let request = if folder {
            PickRequest::folder("plugin-library").title(tl!("Choose a local package folder"))
        } else {
            PickRequest::new(PickKind::Open, "file").filter("Plugin package", &["craftplugin"])
        };
        let current = move |app: &PhotocraftApp| {
            owner.upgrade().is_some()
                && std::sync::Arc::ptr_eq(&document, app.session.plugin_document())
                && app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) == Some(serial)
        };
        if let Err(e) = app.ask_owned_file(request, current, move |app, picked| {
            if automated_review(app, app.ctx()) {
                return Err(tl!("Choose the package directly in the editor.").into());
            }
            let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>() else { return Ok(json!(null)) };
            let Picked::Paths(paths) = picked else { return Err(tl!("Choose a local file or folder.").into()) };
            let [path] = paths.as_slice() else { return Err(tl!("Choose one file or folder.").into()) };
            if folder {
                dialog.library.start(path.clone())?;
            } else if let Some(saved) = recovery {
                let result = if update { saved.choose_update(&mut app.session, path) } else { saved.locate(&mut app.session, path) };
                let message = match result {
                    Ok(review) => {
                        dialog.matte = Some(matte::Form::new(review));
                        if update {
                            tl!("Update is off. Compare both versions before enabling.").to_string()
                        } else {
                            tl!("Original pattern found. Review saved settings before enabling.").to_string()
                        }
                    }
                    Err(error) => {
                        dialog.error = Some(error.clone());
                        dialog.reveal = true;
                        error
                    }
                };
                announce(app.ctx(), message, Politeness::Polite);
            } else if let Err(error) = dialog.open_package(&mut app.session, |s| s.import_package_file(path)) {
                dialog.error = Some(error);
                dialog.reveal = true;
            }
            Ok(json!(null))
        }) {
            crate::notices::error(app, e);
        }
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    let removing = matches!(action, Action::Removal(removal::Request::Confirm));
    if let Err(e) = dialog.update(&mut app.session, ctx, action) {
        #[cfg(not(target_arch = "wasm32"))]
        if dialog.inspection.is_some() || dialog.removal.is_some() {
            announce(ctx, e.clone(), Politeness::Polite);
            dialog.error = Some(e);
            return;
        }
        if dialog.guides.is_some() || dialog.card.is_some() || dialog.fusion.is_some() || dialog.mix.is_some() || dialog.matte.is_some() {
            announce(ctx, e.clone(), Politeness::Polite);
            dialog.error = Some(e);
        } else if dialog.enabled.is_some() {
            dialog.preview_error(ctx, e);
        } else {
            announce(ctx, e.clone(), Politeness::Polite);
            dialog.imported(Err(e));
            dialog.reveal = true;
        }
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        if removing {
            app.session.clear_plugin_review();
            app.framework.dialogs.cancel::<Portrait>(ctx);
            let _ = app.framework.dialogs.take::<Portrait>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::pan_drag;
    use egui::vec2;

    #[test]
    fn returning_before_the_next_pass_drops_the_old_dialog_and_queued_import() {
        use super::{Action, PhotocraftApp, Portrait, open, take};
        use serde_json::json;

        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width":40,"height":30})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let ctx = app.ctx().clone();
        let id = open(&mut app).unwrap();
        let dialog = app.framework.dialogs.get_mut::<Portrait>().unwrap();
        dialog.action = Some(Action::Bundle);
        dialog.strokes.push(vec![[1., 2., 1.]]);
        app.session.execute("file.new", json!({"width":40,"height":30})).unwrap();
        assert!(app.session.set_active(0));
        app.session.import_bundled_grade().unwrap();
        let fresh = app.session.plugin_review_status().unwrap();
        take(&mut app, &ctx);
        assert!(app.framework.dialogs.get_dyn(id).is_none());
        assert_eq!(app.session.plugin_review_status(), Some(fresh));
        open(&mut app).unwrap();
        let dialog = app.framework.dialogs.get_mut::<Portrait>().unwrap();
        assert!(dialog.strokes.is_empty() && dialog.action.is_none() && !dialog.ready());
    }

    #[test]
    fn native_optics_map_exposure_moves_only_the_highlight_threshold() {
        use super::range_level;
        let block = Some([-0.01, 2.0]);
        let normal = range_level(Some([0.0, 1.0]), false, 1.0);
        assert!(range_level(None, false, 1.0) < normal);
        assert!(range_level(block, false, 1.0) > normal);
        assert_eq!(range_level(block, false, 2.0), normal);
        assert!(range_level(block, true, 2.0) > normal);
        assert_eq!(range_level(Some([0.0, 2.0]), true, 1.0), normal);
    }

    #[test]
    fn apply_requires_a_current_exact_result_in_view() {
        use super::{Portrait, ReviewState};
        let ctx = egui::Context::default();
        let image = egui::ColorImage::from_rgba_unmultiplied([1, 1], &[10, 20, 30, 255]);
        let mut dialog = Portrait { changed: 1, preview: Some(ctx.load_texture("Result", image, egui::TextureOptions::LINEAR)), ..Default::default() };
        for state in [ReviewState::Pending, ReviewState::Provisional, ReviewState::Correction] {
            dialog.state = state;
            assert!(!dialog.ready());
        }
        dialog.state = ReviewState::Exact;
        assert!(dialog.ready());
        dialog.show_before = true;
        assert!(!dialog.ready());
        dialog.show_before = false;
        dialog.dirty = true;
        assert!(!dialog.ready());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn automated_passes_hide_private_review_labels_and_drop_queued_inspections() {
        use super::{Action, PhotocraftApp, Portrait, StackDialog, dismiss_stale, open};
        use egui_kittest::{Harness, kittest::Queryable};

        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width":40,"height":30})).unwrap();
        open(&mut app).unwrap();
        let dialog = app.framework.dialogs.get_mut::<Portrait>().unwrap();
        dialog.pattern = Some(Err("Private layer label".into()));
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(vec2(1440., 1000.)).build_ui_state(
            |ui, app: &mut Box<PhotocraftApp>| {
                dismiss_stale(app, ui.ctx());
                let dialog = app.framework.dialogs.get_mut::<Portrait>().unwrap();
                let _ = dialog.show(ui, &Default::default());
            },
            app,
        );
        for signal in 0..4 {
            let app = h.state_mut();
            app.automation_input = signal == 0;
            app.control_invoked = signal == 1;
            app.programmatic_playback = signal == 2;
            app.session.authorize = if signal == 3 { Some(|_, _| Ok(())) } else { None };
            app.framework.dialogs.get_mut::<Portrait>().unwrap().action = Some(Action::InspectDocument);
            h.run_steps(2);
            assert!(h.query_by_label("Private layer label").is_none());
            assert!(h.state_mut().framework.dialogs.get_mut::<Portrait>().unwrap().action.is_none());
            h.state_mut().framework.dialogs.get_mut::<Portrait>().unwrap().action =
                Some(Action::StrokeFile(super::matte::stroke_files::Request::Choose(craft::host::PickKind::Save)));
            h.run_steps(2);
            assert!(!h.state().file_dialog_open());
            assert!(h.state_mut().framework.dialogs.get_mut::<Portrait>().unwrap().action.is_none());
            h.state_mut().framework.dialogs.get_mut::<Portrait>().unwrap().action = Some(Action::Removal(super::removal::Request::Confirm));
            h.run_steps(2);
            assert!(h.state_mut().framework.dialogs.get_mut::<Portrait>().unwrap().action.is_none());
        }
        h.state_mut().session.authorize = None;
        h.run_steps(2);
        assert!(h.query_by_label("Private layer label").is_some());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn mask_review_can_open_without_a_selection_or_template_variables() {
        use super::{PhotocraftApp, Portrait, open};
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width":40,"height":30,"mode":"rgb"})).unwrap();
        let d = app.session.active().unwrap();
        assert!(d.doc.selection.is_none() && d.doc.variables.defs.is_empty());
        open(&mut app).unwrap();
        assert!(!app.framework.dialogs.get_mut::<Portrait>().unwrap().ready());
        assert!(app.session.plugin_review_status().is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn retired_package_picks_cannot_block_save_as_or_report_late_errors() {
        use super::{Action, PhotocraftApp, Portrait, open, take};
        use craft::host::{PickKind, Picked, ScriptedFiles};
        use serde_json::json;
        use std::sync::Arc;

        for action in [Action::Choose, Action::ChooseFolder] {
            let files = Arc::new(ScriptedFiles::held());
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services { files: Some(files.clone()), ..Default::default() });
            let ctx = app.ctx().clone();
            app.run("file.new", json!({"width":40,"height":30})).unwrap();
            open(&mut app).unwrap();
            app.framework.dialogs.get_mut::<Portrait>().unwrap().action = Some(action);
            take(&mut app, &ctx);
            assert!(app.file_dialog_open());
            app.session.execute("file.new", json!({"width":40,"height":30})).unwrap();
            app.ui.status = "replacement".into();
            app.ui.status_error = false;
            files.answer(Picked::Failed("retired".into())).unwrap();
            app.poll_file_dialog();
            assert_eq!(app.ui.status, "replacement");
            assert!(!app.ui.status_error && !app.file_dialog_open());

            open(&mut app).unwrap();
            app.framework.dialogs.get_mut::<Portrait>().unwrap().action = Some(Action::Choose);
            take(&mut app, &ctx);
            assert!(app.file_dialog_open());
            assert!(app.session.set_active(0));
            crate::menus::invoke(&mut app, &ctx, "file.saveAs", json!({})).unwrap();
            assert_eq!(files.requests().last().unwrap().kind, PickKind::Save);
            assert_eq!(files.open(), 1);
            super::dismiss_stale(&mut app, &ctx);
            assert!(app.file_dialog_open());
            files.answer(Picked::Cancelled).unwrap();
            app.poll_file_dialog();
            assert!(!app.file_dialog_open());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn pending_package_and_folder_replies_expire_when_another_review_opens_in_the_same_dialog() {
        use super::{Action, PhotocraftApp, Portrait, open, take};
        use craft::host::{Picked, ScriptedFiles};
        use serde_json::json;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("CrossGrain.craftplugin");
        std::fs::write(&package, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../engine-core/src/cmd/fixtures/CrossGrain.craftplugin"))).unwrap();
        for (folder, path) in [(false, package), (true, dir.path().to_owned())] {
            let files = Arc::new(ScriptedFiles::held());
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services { files: Some(files.clone()), ..Default::default() });
            let ctx = app.ctx().clone();
            app.run("file.new", json!({"width":40,"height":30,"mode":"rgb"})).unwrap();
            app.run("select.all", json!({})).unwrap();
            open(&mut app).unwrap();
            for _ in 0..2 {
                app.framework.dialogs.get_mut::<Portrait>().unwrap().action = Some(if folder { Action::ChooseFolder } else { Action::Choose });
                take(&mut app, &ctx);
            }
            assert_eq!(files.requests().len(), 1);
            assert!(app.file_dialog_open());
            app.framework.dialogs.get_mut::<Portrait>().unwrap().action = Some(Action::Diffusion);
            take(&mut app, &ctx);
            let replacement = app.session.plugin_review_status().unwrap();
            files.answer(Picked::Paths(vec![path])).unwrap();
            app.poll_file_dialog();
            assert!(!app.file_dialog_open());
            assert_eq!(app.session.plugin_review_status().unwrap(), replacement);
            let dialog = app.framework.dialogs.get_mut::<Portrait>().unwrap();
            assert!(dialog.library.folder().is_none());
            dialog.action = Some(Action::Enable);
            take(&mut app, &ctx);
            assert_eq!(app.framework.dialogs.get_mut::<Portrait>().unwrap().enabled.as_ref().unwrap().package().status, replacement);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn folder_picker_cancel_keeps_the_library_without_importing() {
        use super::{Action, PhotocraftApp, Portrait, open, take};
        use crate::canvas::testing::frame;
        use craft::host::{PickKind, Picked, ScriptedFiles};
        use serde_json::json;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let files = Arc::new(ScriptedFiles::answering([Picked::Paths(vec![dir.path().to_owned()]), Picked::Cancelled]));
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services { files: Some(files.clone()), ..Default::default() });
        app.run("file.new", json!({"width":40,"height":30})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let revision = app.session.active().unwrap().revision;
        let ctx = app.ctx().clone();
        open(&mut app).unwrap();
        frame(&mut app);
        assert!(files.requests().is_empty());
        for _ in 0..2 {
            app.framework.dialogs.get_mut::<Portrait>().unwrap().action = Some(Action::ChooseFolder);
            take(&mut app, &ctx);
            frame(&mut app);
            app.poll_file_dialog();
            assert_eq!(app.framework.dialogs.get_mut::<Portrait>().unwrap().library.folder(), Some(dir.path()));
            assert!(app.session.plugin_review_status().is_none());
            assert_eq!(app.session.active().unwrap().revision, revision);
        }
        assert_eq!(files.requests().iter().map(|r| r.kind).collect::<Vec<_>>(), [PickKind::Folder, PickKind::Folder]);
    }

    #[test]
    fn high_depth_package_picker_keeps_review_off_until_keyboard_consent_and_can_discard() {
        use super::{PhotocraftApp, open};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;

        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width":40,"height":30,"mode":"rgb","depth":16})).unwrap();
        app.run("layer.new.layer", json!({"name":"Highlights"})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let revision = app.session.active().unwrap().revision;
        let mut h = Harness::builder()
            .with_context(app.ctx().clone())
            .with_size(vec2(1440.0, 1000.0))
            .build_ui_state(|ui, app: &mut Box<PhotocraftApp>| crate::dialogs::run(app, ui), app);
        open(h.state_mut()).unwrap();
        h.run_steps(3);
        assert!(h.query_by_label("Import bundled Mend").is_none());
        assert!(h.query_by_label("Enable for this selection").is_none());
        #[cfg(not(target_arch = "wasm32"))]
        for label in ["Import bundled Diffusion", "Back to packages"] {
            h.get_by_label(label).focus();
            h.run_steps(2);
            h.key_press(egui::Key::Space);
            h.run_steps(3);
        }
        assert!(h.state().session.plugin_review_status().is_none());
        for label in ["Import bundled Diffusion", "Enable for this selection", "Disable and discard preview"] {
            h.get_by_label(label).focus();
            h.run_steps(2);
            h.key_press(egui::Key::Space);
            h.run_steps(3);
            if label == "Import bundled Diffusion" {
                assert!(!h.state().session.plugin_review_status().unwrap().enabled);
                assert!(h.query_by_label("Disable and discard preview").is_none());
                assert!(h.query_by_label("Live GPU preview").is_none());
            } else if label == "Enable for this selection" {
                let dialog = h.state_mut().framework.dialogs.get_mut::<super::Portrait>().unwrap();
                let available = dialog.enabled.as_ref().unwrap().offers_gpu_preview();
                assert_eq!(dialog.live, available);
                assert_eq!(h.query_by_label("Live GPU preview").is_some(), available);
            }
        }
        assert!(h.state().session.plugin_review_status().is_none());
        assert!(h.query_by_label("Import bundled Diffusion").is_some());
        assert!(h.query_by_label("Enable for this selection").is_none());
        assert_eq!(h.state().session.active().unwrap().revision, revision);
    }

    #[test]
    fn pan_tracks_the_drag_in_screen_space_and_stops_at_the_crop() {
        let size = vec2(480.0, 240.0);
        let drag = vec2(48.0, -24.0);
        let origin = egui::Vec2::ZERO;
        let near = pan_drag(origin, drag, size, 2.0);
        let far = pan_drag(origin, drag, size, 4.0);
        assert!(near.x < far.x && far.x < 0.0);
        assert_eq!(near.x, -near.y);
        assert_eq!(pan_drag(near, -drag, size, 2.0), origin);
        let edge = pan_drag(origin, drag * 100.0, size, 4.0);
        assert_eq!(pan_drag(edge, drag, size, 4.0), edge);
        assert!(edge.x < near.x && edge.y > near.y);
    }
}
