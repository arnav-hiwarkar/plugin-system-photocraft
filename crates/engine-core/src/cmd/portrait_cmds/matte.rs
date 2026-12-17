//! Private coverage and layer proposals consumed by the package command.
mod channel;
mod develop;
mod finish;
pub use channel::NewChannel;
mod matching;
mod native;
mod pattern;
pub use pattern::PatternRecovery;
mod retouch;
#[cfg(not(target_arch = "wasm32"))]
mod stroke_file;
use craft_plugin_review::field::{adjust::Curves, filters::Filter, pattern::Pattern};
#[cfg(not(target_arch = "wasm32"))]
pub use stroke_file::StrokeSource;

use super::{Primaries, Target};
use crate::{Session, color_cmds::ColorExt};
pub use craft_plugin_review::brush::strokes::PenSample;
use craft_plugin_review::brush::{BrushSpec, PackFile, strokes::StrokeStyle};
use craft_plugin_review::field::retouch::Retouch;
use craft_plugin_review::{
    field::matte::{Matte, Operation, Profile, Source, Span},
    library::Host,
    tool::{Command, Ticket, ToolGrant, ToolOffer},
};
use photocraft_color::SampleType;
use photocraft_doc::{LayerId, LayerMask, PixelFormat};
use photocraft_geom::Rect;
use photocraft_raster::{Surface, spill};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, PartialEq)]
enum Recipe {
    Finish(Box<finish::Plan>),
    Curves(Vec<(String, Curves)>, Option<Box<develop::Plan>>),
    Match(craft_plugin_review::field::matching::Transfer, Option<LayerId>),
    Filter(Filter),
    Pattern(Pattern, [u32; 2], Option<Box<pattern::Replacement>>),
    Retouch(Retouch, Rect),
    Matte(Matte, Option<NewChannel>),
    Stroke(BrushSpec, StrokeStyle),
}

impl Recipe {
    fn channel(&self) -> Option<&NewChannel> {
        if let Self::Matte(_, channel) = self { channel.as_ref() } else { None }
    }

    fn load(&self) -> bool {
        matches!(self, Self::Matte(m, _) if m.operation == Operation::LoadSelection)
    }
}

// A composite depends on every layer, including ones outside the selected target.
// Keep only an identity token in the grant. A copy-on-write edit invalidates it.
#[derive(Clone)]
struct Composite(std::sync::Weak<photocraft_doc::Document>);

impl PartialEq for Composite {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

#[derive(Clone, PartialEq)]
struct Scope {
    composite: Option<Composite>,
    display: Option<u64>,
    target: Target,
    active: u64,
    selected: Vec<LayerId>,
    document: String,
    layer: String,
    background: bool,
    mask: Option<u64>,
    profile: Profile,
    recipe: Recipe,
}

fn check_canvas(size: photocraft_geom::Size) -> Result<(), String> {
    if size.width.min(size.height) == 0 || size.width.max(size.height) > 8192 || size.width.saturating_mul(size.height) > 16_777_216 {
        return Err("Choose a canvas up to 8192 pixels per side and 16 megapixels.".into());
    }
    Ok(())
}

impl Scope {
    fn read(s: &Session, recipe: &Recipe) -> Result<Self, String> {
        let reference = if let Recipe::Match(_, id) = recipe { *id } else { None };
        let target = super::target(s, [reference, None], true).map_err(|e| e.to_string())?;
        let d = s.active().ok_or("Document closed.")?;
        let layer = d.doc.layer(target.layer).ok_or("Layer removed.")?;
        if s.authorize.is_some() || s.color_restrict.is_some() || s.filter_mask_layer.is_some() || d.doc.timeline.is_some() || layer.video.is_some() {
            return Err("Use the editor directly on a still RGB composite.".into());
        }
        check_canvas(d.doc.size)?;
        let space = target.profile.as_ref().ok_or("Missing profile.")?.primaries(target.format.sample).map_err(|e| e.to_string())?;
        let profile = match (space, target.format.sample) {
            (Primaries::Rec709, SampleType::F32) => Profile::LinearSrgb,
            (Primaries::Rec709, _) => Profile::Srgb,
            (Primaries::DisplayP3, _) => Profile::DisplayP3,
            _ => return Err("Unsupported mask profile.".into()),
        };
        let mask = layer.mask.as_ref().map(|m| m.surface.generation());
        if layer.mask.as_ref().is_some_and(|m| m.surface.format().channels() != 1) || d.doc.selection.as_ref().is_some_and(|m| m.format() != PixelFormat::GRAY8)
        {
            return Err("Expected single-channel coverage.".into());
        }
        if let Recipe::Matte(recipe, channel) = recipe {
            if channel.is_some() != (recipe.operation == Operation::CreateChannel) {
                return Err("The channel destination does not match the package.".into());
            }
            if let Some(channel) = channel {
                channel.check(&d.doc)?;
            }
            if (recipe.source == Source::Selection || recipe.limit_to_selection) && target.selection.is_none() {
                return Err("Make a selection first.".into());
            }
            if mask.is_none()
                && (recipe.source == Source::ExistingMask
                    || (!matches!(recipe.operation, Operation::LoadSelection | Operation::CreateChannel)
                        && (recipe.operation != Operation::ReplaceMask || recipe.limit_to_selection)))
            {
                return Err("Choose a layer with an existing pixel mask.".into());
            }
        } else if let Recipe::Pattern(_, period, _) = recipe {
            pattern::check(s, &target, *period)?;
        } else if let Recipe::Curves(_, Some(plan)) = recipe {
            plan.check(&d.doc)?;
        } else if target.selection.is_none() {
            return Err("Make a selection to limit this tool.".into());
        }
        let display = if matches!(recipe, Recipe::Finish(_) | Recipe::Curves(..) | Recipe::Match(..) | Recipe::Filter(_)) {
            super::unlinked_target(s, target.layer).map_err(|e| e.to_string())?;
            if target.format.sample != SampleType::U8 || profile != Profile::Srgb || layer.locks != Default::default() {
                return Err("Choose an unlocked 8-bit sRGB layer.".into());
            }
            if matches!(recipe, Recipe::Finish(_)) {
                super::plain_rgb(layer).map_err(|e| e.to_string())?;
            }
            if matches!(recipe, Recipe::Filter(_) | Recipe::Finish(_)) && s.color().proof_ref(d.doc.id).is_some_and(|p| p.enabled || p.gamut_warning) {
                return Err("Turn off proof colors and gamut warnings before previewing this tool.".into());
            }
            Some(s.color().display_signature(&d.doc))
        } else if matches!(recipe, Recipe::Pattern(..)) {
            Some(s.color().display_signature(&d.doc))
        } else if let Recipe::Retouch(settings, area) = recipe {
            super::copy_target(s, target.layer).map_err(|e| e.to_string())?;
            if target.format.sample != SampleType::U8 || s.color().proof_ref(d.doc.id).is_some_and(|p| p.enabled || p.gamut_warning) {
                return Err("Use an 8-bit RGB layer and turn off proof colors and gamut warnings.".into());
            }
            settings.cost(area.width() as usize, area.height() as usize)?;
            Some(s.color().display_signature(&d.doc))
        } else {
            None
        };
        Ok(Self {
            composite: matches!(recipe, Recipe::Finish(_) | Recipe::Curves(..) | Recipe::Match(..) | Recipe::Pattern(..))
                .then(|| Composite(Arc::downgrade(&d.doc))),
            display,
            active: s.active_generation(),
            selected: d.selected_layers().to_vec(),
            document: d.doc.name.clone(),
            layer: layer.name.clone(),
            background: d.doc.is_background(target.layer),
            mask,
            profile,
            recipe: recipe.clone(),
            target,
        })
    }
}

pub struct MatteReview {
    offer: ToolOffer,
    saved_pattern: Option<Result<Box<pattern::Saved>, String>>,
    references: Vec<(LayerId, u64, String)>,
    scope: Scope,
}

impl Session {
    pub fn review_matte(&self) -> Result<Option<MatteReview>, String> {
        if self.plugin_review.status().is_none_or(|status| status.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        offer.tool.command.validate()?;
        let recipe = match &offer.tool.command {
            Command::Finish(plan) => Recipe::Finish(Box::new(finish::Plan::new(self, plan)?)),
            Command::Curves(c) => native::curves(self, std::slice::from_ref(c), None)?,
            Command::CurveStack(rows) => native::curves(self, rows, None)?,
            Command::Develop(recipe) => {
                let plan = develop::Plan::new(&self.active().ok_or("Document closed.")?.doc, recipe)?;
                native::curves(self, &recipe.adjustments, Some(Box::new(plan)))?
            }
            Command::Match(transfer) => {
                native::check_budget(&self.active().ok_or("Document closed.")?.doc, 1)?;
                Recipe::Match(craft_plugin_review::field::matching::Transfer { strength: transfer.strength }, None)
            }
            Command::Filter(f) => Recipe::Filter(*f),
            Command::Pattern(p) => {
                let size = self.active().ok_or("Document closed.")?.doc.size;
                Recipe::Pattern(p.clone(), [size.width, size.height], None)
            }
            Command::Retouch(r) => {
                let doc = &self.active().ok_or("Document closed.")?.doc;
                check_canvas(doc.size)?;
                let selection = doc.selection.as_ref().ok_or("Make a selection first.")?;
                if selection.format() != PixelFormat::GRAY8 || selection.default_bytes() != [0] {
                    return Err("Choose a bounded 8-bit selection.".into());
                }
                let scratch = spill::read_error_generation();
                selection.region_health(doc.bounds())?;
                let area = selection.snapshot_tiles(doc.bounds()).content_bounds().intersect(&doc.bounds());
                spill::check_since(scratch)?;
                if area.is_empty() {
                    return Err("Select pixels inside the canvas.".into());
                }
                Recipe::Retouch(r.clone(), area)
            }
            Command::Matte(recipe) => {
                let channel =
                    if recipe.operation == Operation::CreateChannel { Some(NewChannel::suggest(&self.active().ok_or("Document closed.")?.doc)) } else { None };
                Recipe::Matte(*recipe, channel)
            }
            Command::Stroke { brush, style } => Recipe::Stroke(brush.clone(), style.clone()),
            _ => return Err("Unsupported PhotoCraft tool.".into()),
        };
        let scope = Scope::read(self, &recipe)?;
        let references = if matches!(recipe, Recipe::Match(..)) {
            let doc = &self.active().ok_or("Document closed.")?.doc;
            let choices = super::reference_layers(doc, scope.target.layer);
            if choices.is_empty() {
                return Err("Add a different visible, unmasked Normal 8-bit RGB reference layer.".into());
            }
            choices
        } else {
            Vec::new()
        };
        let mut review = MatteReview { offer, scope, references, saved_pattern: None };
        review.saved_pattern = pattern::Saved::candidate(&review);
        Ok(Some(review))
    }
}

impl MatteReview {
    pub fn canvas_size(&self) -> [u32; 2] {
        let bounds = self.scope.target.bounds;
        [bounds.width(), bounds.height()]
    }
    pub fn pattern_period(&self) -> Option<[u32; 2]> {
        if let Recipe::Pattern(_, period, _) = self.scope.recipe { Some(period) } else { None }
    }
    pub fn set_pattern_period(&mut self, value: [u32; 2]) -> Result<(), String> {
        let Recipe::Pattern(_, period, _) = &mut self.scope.recipe else { return Err("Choose a pattern package.".into()) };
        pattern::validate_period(self.scope.target.bounds, value)?;
        *period = value;
        Ok(())
    }
    pub fn channel(&self) -> Option<&NewChannel> {
        self.scope.recipe.channel()
    }

