#[cfg(test)]
mod tests;

use super::{Target, refuse};
use crate::{Session, color_cmds::ColorExt};
use craft_plugin_review::{
    field::fusion::Fusion,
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
    ids: [LayerId; 3],
    generations: [u64; 3],
    selected: Vec<LayerId>,
    document: String,
    names: [String; 3],
    active: u64,
    display: u64,
}

impl Scope {
    fn read(s: &Session) -> Result<Self, String> {
        let target = super::target(s, [None, None], true).map_err(|e| e.to_string())?;
        let state = s.active().ok_or("Document closed.")?;
        let doc = &state.doc;
        if s.authorize.is_some() || s.color_restrict.is_some() || s.filter_mask_layer.is_some() || doc.timeline.is_some() {
            return Err("Review the HDR merge directly in a still RGB document.".into());
        }
        if doc.depth != photocraft_color::SampleType::F32 || target.format != PixelFormat::RGBA8.with_sample(doc.depth) || doc.selection.is_some() {
            return Err("Deselect and choose a 32-bit linear sRGB document.".into());
        }
        let (w, h) = (doc.size.width, doc.size.height);
        if w == 0 || h == 0 || w > 8192 || h > 8192 || w * h > 8_388_608 {
            return Err("Use up to 8192 pixels per side and 8,388,608 pixels total.".into());
        }
        if crate::proof_sim::hdr_active(s.color(), doc) || s.color().proof_ref(doc.id).is_some_and(|p| p.enabled || p.gamut_warning) {
            return Err("Reset the HDR preview and disable proof colors and gamut warnings.".into());
        }
        target.profile.as_ref().ok_or("Missing RGB profile.")?.primaries(doc.depth).map_err(|e| e.to_string())?;
        let i = doc.layers.iter().position(|l| l.id == target.layer).filter(|i| *i >= 2).ok_or("Activate the top of three adjacent top-level exposures.")?;
        let indices = [i - 2, i - 1, i];
        let ids = indices.map(|j| doc.layers[j].id);
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
            return Err("Choose three distinct exposures.".into());
        }
        let mut generations = [0; 3];
        for (slot, index) in indices.into_iter().enumerate() {
            let layer = &doc.layers[index];
            if !super::plain_visible(layer, doc.layers.get(index + 1))
                || layer.link_group.is_some()
                || doc.effective_locks(layer.id) != Default::default()
                || !matches!(&layer.content, LayerContent::Raster(surface) if surface.format() == target.format)
            {
                return Err("Use three visible unlocked Normal RGBA layers at full opacity and fill, without links, masks, styles or clipping.".into());
            }
            generations[slot] = layer.surface().ok_or("Missing exposure.")?.generation();
        }
        Ok(Self {
            target,
            ids,
            generations,
            selected: state.selected_layers().to_vec(),
            document: doc.name.clone(),
            names: indices.map(|j| doc.layers[j].name.clone()),
            active: s.active_generation(),
            display: s.color().display_signature(doc),
        })
    }
}

pub struct Review {
    offer: ToolOffer,
    scope: Scope,
    recipe: Fusion,
}

impl Session {
    pub fn review_fusion(&self) -> Result<Option<Review>, String> {
        if self.plugin_review.status().is_none_or(|status| status.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        let Command::Fusion(recipe) = &offer.tool.command else {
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
        let [bottom, middle, top] = &scope.names;
        let [a, b, c] = scope.ids;
        let [low, reference, high] = self.recipe.ev;
        format!(
            "{:?} #{} · revision {} · {} × {} · 32-bit linear sRGB\nTop {top:?} #{} · {high:+} EV\nMiddle {middle:?} #{} · {reference:+} EV · reference\nBottom {bottom:?} #{} · {low:+} EV\nPackage radius {} px · bottom/top offsets {:?} · deghost {}",
            scope.document,
            t.doc.0,
            t.revision,
            t.bounds.width(),
            t.bounds.height(),
            c.0,
            b.0,
            a.0,
            self.recipe.radius,
            self.recipe.offsets,
            self.recipe.deghost
        )
    }

    pub fn offsets(&self) -> [[i32; 2]; 2] {
        self.recipe.offsets
    }

    pub fn enable(&self, s: &Session, manual: Option<[[i32; 2]; 2]>) -> Result<Enabled, String> {
        if Scope::read(s)? != self.scope {
            return Err("HDR merge target changed. Review again.".into());
        }
        let mut recipe = self.recipe;
        if let Some(offsets) = manual {
            recipe.radius = 0;
            recipe.offsets = offsets;
        }
        recipe.validate()?;
        let grant = s.plugin_review.enable_tool(&self.offer, self.scope.clone())?;
        Ok(Enabled { grant, recipe, pending: None, proposal: None })
    }
}

#[derive(Clone, Copy)]
pub struct Alignment {
    pub offsets: [[i32; 2]; 2],
    pub confidence: [f32; 2],
    pub manual: bool,
}

pub struct Enabled {
    grant: ToolGrant<Scope>,
    recipe: Fusion,
    pending: Option<Arc<AtomicBool>>,
    proposal: Option<Preview>,
}

pub struct Job {
    recipe: Fusion,
    scope: Scope,
    layers: [Surface; 3],
    display: Option<Arc<craft_cms::Transform>>,
    ticket: Ticket,
    stop: Arc<AtomicBool>,
}

pub struct Preview {
    alignment: Alignment,
    range: Option<[f32; 2]>,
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
        let [a, b, c] = scope.ids;
        let layers = [snapshot(a)?, snapshot(b)?, snapshot(c)?];
        let stop = Arc::new(AtomicBool::new(false));
        self.pending = Some(stop.clone());
        Ok(Job { recipe: self.recipe, scope, layers, display, ticket, stop })
    }

    pub fn accept(&mut self, s: &Session, mut result: Preview) -> Result<([usize; 2], Vec<u8>), String> {
        self.check(s)?;
        if self.pending.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &result.stop)) || result.ticket.is_cancelled() || result.stop.load(Ordering::Acquire) {
            return Err("Discarded HDR merge preview.".into());
        }
        self.pending = None;
        let image = (result.size, std::mem::take(&mut result.rgba));
        self.proposal = Some(result);
        Ok(image)
    }

    pub fn alignment(&self) -> Option<Alignment> {
        self.proposal.as_ref().map(|p| p.alignment)
    }

    pub fn visible_range(&self) -> Option<[f32; 2]> {
        self.proposal.as_ref()?.range
    }

    pub fn apply(self, s: &mut Session) -> crate::Result<Value> {
        if self.proposal.is_none() {
            return Err(refuse("Preview the HDR merge first."));
        }
        s.fusion_apply = Some(Box::new(self));
        let result = s.execute(super::ID, json!({}));
        s.fusion_apply = None;
        result
    }

    pub(super) fn commit(self, s: &mut Session) -> crate::Result<Value> {
        let preview = self.proposal.ok_or_else(|| refuse("Preview the HDR merge first."))?;
        let scope = Scope::read(s).map_err(refuse)?;
        let ids = scope.ids;
        let source = scope.target.layer;
        preview.output.region_health(scope.target.bounds).map_err(refuse)?;
        self.grant.finish(&s.plugin_review, &scope, &preview.ticket).map_err(refuse)?;
        s.edit("HDR merge", move |doc, active| {
            for id in ids {
                doc.layer_mut(id).ok_or(crate::EngineError::NoLayer(id))?.visible = false;
            }
            let id = doc.insert_above(Some(source), Layer::new("HDR merge", LayerContent::Raster(preview.output)));
            *active = Some(id);
            Ok(json!({"layer":id.0,"exposures":ids.map(|id| id.0),"offsets":preview.alignment.offsets}))
        })
    }
}

