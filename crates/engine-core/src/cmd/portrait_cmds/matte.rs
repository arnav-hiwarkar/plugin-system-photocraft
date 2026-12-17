//! A private canvas-sized coverage proposal, consumed by the package command.
use super::{Primaries, Target};
use crate::Session;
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
struct Scope {
    target: Target,
    active: u64,
    selected: Vec<LayerId>,
    document: String,
    layer: String,
    background: bool,
    mask: Option<u64>,
    profile: Profile,
    recipe: Matte,
}

impl Scope {
    fn read(s: &Session, recipe: Matte) -> Result<Self, String> {
        recipe.validate()?;
        let target = super::target(s, [None, None], true).map_err(|e| e.to_string())?;
        let d = s.active().ok_or("Document closed.")?;
        let layer = d.doc.layer(target.layer).ok_or("Layer removed.")?;
        if s.authorize.is_some() || s.color_restrict.is_some() || s.filter_mask_layer.is_some() || d.doc.timeline.is_some() || layer.video.is_some() {
            return Err("Use the editor directly on a still RGB composite.".into());
        }
        let size = d.doc.size;
        if size.width.min(size.height) == 0 || size.width.max(size.height) > 8192 || size.width.saturating_mul(size.height) > 16_777_216 {
            return Err("Choose a canvas up to 8192 pixels per side and 16 megapixels.".into());
        }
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
        if (recipe.source == Source::Selection || recipe.limit_to_selection) && target.selection.is_none() {
            return Err("Make a selection first.".into());
        }
        if mask.is_none()
            && (recipe.source == Source::ExistingMask
                || !matches!(recipe.operation, Operation::ReplaceMask | Operation::LoadSelection)
                || (recipe.limit_to_selection && recipe.operation != Operation::LoadSelection))
        {
            return Err("Choose a layer with an existing pixel mask.".into());
        }
        Ok(Self {
            active: s.active_generation(),
            selected: d.selected_layers().to_vec(),
            document: d.doc.name.clone(),
            layer: layer.name.clone(),
            background: d.doc.is_background(target.layer),
            mask,
            profile,
            recipe,
            target,
        })
    }
}

pub struct MatteReview {
    offer: ToolOffer,
    scope: Scope,
}