    pub fn channel_mut(&mut self) -> Option<&mut NewChannel> {
        if let Recipe::Matte(_, channel) = &mut self.scope.recipe { channel.as_mut() } else { None }
    }

    pub fn is_finish(&self) -> bool {
        matches!(self.scope.recipe, Recipe::Finish(_))
    }
    pub fn is_curves(&self) -> bool {
        matches!(self.scope.recipe, Recipe::Curves(..) | Recipe::Match(..))
    }
    pub fn is_filter(&self) -> bool {
        matches!(self.scope.recipe, Recipe::Filter(_))
    }
    pub fn is_retouch(&self) -> bool {
        matches!(self.scope.recipe, Recipe::Retouch(..))
    }
    pub fn package(&self) -> &ToolOffer {
        &self.offer
    }
    pub fn destination(&self) -> String {
        let s = &self.scope;
        let t = &s.target;
        let channel_label;
        let dest: &str = match &s.recipe {
            Recipe::Pattern(_, [w, h], saved) => {
                let action = if let Some(saved) = saved {
                    format!(
                        "Regenerate RGBA pixels on {} #{} and replace data channels {}–{}",
                        s.layer,
                        t.layer.0,
                        saved.original.first + 1,
                        saved.original.first + 4
                    )
                } else {
                    format!("Add a full-canvas RGBA layer above {} #{} and four data channels", s.layer, t.layer.0)
                };
                return format!(
                    "{action} · {} #{} · revision {} · {} × {} · tile {w} × {h} px · {:?} {:?}",
                    s.document,
                    t.doc.0,
                    t.revision,
                    t.bounds.width(),
                    t.bounds.height(),
                    s.profile,
                    t.format.sample
                );
            }
            Recipe::Match(_, id) => {
                let reference = self.references.iter().find(|item| Some(item.0) == *id).map_or("choose a layer", |item| item.2.as_str());
                return format!(
                    "Read selected pixels from reference {reference} and target {} (#{}). Clip editable Curves to the target using the selection as a mask. {} #{} · revision {} · {} × {} · 8-bit sRGB",
                    s.layer,
                    t.layer.0,
                    s.document,
                    t.doc.0,
                    t.revision,
                    t.bounds.width(),
                    t.bounds.height()
                );
            }
            Recipe::Curves(_, Some(plan)) => {
                channel_label = plan.destination();
                &channel_label
            }
            Recipe::Finish(_) => "Add the listed clipped layers with editable masks above the source",
            Recipe::Curves(_, None) => "Insert editable Curves above this layer using the selection as a mask",
            Recipe::Filter(_) => "Read fully selected pixels and add a separate filtered layer above the source",
            Recipe::Retouch(..) => "Add a clipped correction with an editable mask",
            Recipe::Matte(_, Some(channel)) => {
                channel_label = channel.destination();
                &channel_label
            }
            Recipe::Matte(m, _) if m.operation == Operation::LoadSelection => "Replace document selection",
            Recipe::Stroke(..) if s.background && s.mask.is_none() => "Convert Background and reveal only painted parts of the current selection",
            Recipe::Stroke(..) if s.mask.is_none() => "Create a black mask and reveal only painted parts of the current selection",
            Recipe::Stroke(..) => "Reveal painted parts of the current selection on the existing mask",
            _ if s.background => "Convert Background to a layer and write its mask",
            _ if s.mask.is_none() => "Create editable layer mask",
            _ => "Edit existing layer mask",
        };
        format!(
            "{dest} · {} #{} · revision {} · {} #{} · {} × {} · {:?} {:?}",
            s.document,
            t.doc.0,
            t.revision,
            s.layer,
            t.layer.0,
            t.bounds.width(),
            t.bounds.height(),
            s.profile,
            t.format.sample
        )
    }
    pub fn settings(&self) -> String {
        let r = match &self.scope.recipe {
            Recipe::Match(t, _) => return format!("Match strength {:.1}% · selected sRGB pixels on both layers", t.strength * 100.),
            Recipe::Curves(rows, plan) => {
                let mut list = String::from("Apply from bottom to top · input → output (0–255)");
                if let Some(plan) = plan {
                    list.push_str(&format!("\nFirst and second alpha · {:?} · invert result {}", plan.recipe.blend, plan.recipe.invert));
                }
                for (i, (name, c)) in rows.iter().enumerate() {
                    list.push_str(&format!("\n{}. {name} · RGB {:?} · red {:?} · green {:?} · blue {:?}", i + 1, c.master, c.red, c.green, c.blue));
                }
                return list;
            }
            Recipe::Filter(f) => return native::settings(*f),
            Recipe::Pattern(p, period, _) => return pattern::describe(p, *period),
            Recipe::Retouch(r, area) => {
                return format!(
                    "Selected pixels only · ({}, {}) · {} × {} px · detail {} px · tone {} px · smoothing {} · texture gain {} · round brush {} px radius",
                    area.x0,
                    area.y0,
                    area.width(),
                    area.height(),
                    r.detail_radius,
                    r.tone_radius,
                    r.tone_smoothing,
                    r.texture_gain,
                    retouch::RADIUS
                );
            }
            Recipe::Finish(plan) => plan.matte,
            Recipe::Matte(r, _) => *r,
            Recipe::Stroke(b, style) => {
                return format!(
                    "{} · reveal within selection · radius {} px · hardness {} · flow {} · spacing {} · pressure size {} / flow {} / curve {} · tilt offset {} / flow {} · scatter {} · seed {}",
                    b.name,
                    b.radius,
                    b.hardness,
                    b.flow,
                    style.spacing.unwrap_or(b.spacing),
                    b.pressure_size,
                    b.pressure_flow,
                    style.pressure_curve,
                    style.tilt_offset,
                    style.tilt_flow,
                    style.scatter,
                    style.seed
                );
            }
        };
        let source = match r.source {
            Source::Luminance => "Linear luminance × alpha",
            Source::Alpha => "Layer alpha",
            Source::Selection => "Selection",
            Source::ExistingMask => "Raw layer mask",
        };
        let operation = match r.operation {
            Operation::ReplaceMask if self.is_finish() => "mask new layers",
            Operation::ReplaceMask => "replace mask",
            Operation::AddMask => "add to mask (maximum)",
            Operation::SubtractMask => "subtract from mask (floor at zero)",
            Operation::IntersectMask => "intersect with mask (minimum)",
            Operation::LoadSelection => "replace selection",
            Operation::CreateChannel => "create a new alpha channel",
        };
        let mut settings = format!("{source} → {operation}");
        if let Some([low, high]) = r.range {
            settings.push_str(&format!(" · range {low}–{high} · falloff {}", r.falloff));
        }
        if r.invert {
            settings.push_str(" · inverted");
        }
        if r.limit_to_selection {
            settings.push_str(" · limited to selection");
        }
        if let Recipe::Finish(plan) = &self.scope.recipe {
            plan.describe(&mut settings);
        }
        settings
    }
    pub fn enable(&self, s: &Session) -> Result<EnabledMatte, String> {
        if matches!(self.scope.recipe, Recipe::Match(_, None)) {
            return Err("Choose a reference layer first.".into());
        }
        if let Recipe::Curves(_, Some(plan)) = &self.scope.recipe {
            plan.pair()?;
        }
        if Scope::read(s, &self.scope.recipe)? != self.scope {
            return Err("Target changed. Import again.".into());
        }
        let grant = s.plugin_review.enable_tool(&self.offer, self.scope.clone())?;
        Ok(EnabledMatte { controls: self.scope.recipe.paint_controls(), grant, recipe: self.scope.recipe.clone(), pending: None, proposal: None })
    }
}

/// Host edits affect replay only. Device requirements, seed and scope stay package-owned.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintControls {
    pub radius: f32,
    pub hardness: f32,
    pub flow: f32,
    pub retouch: Option<Retouch>,
}

impl Recipe {
    fn paint_controls(&self) -> Option<PaintControls> {
        let round;
        let (brush, retouch) = match self {
            Self::Stroke(b, _) => (b, None),
            Self::Retouch(r, _) => {
                round = BrushSpec::round("Round", retouch::RADIUS);
                (&round, Some(r.clone()))
            }
            _ => return None,
        };
        Some(PaintControls { radius: brush.radius, hardness: brush.hardness, flow: brush.flow, retouch })
    }
}

pub struct EnabledMatte {
    controls: Option<PaintControls>,
    grant: ToolGrant<Scope>,
    recipe: Recipe,
    pending: Option<Arc<AtomicBool>>,
    proposal: Option<MatteResult>,
}

impl EnabledMatte {
    pub fn paint_controls(&self) -> Option<PaintControls> {
        self.controls.clone()
    }

