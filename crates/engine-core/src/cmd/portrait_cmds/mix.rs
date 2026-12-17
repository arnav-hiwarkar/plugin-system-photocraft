//! Two explicitly approved canvas rasters. Only the staged native surface can be committed.
mod render;
#[cfg(test)]
mod tests;

use super::{Target, refuse};
use crate::{Session, color_cmds::ColorExt};
use craft_plugin_review::{
    field::mix::{Bounds, Mix},
    library::Host,
    tool::{Command, Ticket, ToolGrant, ToolOffer},
};
use photocraft_doc::{Layer, LayerContent, LayerId, PixelFormat};
use photocraft_raster::Surface;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, PartialEq)]
struct Scope {
    target: Target,
    backdrop: LayerId,
    backdrop_pixels: u64,
    selected: Vec<LayerId>,
    document: String,
    names: [String; 2],
    active: u64,
    display: u64,
    space: String,
}

impl Scope {
    fn read(s: &Session) -> Result<Self, String> {
        let target = super::target(s, [None, None], true).map_err(|e| e.to_string())?;
        let state = s.active().ok_or("Document closed.")?;
        let doc = &state.doc;
        if s.authorize.is_some() || s.color_restrict.is_some() || s.filter_mask_layer.is_some() || doc.timeline.is_some() {
            return Err("Review the blend directly in a still RGB document.".into());
        }
        let size = [doc.size.width, doc.size.height];
        Bounds { origin: [0, 0], size }.pixels()?;
        if size.into_iter().any(|side| side > 8192) {
            return Err("Use a canvas up to 8192 pixels per side.".into());
        }
        if doc.selection.as_ref().is_some_and(|m| m.format() != PixelFormat::GRAY8) {
            return Err("Use an 8-bit selection or deselect.".into());
        }
        if crate::proof_sim::hdr_active(s.color(), doc) || s.color().proof_ref(doc.id).is_some_and(|p| p.enabled || p.gamut_warning) {
            return Err("Reset the HDR preview and disable proof colors and gamut warnings.".into());
        }
        let primaries = target.profile.as_ref().ok_or("Missing RGB profile.")?.primaries(doc.depth).map_err(|e| e.to_string())?;
        let space = match primaries {
            super::Primaries::Rec709 if doc.depth == photocraft_color::SampleType::F32 => "linear sRGB",
            super::Primaries::Rec709 => "sRGB",
            super::Primaries::DisplayP3 => "Display P3",
            _ => return Err("Unsupported blend profile.".into()),
        };
        let i = doc.layers.iter().position(|l| l.id == target.layer).filter(|i| *i > 0).ok_or("Activate the upper of two adjacent top-level pixel layers.")?;
        let source = &doc.layers[i];
        let base = &doc.layers[i - 1];
        if source.id == base.id || target.format != PixelFormat::RGBA8.with_sample(doc.depth) {
            return Err("Choose two different RGBA layers at document depth.".into());
        }
        for index in [i - 1, i] {
            let layer = &doc.layers[index];
            if !super::plain_visible(layer, doc.layers.get(index + 1))
                || layer.link_group.is_some()
                || doc.effective_locks(layer.id) != Default::default()
                || !matches!(&layer.content, LayerContent::Raster(surface) if surface.format() == target.format)
            {
                return Err("Use two visible unlocked Normal RGBA layers at full opacity and fill, without links, masks, styles or clipping.".into());
            }
        }
        Ok(Self {
            target,
            backdrop: base.id,
            backdrop_pixels: base.surface().ok_or("Missing backdrop.")?.generation(),
            selected: state.selected_layers().to_vec(),
            document: doc.name.clone(),
            names: [base.name.clone(), source.name.clone()],
            active: s.active_generation(),
            display: s.color().display_signature(doc),
            space: space.into(),
        })
    }
}

pub struct Review {
    offer: ToolOffer,
    scope: Scope,
    recipe: Mix,
}

impl Session {
    pub fn review_mix(&self) -> Result<Option<Review>, String> {
        if self.plugin_review.status().is_none_or(|status| status.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        let Command::Mix(recipe) = &offer.tool.command else {
            return Ok(None);
        };
        recipe.validate()?;
        Ok(Some(Review { recipe: *recipe, offer, scope: Scope::read(self)? }))
    }
}

impl Review {
    pub fn package(&self) -> &ToolOffer {
        &self.offer
    }