impl Session {
    pub fn review_matte(&self) -> Result<Option<MatteReview>, String> {
        if self.plugin_review.status().is_none_or(|status| status.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        let Command::Matte(recipe) = &offer.tool.command else { return Err("Unsupported PhotoCraft tool.".into()) };
        let scope = Scope::read(self, *recipe)?;
        Ok(Some(MatteReview { offer, scope }))
    }
}

impl MatteReview {
    pub fn package(&self) -> &ToolOffer {
        &self.offer
    }
    pub fn destination(&self) -> String {
        let s = &self.scope;
        let t = &s.target;
        let dest = match s.recipe.operation {
            Operation::LoadSelection => "Replace document selection",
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
        let r = self.scope.recipe;
        let source = match r.source {
            Source::Luminance => "Linear luminance × alpha",
            Source::Alpha => "Layer alpha",
            Source::Selection => "Selection",
            Source::ExistingMask => "Raw layer mask",
        };
        let operation = match r.operation {
            Operation::ReplaceMask => "replace mask",
            Operation::AddMask => "add to mask (maximum)",
            Operation::SubtractMask => "subtract from mask (floor at zero)",
            Operation::IntersectMask => "intersect with mask (minimum)",
            Operation::LoadSelection => "replace selection",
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
        settings
    }
    pub fn enable(&self, s: &Session) -> Result<EnabledMatte, String> {
        if Scope::read(s, self.scope.recipe)? != self.scope {
            return Err("Target changed. Import again.".into());
        }
        let grant = s.plugin_review.enable_tool(&self.offer, self.scope.clone())?;
        Ok(EnabledMatte { grant, recipe: self.scope.recipe, pending: None, proposal: None })
    }
}

pub struct EnabledMatte {
    grant: ToolGrant<Scope>,
    recipe: Matte,
    pending: Option<Arc<AtomicBool>>,
    proposal: Option<MatteResult>,
}

impl EnabledMatte {
    pub fn check(&self, s: &Session) -> Result<(), String> {
        self.grant.check(&s.plugin_review, &Scope::read(s, self.recipe)?)
    }
    pub fn invalidate(&mut self) {
        self.proposal = None;
        if let Some(stop) = self.pending.take() {
            stop.store(true, Ordering::Release);
        }
    }
    pub fn start(&mut self, s: &Session) -> Result<MatteJob, String> {
        self.invalidate();
        let scope = Scope::read(s, self.recipe)?;
        let ticket = self.grant.begin(&s.plugin_review, &scope)?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        let layer = doc.layer(scope.target.layer).ok_or("Layer removed.")?;
        let stop = Arc::new(AtomicBool::new(false));
        self.pending = Some(stop.clone());
        Ok(MatteJob {
            scope,
            pixels: layer.surface().ok_or("Missing pixels.")?.clone(),
            mask: layer.mask.as_ref().map(|m| m.surface.clone()),
            selection: doc.selection.clone(),
            stop,
            ticket,
        })
    }
    pub fn accept(&mut self, s: &Session, mut result: MatteResult) -> Result<([usize; 2], Vec<u8>), String> {
        self.check(s)?;
        if result.ticket.is_cancelled() || self.pending.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &result.stop)) || result.stop.load(Ordering::Acquire) {
            return Err("Discarded mask preview.".into());
        }
        self.pending = None;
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
        let scope = Scope::read(s, self.recipe).map_err(super::refuse)?;
        let id = scope.target.layer;
        let load = self.recipe.operation == Operation::LoadSelection;
        self.grant.finish(&s.plugin_review, &scope, &result.ticket).map_err(super::refuse)?;
        s.edit(if load { "Load Selection" } else { "Edit Layer Mask" }, move |doc, _| {
            if load {
                doc.selection = result.nonempty.then_some(result.surface);
            } else {
                crate::extra_cmds::background_to_layer_for_mask(doc, id);
                let layer = doc.layer_mut(id).ok_or(crate::EngineError::NoLayer(id))?;
                layer.mask.get_or_insert_with(LayerMask::hide_all).surface = result.surface;
            }
            Ok(())
        })?;
        Ok(json!({"applied":true}))
    }
}

pub struct MatteJob {
    scope: Scope,
    pixels: Surface,
    mask: Option<Surface>,
    selection: Option<Surface>,
    stop: Arc<AtomicBool>,
    ticket: Ticket,
}

pub struct MatteResult {
    surface: Surface,
    nonempty: bool,
    size: [usize; 2],
    rgba: Vec<u8>,
    stop: Arc<AtomicBool>,
    ticket: Ticket,
}

impl MatteJob {
    pub fn render(self, interrupt: &AtomicBool) -> Result<MatteResult, String> {
        let cancelled = || interrupt.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) || self.ticket.is_cancelled();
        let recipe = self.scope.recipe;
        let load = recipe.operation == Operation::LoadSelection;
        let bounds = self.scope.target.bounds;
        let (w, h) = (bounds.width() as usize, bounds.height() as usize);
        let step = w.max(h).div_ceil(384);
        let size = [w.div_ceil(step), h.div_ceil(step)];
        let mut sums = vec![0.0_f64; size[0] * size[1]];
        let mut surface = if load {
            Surface::new(PixelFormat::GRAY8)
        } else {
            self.mask.clone().unwrap_or_else(|| Surface::new(PixelFormat::GRAY8.with_sample(self.scope.target.format.sample)))
        };
        let mut nonempty = false;
        let mut changed = !load && self.mask.is_none();
        let scratch = spill::read_error_generation();
        let rows = Matte::MAX_SPAN / w;
        let mut pixels = Vec::new();
        let mut out = Vec::new();
        for first in (0..h).step_by(rows) {
            if cancelled() {
                return Err("Mask preview cancelled.".into());
            }
            let end = (first + rows).min(h);
            let band = Rect::new(0, first as i32, w as i32, end as i32);
            let n = (end - first) * w;
            if matches!(recipe.source, Source::Alpha | Source::Luminance) {
                pixels.resize(n, [0.; 4]);
                self.pixels.read_rgba_into(band, &mut pixels);
            }
            let read = |plane: &Surface| plane.try_read_region(band).map_err(|e| e.to_string());
            let selection =
                self.selection.as_ref().filter(|_| load || recipe.source == Source::Selection || recipe.limit_to_selection).map(read).transpose()?;
            let mask = self.mask.as_ref().filter(|_| !load || recipe.source == Source::ExistingMask).map(read).transpose()?;
            out.resize(n, 0.);
            recipe.process(Span { profile: self.scope.profile, rgba: &pixels, mask: mask.as_deref(), selection: selection.as_deref() }, &mut out, cancelled)?;
            surface.write_region(band, &out);
            // Inspect the actual quantized edit, including the empty-selection convention.
            let stored = read(&surface)?;
            let old = if load { selection } else { mask };
            nonempty |= stored.iter().any(|&v| v != 0.);
            changed |= old.as_ref().map_or(nonempty, |v| v != &stored);
            for (dy, row) in stored.chunks_exact(w).enumerate() {
                let offset = (first + dy) / step * size[0];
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
        for (y, row) in sums.chunks_exact(size[0]).enumerate() {
            if cancelled() {
                return Err("Mask preview cancelled.".into());
            }
            for (x, sum) in row.iter().enumerate() {
                let count = (w - x * step).min(step) * (h - y * step).min(step);
                let byte = (sum * 255. / count as f64).round() as u8;
                rgba.extend_from_slice(&[byte, byte, byte, 255]);
            }
        }
        Ok(MatteResult { surface, nonempty, size, rgba, stop: self.stop, ticket: self.ticket })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_review::tool::Tool;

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
}