    pub fn set_paint_controls(&mut self, controls: PaintControls) -> Result<(), String> {
        self.invalidate();
        if !(0.5..=64.).contains(&controls.radius) || !(0.0..=1.).contains(&controls.hardness) || !(0.0..=1.).contains(&controls.flow) {
            return Err("Invalid brush radius, hardness or flow.".into());
        }
        match (&self.recipe, &controls.retouch) {
            (Recipe::Retouch(_, area), Some(r)) => {
                r.cost(area.width() as usize, area.height() as usize)?;
            }
            (Recipe::Stroke(..), None) => {}
            _ => return Err("Controls do not match the enabled tool.".into()),
        }
        self.controls = Some(controls);
        Ok(())
    }

    /// Matched thumbnails from the accepted job, transferred once to the dialog.
    pub fn take_comparison(&mut self) -> Option<PaintComparison> {
        self.proposal.as_mut()?.comparison.take()
    }

    pub fn check(&self, s: &Session) -> Result<(), String> {
        self.grant.check(&s.plugin_review, &Scope::read(s, &self.recipe)?)
    }
    pub fn invalidate(&mut self) {
        self.proposal = None;
        if let Some(stop) = self.pending.take() {
            stop.store(true, Ordering::Release);
        }
    }
    pub fn stroke_guide(&self, s: &Session) -> Result<Option<StrokeGuide>, String> {
        if let Recipe::Retouch(_, area) = &self.recipe {
            self.check(s)?;
            return retouch::guide(s, *area).map(Some);
        }
        let Recipe::Stroke(b, style) = &self.recipe else { return Ok(None) };
        self.check(s)?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        let selection = doc.selection.as_ref().ok_or("Missing selection.")?;
        let w = doc.size.width as usize;
        let h = doc.size.height as usize;
        let step = w.max(h).div_ceil(320);
        let size = [w.div_ceil(step), h.div_ceil(step)];
        let mut rgba = Vec::with_capacity(size[0] * size[1] * 4);
        let scratch = spill::read_error_generation();
        for y in 0..size[1] {
            for x in 0..size[0] {
                let at = |i: usize, n: usize, len: usize| ((2 * i + 1) * len / (2 * n)) as i32;
                let v = (selection.sample_channel(at(x, size[0], w), at(y, size[1], h), 0) * 255.).round() as u8;
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        spill::check_since(scratch)?;
        Ok(Some(StrokeGuide {
            origin: [0., 0.],
            size,
            rgba,
            extent: [w as f32, h as f32],
            pressure: b.pressure_size > 0. || b.pressure_flow > 0. || style.pressure_curve != 0.,
            tilt: style.tilt_offset > 0. || style.tilt_flow > 0.,
        }))
    }
    pub fn start(&mut self, s: &Session) -> Result<MatteJob, String> {
        self.start_strokes(s, &[])
    }
    pub fn start_strokes(&mut self, s: &Session, strokes: &[Vec<PenSample>]) -> Result<MatteJob, String> {
        self.invalidate();
        match &self.recipe {
            Recipe::Stroke(..) | Recipe::Retouch(..) if !(1..=64).contains(&strokes.len()) || strokes.iter().any(|v| !(1..=256).contains(&v.len())) => {
                return Err("Draw 1–64 strokes of 1–256 samples each.".into());
            }
            Recipe::Finish(_) | Recipe::Curves(..) | Recipe::Match(..) | Recipe::Filter(_) | Recipe::Matte(..) | Recipe::Pattern(..) if !strokes.is_empty() => {
                return Err("This tool does not take strokes.".into());
            }
            _ => {}
        }
        let scope = Scope::read(s, &self.recipe)?;
        let ticket = self.grant.begin(&s.plugin_review, &scope)?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        let layer = doc.layer(scope.target.layer).ok_or("Layer removed.")?;
        let (pixels, display, mask, selection) = if matches!(self.recipe, Recipe::Pattern(..)) {
            (None, s.color().canvas_display(doc).map_err(|e| e.to_string())?.transform.clone(), None, None)
        } else if matches!(self.recipe, Recipe::Curves(_, Some(_))) {
            (None, retouch::display(s)?, None, None)
        } else if matches!(self.recipe, Recipe::Finish(_) | Recipe::Curves(..) | Recipe::Match(..) | Recipe::Filter(_)) {
            let bounds = scope.target.bounds;
            let selection = doc.selection.as_ref().ok_or("Missing selection.")?.snapshot_tiles(bounds);
            if matches!(self.recipe, Recipe::Filter(_) | Recipe::Finish(_)) {
                (Some(layer.surface().ok_or("Missing pixels.")?.snapshot_tiles(bounds)), retouch::display(s)?, None, Some(selection))
            } else {
                (None, retouch::display(s)?, None, Some(selection))
            }
        } else if let Recipe::Matte(m, Some(_)) = &self.recipe {
            // A new plane has no previous coverage. Snapshot only the recipe inputs.
            let pixels = layer.surface().filter(|_| matches!(m.source, Source::Alpha | Source::Luminance)).cloned();
            let mask = layer.mask.as_ref().filter(|_| m.source == Source::ExistingMask).map(|m| m.surface.clone());
            let selection = doc.selection.as_ref().filter(|_| m.source == Source::Selection || m.limit_to_selection).cloned();
            (pixels, None, mask, selection)
        } else {
            let pixels = layer.surface().ok_or("Missing pixels.")?;
            let (pixels, display) =
                if let Recipe::Retouch(_, area) = self.recipe { (pixels.snapshot_tiles(area), retouch::display(s)?) } else { (pixels.clone(), None) };
            (Some(pixels), display, layer.mask.as_ref().map(|m| m.surface.clone()), doc.selection.clone())
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.pending = Some(stop.clone());
        Ok(MatteJob { controls: self.controls.clone(), scope, strokes: strokes.to_vec(), pixels, display, mask, selection, stop, ticket })
    }
    pub fn accept(&mut self, s: &Session, mut result: MatteResult) -> Result<([usize; 2], Vec<u8>), String> {
        self.check(s)?;
        if result.ticket.is_cancelled() || self.pending.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &result.stop)) || result.stop.load(Ordering::Acquire) {
            return Err("Discarded tool preview.".into());
        }
        self.pending = None;
        if let Recipe::Pattern(_, _, Some(replacement)) = &self.recipe {
            replacement.check_update()?;
        }
        let image = (result.size, std::mem::take(&mut result.rgba));
        self.proposal = Some(result);
        Ok(image)
    }
    pub fn apply(self, s: &mut Session) -> crate::Result<serde_json::Value> {
        if self.proposal.is_none() {
            return Err(super::refuse("Preview first."));
        }
        s.matte_apply = Some(Box::new(self));
        let result = s.execute(super::ID, json!({}));
        s.matte_apply = None;
        result
    }
    pub(super) fn commit(self, s: &mut Session) -> crate::Result<serde_json::Value> {
        let result = self.proposal.ok_or_else(|| super::refuse("Preview first."))?;
        let scope = Scope::read(s, &self.recipe).map_err(super::refuse)?;
        let id = scope.target.layer;
        let load = self.recipe.load();
        match result.output {
            Output::Layers(layers, _) => {
                let bounds = scope.target.bounds;
                let doc = &s.active().ok_or(crate::EngineError::NoDocument)?.doc;
                let saved = if let Recipe::Curves(_, Some(plan)) = &self.recipe {
                    let mask = layers.first().and_then(|layer| layer.mask.as_ref()).ok_or_else(|| super::refuse("Missing channel coverage."))?;
                    Some(plan.saved(&mask.surface))
                } else {
                    doc.selection.as_ref().ok_or_else(|| super::refuse("Missing selection."))?.region_health(bounds).map_err(super::refuse)?;
                    None
                };
                if scope.composite.is_some() {
                    doc.scratch_health().map_err(super::refuse)?;
                }
                for layer in &layers {
                    if let Some(pixels) = layer.surface() {
                        super::plain_rgb(doc.layer(id).ok_or(crate::EngineError::NoLayer(id))?)?.region_health(bounds).map_err(super::refuse)?;
                        pixels.region_health(bounds).map_err(super::refuse)?;
                    }
                    if let Some(mask) = &layer.mask {
                        mask.surface.region_health(bounds).map_err(super::refuse)?;
                    }
                }
                let name = layers.first().ok_or_else(|| super::refuse("Missing layer."))?.name.clone();
                self.grant.finish(&s.plugin_review, &scope, &result.ticket).map_err(super::refuse)?;
                s.edit(&name, move |doc, active| {
                    let ordered: Vec<_> = layers.iter().map(|l| l.id.0).collect();
                    let output = native::insert(doc, id, layers);
                    *active = Some(output);
                    let mut response = json!({"layer":output.0,"source":id.0});
                    if let Some(channel) = saved {
                        response["channel"] = json!(doc.channels.len());
                        response["name"] = json!(&channel.name);
                        doc.channels.push(channel);
                    }
                    if ordered.len() > 1 {
                        response["layers"] = json!(ordered);
                    }
                    Ok(response)
                })
            }
            Output::Pattern(material) => {
                material.check(scope.target.bounds).map_err(super::refuse)?;
                self.grant.finish(&s.plugin_review, &scope, &result.ticket).map_err(super::refuse)?;
                material.apply(s, &scope)
            }
            Output::Correction { correction, surface, area } => {
                let doc = &s.active().ok_or(crate::EngineError::NoDocument)?.doc;
                doc.selection.as_ref().ok_or_else(|| super::refuse("Missing selection."))?.region_health(area).map_err(super::refuse)?;
                super::plain_rgb(doc.layer(id).ok_or(crate::EngineError::NoLayer(id))?)?.region_health(area).map_err(super::refuse)?;
                correction.region_health(area).map_err(super::refuse)?;
                surface.region_health(area).map_err(super::refuse)?;
                self.grant.finish(&s.plugin_review, &scope, &result.ticket).map_err(super::refuse)?;
                s.edit("Tone and texture", move |doc, active| {
                    let mut layer = photocraft_doc::Layer::new("Tone and texture", photocraft_doc::LayerContent::Raster(correction));
                    layer.clipped = true;
                    layer.mask = Some(LayerMask { surface, ..LayerMask::hide_all() });
                    let output = doc.insert_above(Some(id), layer);
                    *active = Some(output);
                    Ok(json!({"layer":output.0,"source":id.0}))
                })
            }
            Output::Channel(channel) => {
                channel.surface.region_health(scope.target.bounds).map_err(super::refuse)?;
                self.grant.finish(&s.plugin_review, &scope, &result.ticket).map_err(super::refuse)?;
                s.edit("New Alpha Channel", move |doc, _| {
                    let index = doc.channels.len();
                    doc.channels.push(channel);
                    Ok(json!({"applied":true,"channel":index,"name":doc.channels[index].name}))
                })
            }
            Output::Coverage { surface, nonempty } => {
                self.grant.finish(&s.plugin_review, &scope, &result.ticket).map_err(super::refuse)?;
                s.edit(if load { "Load Selection" } else { "Edit Layer Mask" }, move |doc, _| {
                    if load {
                        doc.selection = nonempty.then_some(surface);
                    } else {
                        crate::extra_cmds::background_to_layer_for_mask(doc, id);
                        let layer = doc.layer_mut(id).ok_or(crate::EngineError::NoLayer(id))?;
                        layer.mask.get_or_insert_with(LayerMask::hide_all).surface = surface;
                    }
                    Ok(())
                })?;
                Ok(json!({"applied":true}))
            }
        }
    }
}

pub struct StrokeGuide {
    pub origin: [f32; 2],
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
    pub extent: [f32; 2],
    pub pressure: bool,
    pub tilt: bool,
}

pub struct MatteJob {
    controls: Option<PaintControls>,
    display: Option<Arc<craft_cms::Transform>>,
    scope: Scope,
    strokes: Vec<Vec<PenSample>>,
    pixels: Option<Surface>,
    mask: Option<Surface>,
    selection: Option<Surface>,
    stop: Arc<AtomicBool>,
    ticket: Ticket,
}

enum Output {
    Layers(Vec<photocraft_doc::Layer>, Option<String>),
    Pattern(Box<pattern::Material>),
    Correction { correction: Surface, surface: Surface, area: Rect },
    Channel(photocraft_doc::AlphaChannel),
    Coverage { surface: Surface, nonempty: bool },
}
pub struct PaintComparison {
    pub before: Vec<u8>,
    pub coverage: Option<Vec<u8>>,
}

pub struct MatteResult {
    comparison: Option<PaintComparison>,
    output: Output,
    size: [usize; 2],
    rgba: Vec<u8>,
    stop: Arc<AtomicBool>,
    ticket: Ticket,
}

impl MatteJob {
    fn configure_brush(&self, brush: &mut BrushSpec) -> Result<(), String> {
        let controls = self.controls.as_ref().ok_or("Missing brush controls.")?;
        brush.radius = controls.radius;
        brush.hardness = controls.hardness;
        brush.flow = controls.flow;
        Ok(())
    }