impl Job {
    pub fn render(self, interrupt: &AtomicBool) -> Result<Preview, String> {
        use photocraft_color::convert::linear_to_srgb;
        use photocraft_geom::Rect;
        use photocraft_raster::spill;
        let cancelled = || interrupt.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) || self.ticket.is_cancelled();
        let area = self.scope.target.bounds;
        let (w, h) = (area.width() as usize, area.height() as usize);
        let scratch = spill::read_error_generation();
        let read = |layer: &Surface| -> Result<Vec<[f32; 4]>, String> {
            let mut pixels = Vec::new();
            pixels.try_reserve_exact(w * h).map_err(|_| "Cannot allocate an exposure.")?;
            for y in 0..h {
                if cancelled() {
                    return Err("HDR merge cancelled.".into());
                }
                let row = layer.try_read_region(Rect::new(0, y as i32, w as i32, y as i32 + 1)).map_err(|e| e.to_string())?;
                pixels.extend_from_slice(row.as_chunks::<4>().0);
                spill::check_since(scratch)?;
            }
            Ok(pixels)
        };
        let planes = [read(&self.layers[0])?, read(&self.layers[1])?, read(&self.layers[2])?];
        let result = self.recipe.render(w, h, planes.each_ref().map(Vec::as_slice), cancelled)?;
        drop(planes);
        drop(self.layers);
        if result.pixels.len() != w * h {
            return Err("Incomplete HDR merge.".into());
        }
        let alignment = Alignment { offsets: result.offsets, confidence: result.confidence, manual: self.recipe.radius == 0 };
        let mut output = Surface::new(self.scope.target.format);
        let step = w.max(h).div_ceil(384);
        let size = [w.div_ceil(step), h.div_ceil(step)];
        let mut blocks = vec![[0.0_f64; 4]; size[0] * size[1]];
        let mut range: Option<[f32; 2]> = None;
        for (y, row) in result.pixels.chunks_exact(w).enumerate() {
            if cancelled() {
                return Err("HDR merge cancelled.".into());
            }
            let band = Rect::new(0, y as i32, w as i32, y as i32 + 1);
            output.try_write_region(band, row.as_flattened()).map_err(|_| "Cannot stage the HDR merge.")?;
            for (x, p) in row.iter().enumerate() {
                let sum = &mut blocks[(y / step) * size[0] + x / step];
                let alpha = f64::from(p[3]);
                if alpha > 0. {
                    let limits = range.get_or_insert([p[0]; 2]);
                    for (total, &sample) in sum[..3].iter_mut().zip(&p[..3]) {
                        limits[0] = limits[0].min(sample);
                        limits[1] = limits[1].max(sample);
                        *total += f64::from(sample) * alpha;
                    }
                }
                sum[3] += alpha;
            }
            spill::check_since(scratch)?;
        }
        output.region_health(area)?;
        let mut samples = Vec::with_capacity(blocks.len() * 4);
        for (i, p) in blocks.into_iter().enumerate() {
            let x = i % size[0] * step;
            let y = i / size[0] * step;
            let count = ((w - x).min(step) * (h - y).min(step)) as f64;
            for v in &p[..3] {
                let straight = if p[3] > 0. { (*v / p[3]) as f32 } else { 0. };
                samples.push(linear_to_srgb(straight.clamp(0., 1.)));
            }
            samples.push((p[3] / count) as f32);
        }
        let rgba = super::native_optics::display_bytes(samples, self.display.as_deref(), &cancelled)?;
        if cancelled() {
            return Err("HDR merge cancelled.".into());
        }
        Ok(Preview { alignment, range, output, size, rgba, ticket: self.ticket, stop: self.stop })
    }
}