    pub fn destination(&self) -> String {
        let scope = &self.scope;
        let t = &scope.target;
        let [base, source] = &scope.names;
        let coverage = if t.selection.is_some() { "Read current selection as source coverage" } else { "No selection · full canvas" };
        format!(
            "{} #{} · revision {} · {} × {} · {} {:?}\nBackdrop {base:?} #{} · Source {source:?} #{}\n{coverage} · {:?} · strength {}",
            scope.document,
            t.doc.0,
            t.revision,
            t.bounds.width(),
            t.bounds.height(),
            scope.space,
            t.format.sample,
            scope.backdrop.0,
            t.layer.0,
            self.recipe.mode,
            self.recipe.strength
        )
    }

    pub fn enable(&self, s: &Session) -> Result<Enabled, String> {
        if Scope::read(s)? != self.scope {
            return Err("Blend target changed. Review again.".into());
        }
        let grant = s.plugin_review.enable_tool(&self.offer, self.scope.clone())?;
        Ok(Enabled { grant, recipe: self.recipe, pending: None, proposal: None })
    }
}

pub struct Enabled {
    grant: ToolGrant<Scope>,
    recipe: Mix,
    pending: Option<Arc<AtomicBool>>,
    proposal: Option<Preview>,
}

pub struct Job {
    recipe: Mix,
    scope: Scope,
    base: Surface,
    source: Surface,
    selection: Option<Surface>,
    display: Option<Arc<craft_cms::Transform>>,
    ticket: Ticket,
    stop: Arc<AtomicBool>,
}

pub struct Preview {
    output: Surface,
    size: [usize; 2],
    rgba: Vec<u8>,
    ticket: Ticket,
    stop: Arc<AtomicBool>,
}

impl Enabled {
    pub fn check(&self, s: &Session) -> Result<(), String> {
        self.grant.check(&s.plugin_review, &self.current(s)?)
    }

    fn current(&self, s: &Session) -> Result<Scope, String> {
        Scope::read(s).inspect_err(|_| self.grant.cancel())
    }

    pub fn invalidate(&mut self) {
        self.proposal = None;
        if let Some(stop) = self.pending.take() {
            stop.store(true, Ordering::Release);
        }
    }

    pub fn start(&mut self, s: &Session) -> Result<Job, String> {
        self.invalidate();
        let scope = self.current(s)?;
        let ticket = self.grant.begin(&s.plugin_review, &scope)?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        let display = s.color().canvas_display(doc).map_err(|e| e.to_string())?.transform.clone();
        let snapshot = |id| doc.layer(id).and_then(|l| l.surface()).map(|p| p.snapshot_tiles(scope.target.bounds)).ok_or("Missing layer.");
        let base = snapshot(scope.backdrop)?;
        let source = snapshot(scope.target.layer)?;
        let selection = doc.selection.as_ref().map(|m| m.snapshot_tiles(scope.target.bounds));
        let stop = Arc::new(AtomicBool::new(false));
        self.pending = Some(stop.clone());
        Ok(Job { recipe: self.recipe, scope, base, source, selection, display, ticket, stop })
    }

    pub fn accept(&mut self, s: &Session, mut result: Preview) -> Result<([usize; 2], Vec<u8>), String> {
        self.check(s)?;
        if self.pending.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &result.stop)) || result.ticket.is_cancelled() || result.stop.load(Ordering::Acquire) {
            return Err("Discarded blend preview.".into());
        }
        self.pending = None;
        let image = (result.size, std::mem::take(&mut result.rgba));
        self.proposal = Some(result);
        Ok(image)
    }

    pub fn apply(self, s: &mut Session) -> crate::Result<Value> {
        if self.proposal.is_none() {
            return Err(refuse("Preview the blend first."));
        }
        s.mix_apply = Some(Box::new(self));
        let result = s.execute(super::ID, json!({}));
        s.mix_apply = None;
        result
    }

    pub(super) fn commit(self, s: &mut Session) -> crate::Result<Value> {
        let preview = self.proposal.ok_or_else(|| refuse("Preview the blend first."))?;
        let scope = Scope::read(s).map_err(refuse)?;
        let base = scope.backdrop;
        let source = scope.target.layer;
        preview.output.region_health(scope.target.bounds).map_err(refuse)?;
        self.grant.finish(&s.plugin_review, &scope, &preview.ticket).map_err(refuse)?;
        s.edit("Layer blend", move |doc, active| {
            for id in [base, source] {
                doc.layer_mut(id).ok_or(crate::EngineError::NoLayer(id))?.visible = false;
            }
            let id = doc.insert_above(Some(source), Layer::new("Layer blend", LayerContent::Raster(preview.output)));
            *active = Some(id);
            Ok(json!({"layer":id.0,"backdrop":base.0,"source":source.0}))
        })
    }
}