    pub fn render(self, interrupt: &AtomicBool) -> Result<MatteResult, String> {
        let cancelled = || interrupt.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) || self.ticket.is_cancelled();
        let load = self.scope.recipe.load();
        let bounds = self.scope.target.bounds;
        let (w, h) = (bounds.width() as usize, bounds.height() as usize);
        let coverage = match &self.scope.recipe {
            Recipe::Finish(_) | Recipe::Curves(..) | Recipe::Match(..) | Recipe::Filter(_) => {
                let (layers, size, rgba, proposal) = native::render(&self, cancelled)?;
                return Ok(MatteResult { comparison: None, output: Output::Layers(layers, proposal), size, rgba, stop: self.stop, ticket: self.ticket });
            }
            Recipe::Pattern(p, period, saved) => {
                if let Some(saved) = saved {
                    if cancelled() {
                        return Err("Pattern preview cancelled.".into());
                    }
                    saved.check_update()?;
                    saved.original.verify(&self.scope, &cancelled)?;
                }
                let (material, size, rgba) = pattern::render(p, *period, &self.scope, self.display.as_deref(), cancelled)?;
                let (size, rgba, comparison) = if let Some(replacement) = saved
                    && replacement.update.is_some()
                {
                    let source = self.scope.composite.as_ref().and_then(|c| c.0.upgrade()).ok_or("Document changed.")?;
                    let composite =
                        |doc: &photocraft_doc::Document| native::pattern_composite(doc, bounds, self.scope.profile, self.display.as_deref(), &cancelled);
                    let (_, before) = composite(&source)?;
                    let mut staged = (*source).clone();
                    material.replace(&mut staged, self.scope.target.layer, replacement.original.first)?;
                    let (size, after) = composite(&staged)?;
                    (size, after, Some(PaintComparison { before, coverage: None }))
                } else {
                    (size, rgba, None)
                };
                return Ok(MatteResult { comparison, output: Output::Pattern(Box::new(material)), size, rgba, stop: self.stop, ticket: self.ticket });
            }
            Recipe::Retouch(settings, area) => {
                let controls = self.controls.as_ref().ok_or("Missing brush controls.")?;
                let staged = retouch::render(&self, controls.retouch.as_ref().unwrap_or(settings), *area, cancelled)?;
                return Ok(MatteResult {
                    comparison: Some(staged.comparison),
                    output: Output::Correction { correction: staged.pixels, surface: staged.mask, area: *area },
                    size: staged.size,
                    rgba: staged.rgba,
                    stop: self.stop,
                    ticket: self.ticket,
                });
            }
            Recipe::Matte(..) => None,
            Recipe::Stroke(b, style) => {
                let error = |e| format!("Brush replay failed: {e:?}");
                let mut brush = b.clone();
                self.configure_brush(&mut brush)?;
                let file = PackFile::new("Stroke", vec![brush]).map_err(error)?;
                let mut host = vec!["mask.paint"];
                if self.strokes.iter().flatten().all(|p| p.pressure.is_some()) {
                    host.push("input.pressure");
                }
                let pack = file.bind(&host).map_err(error)?;
                let brush = pack.brush(&b.name).map_err(error)?;
                let mask = style.coverage_until(brush, w, h, &self.strokes, [0., 0.], cancelled).map_err(error)?;
                Some(mask)
            }
        };
        let step = w.max(h).div_ceil(384);
        let size = [w.div_ceil(step), h.div_ceil(step)];
        let mut sums = vec![0.0_f64; size[0] * size[1]];
        let mut prior = coverage.as_ref().map(|_| vec![0.0_f64; sums.len()]);
        let channel = self.scope.recipe.channel().map(|dest| dest.blank(self.scope.target.format.sample));
        let mut surface = if let Some(ch) = &channel {
            ch.surface.clone()
        } else if load {
            Surface::new(PixelFormat::GRAY8)
        } else {
            self.mask.clone().unwrap_or_else(|| Surface::new(PixelFormat::GRAY8.with_sample(self.scope.target.format.sample)))
        };
        let mut nonempty = false;
        // Even a zero-filled channel adds a named document object.
        let mut changed = channel.is_some() || (coverage.is_none() && !load && self.mask.is_none());
        let scratch = spill::read_error_generation();
        let rows = Matte::MAX_SPAN / w;
        let (read_pixels, read_selection, read_mask) = match &self.scope.recipe {
            Recipe::Finish(_) | Recipe::Curves(..) | Recipe::Match(..) | Recipe::Filter(_) | Recipe::Pattern(..) => {
                return Err("Unexpected layer in coverage pass.".into());
            }
            Recipe::Stroke(..) | Recipe::Retouch(..) => (false, true, true),
            Recipe::Matte(m, _) => (
                matches!(m.source, Source::Alpha | Source::Luminance),
                load || m.source == Source::Selection || m.limit_to_selection,
                (!load && channel.is_none()) || m.source == Source::ExistingMask,
            ),
        };
        let mut pixels = Vec::new();
        let mut out = Vec::new();
        for first in (0..h).step_by(rows) {
            if cancelled() {
                return Err("Mask preview cancelled.".into());
            }
            let end = (first + rows).min(h);
            let band = Rect::new(0, first as i32, w as i32, end as i32);
            let n = (end - first) * w;
            if read_pixels {
                pixels.resize(n, [0.; 4]);
                self.pixels.as_ref().ok_or("Missing pixels.")?.read_rgba_into(band, &mut pixels);
            }
            let read = |plane: &Surface| plane.try_read_region(band).map_err(|e| e.to_string());
            let selection = self.selection.as_ref().filter(|_| read_selection).map(read).transpose()?;
            let mask = self.mask.as_ref().filter(|_| read_mask).map(read).transpose()?;
            out.resize(n, 0.);
            if let Recipe::Matte(recipe, _) = &self.scope.recipe {
                recipe.process(
                    Span { profile: self.scope.profile, rgba: &pixels, mask: mask.as_deref(), selection: selection.as_deref() },
                    &mut out,
                    cancelled,
                )?;
            } else {
                let selection = selection.as_ref().ok_or("Missing selection.")?;
                let stamps = coverage.as_ref().ok_or("Missing brush coverage.")?.data();
                for (i, value) in out.iter_mut().enumerate() {
                    let old = mask.as_ref().map_or(0., |m| m[i]);
                    if !(0.0..=1.0).contains(&old) {
                        return Err("The existing mask has invalid coverage.".into());
                    }
                    let amount = f32::from(stamps[first * w + i]) / 255. * selection[i];
                    *value = if amount == 0. { old } else { old + (1. - old) * amount };
                }
            }
            if let Some(ch) = &channel {
                for value in &mut out {
                    *value = ch.selection_strength(*value);
                }
            }
            surface.try_write_region(band, &out).map_err(|_| "Cannot stage coverage.")?;
            // Inspect the actual quantized edit, including the empty-selection convention.
            let stored = read(&surface)?;
            let old = if load { selection } else { mask };
            nonempty |= stored.iter().any(|&v| v != 0.);
            changed |= old.as_ref().map_or(nonempty, |v| v != &stored);
            for (dy, row) in stored.chunks_exact(w).enumerate() {
                let offset = (first + dy) / step * size[0];
                if let (Some(prior), Some(old)) = (&mut prior, &old) {
                    for (x, block) in old[dy * w..(dy + 1) * w].chunks(step).enumerate() {
                        prior[offset + x] += block.iter().copied().map(f64::from).sum::<f64>();
                    }
                }
                for (x, block) in row.chunks(step).enumerate() {
                    sums[offset + x] += block.iter().copied().map(f64::from).sum::<f64>();
                }
            }
            spill::check_since(scratch)?;
        }
        if cancelled() {
            return Err("Mask preview cancelled.".into());
        }
        if !changed {
            return Err("No change to coverage.".into());
        }
        let mut cursor = surface.prune_cursor();
        while !surface.prune_batch(&mut cursor, 8) {
            if cancelled() {
                return Err("Mask preview cancelled.".into());
            }
        }
        spill::check_since(scratch)?;
        let mut rgba = Vec::with_capacity(sums.len() * 4);
        let mut comparison = prior.as_ref().map(|_| PaintComparison { before: Vec::with_capacity(sums.len() * 4), coverage: None });
        for (y, row) in sums.chunks_exact(size[0]).enumerate() {
            if cancelled() {
                return Err("Mask preview cancelled.".into());
            }
            for (x, sum) in row.iter().enumerate() {
                let count = (w - x * step).min(step) * (h - y * step).min(step);
                if let (Some(prior), Some(pair)) = (&prior, &mut comparison) {
                    let v = (prior[y * size[0] + x] * 255. / count as f64).round() as u8;
                    pair.before.extend_from_slice(&[v, v, v, 255]);
                }
                let byte = (sum * 255. / count as f64).round() as u8;
                rgba.extend_from_slice(&[byte, byte, byte, 255]);
            }
        }
        let output = if let Some(mut channel) = channel {
            channel.surface = surface;
            Output::Channel(channel)
        } else {
            Output::Coverage { surface, nonempty }
        };
        Ok(MatteResult { comparison, output, size, rgba, stop: self.stop, ticket: self.ticket })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_review::tool::Tool;

    #[test]
    fn channel_preview_matches_saved_gray_and_loads_the_same_strength_at_both_polarities() {
        use craft_cms::Builtin;
        use photocraft_doc::ColorIndicates::{MaskedAreas, SelectedAreas};
        for (depth, profile, expected) in [(8, Builtin::Srgb, 0.2126), (16, Builtin::DisplayP3, 0.22897), (32, Builtin::LinearSrgb, 0.2126)] {
            for indicates in [MaskedAreas, SelectedAreas] {
                let mut s = image(depth, profile);
                let original = crate::active_layer_of(&s).unwrap().clone();
                let mut review = import(&mut s, Matte { operation: Operation::CreateChannel, ..Default::default() });
                let dest = review.channel_mut().unwrap();
                dest.name = "Highlights".into();
                dest.indicates = indicates;
                assert!(review.destination().contains("Highlights"));
                assert!(!s.plugin_review_status().unwrap().enabled);
                let before = s.active().unwrap().history.past_len();
                let mut enabled = review.enable(&s).unwrap();
                let bytes = preview(&s, &mut enabled);
                assert!(s.active().unwrap().doc.channels.is_empty());
                assert_eq!(s.active().unwrap().history.past_len(), before);
                enabled.apply(&mut s).unwrap();
                s.clear_plugin_review();
                let state = s.active().unwrap();
                assert_eq!(state.history.past_len(), before + 1);
                assert_eq!(state.doc.channels.len(), 1);
                assert_eq!(state.doc.layer(original.id).unwrap().surface(), original.surface());
                assert!(state.doc.layer(original.id).unwrap().mask.is_none() && state.doc.selection.is_none());
                let data = photocraft_format::save_to_bytes(&state.doc, &Default::default()).unwrap();
                let reopened = photocraft_format::load_from_bytes(&data).unwrap();
                assert_eq!(reopened.channels, state.doc.channels);
                let channel = &reopened.channels[0];
                assert_eq!(channel.name, "Highlights");
                assert_eq!(channel.indicates, indicates);
                assert_eq!(channel.surface.format().sample, state.doc.depth);
                let gray = channel.surface.sample_channel(0, 0, 0);
                assert_eq!(bytes[0], (gray * 255.).round() as u8);
                assert!((channel.selection_strength(gray) - expected).abs() < if depth == 8 { 0.0021 } else { 0.00003 });
                s.execute("edit.undo", json!({})).unwrap();
                assert!(s.active().unwrap().doc.channels.is_empty());
                s.execute("edit.redo", json!({})).unwrap();
                assert_eq!(s.active().unwrap().doc.channels, reopened.channels);
                s.execute("select.loadSelection", json!({"channel":"Highlights"})).unwrap();
                let loaded = s.active().unwrap().doc.selection.as_ref().unwrap();
                assert!((loaded.sample_channel(0, 0, 0) - expected).abs() < 0.003);
            }
        }
    }

    #[test]
    fn new_channel_reads_only_its_inputs_and_limits_against_zero() {
        let mut s = planes();
        let mask_before = mask(&s).clone();
        let selection = s.active().unwrap().doc.selection.clone();
        let recipe = Matte { operation: Operation::CreateChannel, source: Source::ExistingMask, limit_to_selection: true, ..Default::default() };
        let mut enabled = import(&mut s, recipe).enable(&s).unwrap();
        let job = enabled.start(&s).unwrap();
        assert!(job.pixels.is_none() && job.mask.is_some() && job.selection.is_some());
        let result = job.render(&AtomicBool::new(false)).unwrap();
        enabled.accept(&s, result).unwrap();
        enabled.apply(&mut s).unwrap();
        let doc = &s.active().unwrap().doc;
        assert_eq!(doc.selection, selection);
        assert_eq!(mask(&s), &mask_before);
        let saved = doc.channels.clone();
        for (x, expected) in [(0, 0.6 * 0.4), (1, 0.2 * 0.8)] {
            assert!((saved[0].surface.sample_channel(x, 0, 0) - expected).abs() < 0.003);
        }
        let mut enabled = import(&mut s, Matte { source: Source::Alpha, invert: true, limit_to_selection: false, ..recipe }).enable(&s).unwrap();
        let job = enabled.start(&s).unwrap();
        assert!(job.pixels.is_some() && job.mask.is_none() && job.selection.is_none());
        let result = job.render(&AtomicBool::new(false)).unwrap();
        enabled.accept(&s, result).unwrap();
        enabled.apply(&mut s).unwrap();
        let doc = &s.active().unwrap().doc;
        assert_eq!(doc.channels.len(), 2);
        assert_eq!(doc.channels[0], saved[0]);
        assert_ne!(doc.channels[0].name, doc.channels[1].name);
        assert_eq!(doc.channels[1].surface.sample_channel(0, 0, 0), 0.);
        assert_eq!(doc.selection, selection);
        assert_eq!(mask(&s), &mask_before);
    }

    #[test]
    fn channel_names_and_consent_are_checked_before_read_and_again_before_apply() {
        let mut s = planes();
        for operation in [Operation::ReplaceMask, Operation::LoadSelection] {
            assert!(import(&mut s, Matte { operation, ..Default::default() }).channel_mut().is_none());
        }
        let recipe = Matte { operation: Operation::CreateChannel, ..Default::default() };
        let mut review = import(&mut s, recipe);
        for invalid in ["", " ", "Line\nBreak", "RGB", "Red", "Quick Mask", "targeted", &"x".repeat(65)] {
            review.channel_mut().unwrap().name = invalid.into();
            assert!(review.enable(&s).is_err());
            assert!(!s.plugin_review_status().unwrap().enabled);
        }
        review.channel_mut().unwrap().name = "Edges".into();
        let mut enabled = review.enable(&s).unwrap();
        assert!(enabled.start(&s).unwrap().render(&AtomicBool::new(true)).is_err());
        preview(&s, &mut enabled);
        s.edit("Other channel", |doc, _| {
            doc.channels.push(photocraft_doc::AlphaChannel::new("EDGES", Surface::new(PixelFormat::GRAY8)));
            Ok(())
        })
        .unwrap();
        let before = s.active().unwrap().history.past_len();
        assert!(enabled.apply(&mut s).is_err());
        let mut fresh = import(&mut s, recipe);
        fresh.channel_mut().unwrap().name = "Edges".into();
        assert!(fresh.enable(&s).is_err());
        assert_eq!(s.active().unwrap().history.past_len(), before);
        assert_eq!(s.active().unwrap().doc.channels.len(), 1);
    }

    fn image(depth: u32, profile: craft_cms::Builtin) -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":2,"height":1,"depth":depth,"mode":"rgb"})).unwrap();
        s.edit("Red and gray", |doc, active| {
            doc.icc_profile = Some(profile.profile().to_bytes());
            let surface = doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap();
            for (x, pixel) in [(0, [1., 0., 0., 1.]), (1, [0.5, 0.5, 0.5, 1.])] {
                surface.fill_rect(Rect::new(x, 0, x + 1, 1), &photocraft_raster::from_rgba(&surface.format(), pixel));
            }
            Ok(())
        })
        .unwrap();
        s
    }

    fn package(recipe: Matte) -> Vec<u8> {
        let tool = Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.luminosity".into(),
            version: [1, 0, 0],
            title: "Luminosity".into(),
            command: Command::Matte(recipe),
        };
        tool.pack().unwrap()
    }

    fn import(s: &mut Session, recipe: Matte) -> MatteReview {
        s.import_plugin_for_review(&package(recipe)).unwrap();
        s.review_matte().unwrap().unwrap()
    }

    fn preview(s: &Session, enabled: &mut EnabledMatte) -> Vec<u8> {
        let result = enabled.start(s).unwrap().render(&AtomicBool::new(false)).unwrap();
        enabled.accept(s, result).unwrap().1
    }

    fn mask(s: &Session) -> &LayerMask {
        crate::active_layer_of(s).unwrap().mask.as_ref().unwrap()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn picker_and_library_share_review_but_never_reuse_consent() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("coverage.craftplugin");
        std::fs::write(&path, package(Matte::default())).unwrap();
        let catalog = super::super::library::Catalog::scan(folder.path(), || false).unwrap();
        let mut s = image(8, craft_cms::Builtin::Srgb);
        assert!(s.import_package_file(&path).unwrap().is_none());
        let mut first = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        preview(&s, &mut first);
        assert!(s.import_package_entry(&catalog.entries[0]).unwrap().is_none());
        assert!(first.apply(&mut s).is_err());
        assert!(!s.plugin_review_status().unwrap().enabled);
        let mut second = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        preview(&s, &mut second);
        std::fs::write(&path, package(Matte { invert: true, ..Default::default() })).unwrap();
        assert!(s.import_package_entry(&catalog.entries[0]).is_err());
        assert!(second.apply(&mut s).is_err());
        assert!(crate::active_layer_of(&s).unwrap().mask.is_none());
    }

    #[test]
    fn profile_specific_luminance_is_staged_once_and_saved_at_native_depth() {
        use craft_cms::Builtin;
        for (depth, profile, red, gray) in [(8, Builtin::Srgb, 0.2126, 0.216), (16, Builtin::DisplayP3, 0.22897, 0.214), (32, Builtin::LinearSrgb, 0.2126, 0.5)]
        {
            let mut s = image(depth, profile);
            let id = crate::active_layer_of(&s).unwrap().id;
            let review = import(&mut s, Matte::default());
            assert!(s.execute(super::super::ID, json!({})).is_err());
            let mut enabled = review.enable(&s).unwrap();
            let before = s.active().unwrap().history.past_len();
            let bytes = preview(&s, &mut enabled);
            assert!(crate::active_layer_of(&s).unwrap().mask.is_none());
            assert_eq!(before, s.active().unwrap().history.past_len());
            enabled.apply(&mut s).unwrap();
            s.clear_plugin_review();
            assert_eq!(before + 1, s.active().unwrap().history.past_len());
            let plane = &mask(&s).surface;
            assert_eq!(plane.format().sample, s.active().unwrap().doc.depth);
            assert!((plane.sample_channel(0, 0, 0) - red).abs() < 0.003);
            assert!((plane.sample_channel(1, 0, 0) - gray).abs() < 0.003);
            assert_eq!(bytes[0], (plane.sample_channel(0, 0, 0) * 255.).round() as u8);
            s.execute("edit.undo", json!({})).unwrap();
            assert!(crate::active_layer_of(&s).unwrap().mask.is_none());
            s.execute("edit.redo", json!({})).unwrap();
            let data = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
            let reopened = photocraft_format::load_from_bytes(&data).unwrap();
            assert_eq!(reopened.layer(id).unwrap().mask.as_ref().unwrap(), mask(&s));
        }
    }

    fn planes() -> Session {
        let mut s = image(8, craft_cms::Builtin::Srgb);
        s.edit("Coverage", |doc, active| {
            crate::extra_cmds::background_to_layer_for_mask(doc, active.unwrap());
            let mut m = LayerMask::reveal_all();
            m.enabled = false;
            m.linked = false;
            m.density = 0.4;
            m.feather = 2.;
            m.surface.write_region(doc.bounds(), &[0.6, 0.2]);
            let mut selection = Surface::new(PixelFormat::GRAY8);
            selection.write_region(doc.bounds(), &[0.4, 0.8]);
            doc.selection = Some(selection);
            doc.layer_mut(active.unwrap()).unwrap().mask = Some(m);
            Ok(())
        })
        .unwrap();
        s
    }

    #[test]
    fn combinations_preserve_mask_properties_sparse_default_and_selection() {
        for (operation, want) in [
            (Operation::ReplaceMask, [0.4, 0.8]),
            (Operation::AddMask, [0.6, 0.8]),
            (Operation::SubtractMask, [0.2, 0.]),
            (Operation::IntersectMask, [0.4, 0.2]),
        ] {
            let mut s = planes();
            let old = s.active().unwrap().doc.selection.clone();
            let mut enabled = import(&mut s, Matte { source: Source::Selection, operation, ..Default::default() }).enable(&s).unwrap();
            preview(&s, &mut enabled);
            enabled.apply(&mut s).unwrap();
            assert_eq!(s.active().unwrap().doc.selection, old);
            let m = mask(&s);
            assert!(!m.enabled && !m.linked && m.density == 0.4 && m.feather == 2.);
            assert_eq!(m.surface.sample_channel(-1, 0, 0), 1.);
            for (i, v) in want.into_iter().enumerate() {
                assert!((m.surface.sample_channel(i as i32, 0, 0) - v).abs() < 0.003);
            }
        }
    }

    #[test]
    fn load_uses_raw_mask_and_can_clear_a_selection() {
        let mut s = planes();
        let original = mask(&s).clone();
        let old = s.active().unwrap().doc.selection.clone();
        let recipe = Matte { source: Source::ExistingMask, operation: Operation::LoadSelection, ..Default::default() };
        let mut enabled = import(&mut s, recipe).enable(&s).unwrap();
        preview(&s, &mut enabled);
        enabled.apply(&mut s).unwrap();
        assert_eq!(mask(&s), &original);
        let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
        let reopened = photocraft_format::load_from_bytes(&bytes).unwrap();
        assert_eq!(
            reopened.selection.as_ref().unwrap().try_read_region(reopened.bounds()).unwrap(),
            original.surface.try_read_region(reopened.bounds()).unwrap()
        );
        let mut clear = import(&mut s, Matte { range: Some([1., 1.]), ..recipe }).enable(&s).unwrap();
        preview(&s, &mut clear);
        clear.apply(&mut s).unwrap();
        assert!(s.active().unwrap().doc.selection.is_none());
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.active().unwrap().doc.selection.is_some());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.selection, old);
    }

    #[test]
    fn selection_limits_the_edit_and_a_changed_mask_cannot_be_overwritten() {
        let mut s = planes();
        let recipe = Matte { source: Source::Alpha, limit_to_selection: true, ..Default::default() };
        let mut enabled = import(&mut s, recipe).enable(&s).unwrap();
        let image = preview(&s, &mut enabled);
        // 60% original coverage moved 40% of the way toward opaque.
        assert!((f32::from(image[0]) / 255. - 0.76).abs() < 0.003);
        s.edit("Edit mask", |doc, active| {
            doc.layer_mut(active.unwrap()).unwrap().mask.as_mut().unwrap().surface.fill_rect(Rect::new(0, 0, 1, 1), &[0.]);
            Ok(())
        })
        .unwrap();
        let history = s.active().unwrap().history.past_len();
        assert!(enabled.apply(&mut s).is_err());
        assert_eq!(history, s.active().unwrap().history.past_len());
        assert_eq!(mask(&s).surface.sample_channel(0, 0, 0), 0.);
    }

    #[test]
    fn interrupted_superseded_and_stale_work_never_commits() {
        let mut s = planes();
        let mut enabled = import(&mut s, Matte::default()).enable(&s).unwrap();
        let before = s.active().unwrap().history.past_len();
        let old = enabled.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        let retry = enabled.start(&s).unwrap();
        assert!(enabled.accept(&s, old).is_err());
        assert!(retry.render(&AtomicBool::new(true)).is_err());
        let pending = enabled.start(&s).unwrap();
        enabled.invalidate();
        assert!(pending.render(&AtomicBool::new(false)).is_err());
        preview(&s, &mut enabled);
        assert!(s.import_plugin_for_review(b"invalid").is_err());
        assert!(enabled.apply(&mut s).is_err());
        assert_eq!(before, s.active().unwrap().history.past_len());
        let mut enabled = import(&mut s, Matte::default()).enable(&s).unwrap();
        let result = enabled.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        s.edit("Clear selection", |doc, _| {
            doc.selection = None;
            Ok(())
        })
        .unwrap();
        assert!(enabled.accept(&s, result).is_err());
        assert!(enabled.apply(&mut s).is_err());
        assert_eq!(before + 1, s.active().unwrap().history.past_len());
    }

    fn stroke_package() -> Vec<u8> {
        let mut brush = BrushSpec::round("Round", 3.);
        brush.pressure_flow = 1.;
        let style = StrokeStyle { tilt_flow: 0.5, scatter: 0.05, seed: 71, ..Default::default() };
        Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.stroke".into(),
            version: [1, 0, 0],
            title: "Round".into(),
            command: Command::Stroke { brush, style },
        }
        .pack()
        .unwrap()
    }

    fn pen() -> PenSample {
        PenSample { x: 0.5, y: 0.5, pressure: Some(0.5), tilt: Some([1., 0.]) }
    }

    fn replay(s: &Session, tool: &mut EnabledMatte, point: PenSample) -> Result<Vec<u8>, String> {
        let result = tool.start_strokes(s, &[vec![point]])?.render(&AtomicBool::new(false))?;
        Ok(tool.accept(s, result)?.1)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stroke_picker_and_library_bind_selection_and_save_one_native_edit() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("brush.craftplugin");
        std::fs::write(&path, stroke_package()).unwrap();
        let catalog = super::super::library::Catalog::scan(folder.path(), || false).unwrap();
        let mut s = image(16, craft_cms::Builtin::Srgb);
        assert!(s.import_package_file(&path).unwrap().is_none());
        assert!(s.review_matte().is_err());
        s.edit("Select", |doc, _| {
            let mut selection = Surface::new(PixelFormat::GRAY8);
            selection.write_region(doc.bounds(), &[0.4, 0.]);
            doc.selection = Some(selection);
            Ok(())
        })
        .unwrap();
        let id = crate::active_layer_of(&s).unwrap().id;
        let selection = s.active().unwrap().doc.selection.clone();
        let before = s.active().unwrap().history.past_len();
        assert!(s.execute(super::super::ID, json!({})).is_err());
        let mut first = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let pixels = replay(&s, &mut first, pen()).unwrap();
        assert!(s.import_package_entry(&catalog.entries[0]).unwrap().is_none());
        assert!(first.apply(&mut s).is_err());
        assert!(!s.plugin_review_status().unwrap().enabled);
        let mut tool = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let guide = tool.stroke_guide(&s).unwrap().unwrap();
        assert!(guide.pressure && guide.tilt);
        assert_eq!([guide.rgba[0], guide.rgba[4]], [102, 0]);
        assert_eq!(pixels, replay(&s, &mut tool, pen()).unwrap());
        assert_eq!([pixels[0], pixels[4]], [26, 0]);
        let original = tool.take_comparison().unwrap();
        assert_eq!(&original.before[..4], &[0, 0, 0, 255]);
        let defaults = tool.paint_controls().unwrap();
        let mut softer = defaults.clone();
        softer.flow *= 0.5;
        tool.set_paint_controls(softer).unwrap();
        let reduced = replay(&s, &mut tool, pen()).unwrap();
        assert!(reduced[0] < pixels[0]);
        assert_eq!(reduced[4], 0);
        tool.set_paint_controls(defaults).unwrap();
        assert_eq!(replay(&s, &mut tool, pen()).unwrap(), pixels);
        assert!(crate::active_layer_of(&s).unwrap().mask.is_none());
        tool.apply(&mut s).unwrap();
        assert_eq!(s.active().unwrap().history.past_len(), before + 1);
        assert_eq!(s.active().unwrap().doc.selection, selection);
        assert_eq!(mask(&s).surface.format().sample, s.active().unwrap().doc.depth);
        assert!((mask(&s).surface.sample_channel(0, 0, 0) - 64. / 255. * 0.4).abs() < 0.00002);
        assert_eq!(mask(&s).surface.sample_channel(1, 0, 0), 0.);
        let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
        let reopened = photocraft_format::load_from_bytes(&bytes).unwrap();
        assert_eq!(reopened.layer(id).unwrap().mask.as_ref().unwrap(), mask(&s));
        s.execute("edit.undo", json!({})).unwrap();
        assert!(crate::active_layer_of(&s).unwrap().mask.is_none());
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(reopened.layer(id).unwrap().mask.as_ref().unwrap(), mask(&s));
    }

    #[cfg(unix)]
    #[test]
    fn changing_the_destination_folder_expires_stroke_write_confirmation() {
        let root = tempfile::tempdir().unwrap();
        let picked = root.path().join("picked");
        std::fs::create_dir(&picked).unwrap();
        let file = picked.join("lines.pcstrokes");
        let mut s = planes();
        s.import_plugin_for_review(&stroke_package()).unwrap();
        let review = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let destination = craft_plugin_review::output::Destination::capture(&file).unwrap();
        std::fs::rename(&picked, root.path().join("old")).unwrap();
        std::fs::create_dir(&picked).unwrap();
        assert!(review.save_strokes_to(&s, &destination, &[vec![pen()]]).is_err());
        assert!(!file.exists());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn replacing_a_valid_stroke_file_after_picking_requires_a_new_decision() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("drawing.pcstrokes");
        let mut s = planes();
        let history = s.active().unwrap().history.past_len();
        s.import_plugin_for_review(&stroke_package()).unwrap();
        let review = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        review.save_strokes(&s, &path, &[vec![pen()]]).unwrap();
        let picked = StrokeSource::capture(&path).unwrap();
        // Unix can distinguish equal-size files by inode. Elsewhere creation times can coincide.
        let alternate = vec![vec![PenSample { pressure: Some(0.75), ..pen() }; if cfg!(unix) { 1 } else { 2 }]];
        std::fs::rename(&path, folder.path().join("original.pcstrokes")).unwrap();
        review.save_strokes(&s, &path, &alternate).unwrap();

        // The replacement matches the package, canvas and selection.
        assert!(review.load_strokes_from(&s, picked).is_err());
        let fresh = StrokeSource::capture(&path).unwrap();
        assert_eq!(review.load_strokes_from(&s, fresh).unwrap(), alternate);
        assert_eq!(review.load_strokes(&s, &path).unwrap(), alternate);
        assert_eq!(s.active().unwrap().history.past_len(), history);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stroke_file_approval_never_outlives_a_changed_package() {
        let folder = tempfile::tempdir().unwrap();
        let package = folder.path().join("review.craftplugin");
        let path = folder.path().join("existing.pcstrokes");
        let other = folder.path().join("refused.pcstrokes");
        let mut s = planes();
        let samples = vec![vec![pen()]];
        for saving in [true, false] {
            std::fs::write(&package, stroke_package()).unwrap();
            assert!(s.import_package_file(&package).unwrap().is_none());
            let review = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
            if !saving {
                review.save_strokes(&s, &path, &samples).unwrap();
            }
            std::fs::write(&package, b"changed").unwrap();
            if saving {
                assert!(review.save_strokes(&s, &other, &samples).is_err());
                assert!(!other.exists());
            } else {
                assert!(review.load_strokes(&s, &path).is_err());
            }
            std::fs::write(&package, stroke_package()).unwrap();
            assert!(review.check(&s).is_err());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stroke_files_bind_coverage_and_package_but_never_restore_consent_or_history() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("paths.pcstrokes");
        let mut s = planes();
        let history = s.active().unwrap().history.past_len();
        let package = stroke_package();
        let status = s.import_plugin_for_review(&package).unwrap();
        let first = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let paths = vec![vec![pen()]];
        first.save_strokes(&s, &path, &paths).unwrap();
        let original = std::fs::read(&path).unwrap();
        assert!(first.save_strokes(&s, &path, &[vec![pen(); 2]]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        s.import_plugin_for_review(&package).unwrap();
        assert!(first.load_strokes(&s, &path).is_err());
        let other = folder.path().join("stale.pcstrokes");
        assert!(first.save_strokes(&s, &other, &paths).is_err());
        assert!(!other.exists());
        let mut current = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        assert_eq!(current.load_strokes(&s, &path).unwrap(), paths);
        assert_eq!(s.active().unwrap().history.past_len(), history);
        for field in [status.id, status.digest] {
            let mut bad = original.clone();
            let start = bad.windows(field.len()).position(|part| part == field.as_bytes()).unwrap();
            bad[start] ^= 1;
            std::fs::write(&path, bad).unwrap();
            assert!(current.load_strokes(&s, &path).is_err());
        }
        let mut resized = original.clone();
        // Two u32 dimensions, 32-byte selection hash, one stroke with one full pen sample.
        let width = resized.len() - (8 + 32 + 3 + 21);
        resized[width] ^= 1;
        std::fs::write(&path, resized).unwrap();
        assert!(current.load_strokes(&s, &path).is_err());
        std::fs::write(&path, original).unwrap();
        replay(&s, &mut current, pen()).unwrap();
        current.invalidate();
        assert!(current.apply(&mut s).is_err());
        s.edit("Feather", |doc, _| {
            doc.selection.as_mut().unwrap().fill_rect(Rect::new(0, 0, 1, 1), &[0.5]);
            Ok(())
        })
        .unwrap();
        s.import_plugin_for_review(&package).unwrap();
        let changed = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        assert!(changed.load_strokes(&s, &path).is_err());
    }

    #[test]
    fn stroke_requires_channels_and_rejects_cancelled_oversized_and_stale_work() {
        let mut s = planes();
        s.import_plugin_for_review(&stroke_package()).unwrap();
        let mut tool = s.review_matte().unwrap().unwrap().enable(&s).unwrap();
        let old = mask(&s).clone();
        let history = s.active().unwrap().history.past_len();
        assert!(replay(&s, &mut tool, PenSample { pressure: None, ..pen() }).is_err());
        assert!(replay(&s, &mut tool, PenSample { tilt: None, ..pen() }).is_err());
        assert!(replay(&s, &mut tool, PenSample { pressure: Some(f32::NAN), ..pen() }).is_err());
        assert!(tool.start_strokes(&s, &vec![vec![pen()]; 65]).is_err());
        assert!(tool.start_strokes(&s, &[vec![pen(); 257]]).is_err());
        let long = [vec![pen(), PenSample { x: 4096., ..pen() }]];
        assert!(tool.start_strokes(&s, &long).unwrap().render(&AtomicBool::new(false)).is_err());
        let strokes = [vec![pen()]];
        let stale = tool.start_strokes(&s, &strokes).unwrap().render(&AtomicBool::new(false)).unwrap();
        let pending = tool.start_strokes(&s, &strokes).unwrap();
        assert!(tool.accept(&s, stale).is_err());
        assert!(pending.render(&AtomicBool::new(true)).is_err());
        let job = tool.start_strokes(&s, &strokes).unwrap();
        tool.invalidate();
        assert!(job.render(&AtomicBool::new(false)).is_err());
        let light = replay(&s, &mut tool, pen()).unwrap();
        assert_eq!([light[0], light[4]], [163, 92]);
        assert!(light[0] < replay(&s, &mut tool, PenSample { pressure: Some(1.), ..pen() }).unwrap()[0]);
        assert!(light[0] < replay(&s, &mut tool, PenSample { tilt: Some([0., 0.]), ..pen() }).unwrap()[0]);
        assert_eq!(light, replay(&s, &mut tool, pen()).unwrap());
        assert_eq!(history, s.active().unwrap().history.past_len());
        s.edit("Move selection", |doc, _| {
            doc.selection.as_mut().unwrap().fill_rect(Rect::new(0, 0, 1, 1), &[0.]);
            Ok(())
        })
        .unwrap();
        assert!(tool.apply(&mut s).is_err());
        assert_eq!(mask(&s), &old);
        assert_eq!(history + 1, s.active().unwrap().history.past_len());
    }
}
