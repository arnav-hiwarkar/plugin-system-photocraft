//! A complete, private layer XMP packet. Never merge into arbitrary user XML.
use super::super::{MatteReview, Recipe};
use super::{Pattern, Scope, Surface};
#[cfg(not(target_arch = "wasm32"))]
use craft_plugin_review::library::{Entry, Route};
use craft_plugin_review::{
    Status,
    library::{Catalog, Host},
    recovery::{self, Recovery},
};
use photocraft_color::SampleType;
use photocraft_doc::{Document, LayerId};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const OPEN: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pc="urn:photocraft:pattern"><pc:recipe>"#;
const CLOSE: &str = "</pc:recipe></rdf:Description></rdf:RDF></x:xmpmeta>";
const MAX_PACKET: usize = 4096;
const SCHEMA: u8 = 1;
const STALE: &str = "Pattern pixels or channels changed. Create a new pattern instead.";
const INVALID: &str = "Missing or unsupported pattern settings.";
const NEWER: &str = "This saved pattern needs a newer PhotoCraft editor.";
pub(super) const LABELS: [&str; 4] = ["Height", "Normal X right", "Normal Y down", "Normal Z out"];

pub(super) fn name(id: LayerId, label: &str) -> String {
    format!("Pattern #{} · {label}", id.0)
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Saved {
    schema: u8,
    id: String,
    version: [u32; 3],
    digest: String,
    owner: u64,
    pub(in super::super) first: usize,
    canvas: [u32; 2],
    space: String,
    depth: SampleType,
    pattern: Pattern,
    period: [u32; 2],
    outputs: [u8; 32],
}

#[derive(Clone, PartialEq)]
pub(in super::super) struct Replacement {
    pub(in super::super) original: Saved,
    pub(in super::super) update: Option<(std::path::PathBuf, String)>,
}

impl Replacement {
    pub(in super::super) fn check_update(&self) -> Result<(), String> {
        if let Some((path, digest)) = &self.update
            && craft_plugin_review::Review::default().import_file(path)?.digest != *digest
        {
            return Err("The update file changed. Choose it again.".into());
        }
        Ok(())
    }
}

fn space(scope: &Scope) -> &'static str {
    match scope.profile {
        super::Profile::Srgb => "srgb",
        super::Profile::DisplayP3 => "display-p3",
        super::Profile::LinearSrgb => "linear-srgb",
        super::Profile::LinearDisplayP3 => "linear-display-p3",
    }
}

impl Saved {
    pub(super) fn packet(scope: &Scope, status: Status, owner: LayerId, first: usize, outputs: [u8; 32]) -> Result<Arc<str>, String> {
        let Recipe::Pattern(pattern, period, _) = &scope.recipe else { return Err(INVALID.into()) };
        let bounds = scope.target.bounds;
        let record = Self {
            schema: SCHEMA,
            id: status.id,
            version: status.version,
            digest: status.digest,
            owner: owner.0,
            first,
            canvas: [bounds.width(), bounds.height()],
            space: space(scope).into(),
            depth: scope.target.format.sample,
            pattern: pattern.clone(),
            period: *period,
            outputs,
        };
        record.encode()
    }

    fn encode(&self) -> Result<Arc<str>, String> {
        let json = serde_json::to_string(self).map_err(|_| INVALID)?;
        if json.contains(['<', '>', '&']) || OPEN.len() + json.len() + CLOSE.len() > MAX_PACKET {
            return Err(INVALID.into());
        }
        Ok(format!("{OPEN}{json}{CLOSE}").into())
    }

    fn channels<'a>(&self, doc: &'a Document) -> Result<&'a [photocraft_doc::AlphaChannel], String> {
        let channels = doc.channels.get(self.first..).and_then(|tail| tail.get(..4)).ok_or(STALE)?;
        for (channel, label) in channels.iter().zip(LABELS) {
            let expected = name(LayerId(self.owner), label);
            if channel.spot.is_some() || channel.name != expected || doc.channels.iter().filter(|c| c.name == expected).count() != 1 {
                return Err(STALE.into());
            }
        }
        Ok(channels)
    }

    pub(in super::super) fn candidate(review: &MatteReview) -> Option<Result<Box<Self>, String>> {
        review.pattern_period()?;
        let doc = review.scope.composite.as_ref()?.0.upgrade()?;
        let packet = doc.layer(review.scope.target.layer)?.xmp.as_deref()?;
        packet.starts_with(OPEN).then(|| Self::read(review, false).map(Box::new))
    }

    fn resolve<'a>(&self, catalog: &'a Catalog) -> Recovery<'a> {
        let saved = recovery::Saved { id: &self.id, version: Some(self.version), digest: &self.digest, schema: self.schema };
        recovery::resolve(Some(saved), SCHEMA, Host::PhotoCraft, catalog)
    }

    fn decode(packet: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Header {
            schema: u64,
        }

        if packet.len() > MAX_PACKET {
            return Err(INVALID.into());
        }
        let json = packet.strip_prefix(OPEN).and_then(|s| s.strip_suffix(CLOSE)).ok_or(INVALID)?;
        let header: Header = serde_json::from_str(json).map_err(|_| INVALID)?;
        if header.schema > u64::from(SCHEMA) {
            return Err(NEWER.into());
        }
        let saved: Self = serde_json::from_str(json).map_err(|_| INVALID)?;
        if saved.encode()?.as_ref() != packet
            || !matches!(saved.resolve(&Catalog::default()), Recovery::Missing)
            || !matches!((saved.depth, saved.space.as_str()), (SampleType::U8 | SampleType::U16, "srgb" | "display-p3") | (SampleType::F32, "linear-srgb"))
            || super::super::check_canvas(photocraft_geom::Size::new(saved.canvas[0], saved.canvas[1])).is_err()
            || !saved.period.iter().zip(saved.canvas).all(|(&p, n)| (1..=n).contains(&p))
        {
            return Err(INVALID.into());
        }
        saved.pattern.validate()?;
        Ok(saved)
    }

    fn check_package(&self, status: &Status) -> Result<(), String> {
        if self.id != status.id {
            return Err("This is a different package. Choose the package ID shown in the saved pattern.".into());
        }
        if self.version != status.version {
            return Err("This package version differs from the saved pattern. Choose the original version.".into());
        }
        if self.digest != status.digest {
            return Err("Same ID and version, but the package contents changed. Choose the original file.".into());
        }
        Ok(())
    }

    fn read(review: &MatteReview, update: bool) -> Result<Self, String> {
        let scope = &review.scope;
        let doc = scope.composite.as_ref().and_then(|c| c.0.upgrade()).ok_or(STALE)?;
        let id = scope.target.layer;
        let layer = doc.layer(id).ok_or(STALE)?;
        let saved = Self::decode(layer.xmp.as_deref().ok_or(INVALID)?)?;
        let status = &review.offer.status;
        if update {
            if saved.id != status.id || status.version <= saved.version || saved.digest.eq_ignore_ascii_case(&status.digest) {
                return Err("Choose a newer Pattern version with the same package ID and a different digest.".into());
            }
            super::super::native::check_budget(&doc, 0)?;
        } else {
            saved.check_package(status)?;
        }
        if saved.owner != id.0
            || saved.canvas != review.canvas_size()
            || saved.space != space(scope)
            || saved.depth != scope.target.format.sample
            || doc.effective_locks(id) != Default::default()
            || layer.frame.is_some()
        {
            return Err("Choose the original unlocked pattern layer at its saved size, profile and depth.".into());
        }
        let craft_plugin_review::tool::Command::Pattern(defaults) = &review.offer.tool.command else { return Err(INVALID.into()) };
        let expected = Pattern { seed: saved.pattern.seed, relief: saved.pattern.relief, ..defaults.clone() };
        if !update && saved.pattern != expected {
            return Err(INVALID.into());
        }
        super::validate_period(scope.target.bounds, saved.period)?;
        saved.channels(&doc)?;
        Ok(saved)
    }

    pub(in super::super) fn verify(&self, scope: &Scope, cancelled: &impl Fn() -> bool) -> Result<(), String> {
        let doc = scope.composite.as_ref().and_then(|c| c.0.upgrade()).ok_or(STALE)?;
        let color = doc.layer(scope.target.layer).and_then(|l| l.surface()).ok_or(STALE)?;
        if fingerprint(scope, color, self.channels(&doc)?.iter().map(|c| &c.surface), cancelled)? != self.outputs {
            return Err(STALE.into());
        }
        Ok(())
    }
}

// Hash stored bytes, including transparent RGB, tile margins and coordinates.
// Reject extra tiles before reading them. The grant binds the entire document
// snapshot through commit, so these checks can run on the preview worker.
pub(super) fn fingerprint<'a>(
    scope: &Scope,
    color: &'a Surface,
    data: impl Iterator<Item = &'a Surface>,
    cancelled: &impl Fn() -> bool,
) -> Result<[u8; 32], String> {
    let scratch = photocraft_raster::spill::read_error_generation();
    let mut hash = blake3::Hasher::new();
    let bounds = scope.target.bounds;
    let count = bounds.tiles().count();
    for (i, plane) in std::iter::once(color).chain(data).enumerate() {
        let format = if i == 0 { super::PixelFormat::RGBA8 } else { super::PixelFormat::GRAY8 };
        if plane.format() != format.with_sample(scope.target.format.sample) || plane.tile_count() > count {
            return Err(STALE.into());
        }
        hash.update(&(plane.tile_count() as u64).to_le_bytes());
        hash.update(plane.default_bytes());
        for (coord, tile) in plane.tiles() {
            if cancelled() {
                return Err("Pattern preview stopped.".into());
            }
            hash.update(&coord.tx.to_le_bytes());
            hash.update(&coord.ty.to_le_bytes());
            hash.update(&tile.bytes());
        }
    }
    photocraft_raster::spill::check_since(scratch)?;
    Ok(*hash.finalize().as_bytes())
}

pub(in super::super) fn describe(p: &Pattern, [w, h]: [u32; 2]) -> String {
    format!(
        "Tile {w} × {h} px · straight linear sRGB + alpha · low {:?} · high {:?} · seed {} · cells {} × {} · detail {} · threshold {} · feather {} · relief {}",
        p.low_linear_srgba, p.high_linear_srgba, p.seed, p.cells[0], p.cells[1], p.detail, p.threshold, p.feather, p.relief
    )
}

impl MatteReview {
    pub fn pattern_update(&self) -> Option<PatternRecovery> {
        let Recipe::Pattern(_, _, Some(replacement)) = &self.scope.recipe else { return None };
        replacement.update.as_ref()?;
        Some(PatternRecovery(replacement.original.clone()))
    }

    pub fn pattern_changes(&self) -> Vec<String> {
        let Recipe::Pattern(next, period, Some(replacement)) = &self.scope.recipe else { return Vec::new() };
        let old = &replacement.original.pattern;
        let mut changes = Vec::new();
        fn compare<T: PartialEq + std::fmt::Debug>(changes: &mut Vec<String>, name: &str, old: T, new: T) {
            if old != new {
                changes.push(format!("{name} {old:?} → {new:?}"));
            }
        }
        compare(&mut changes, "Tile", replacement.original.period, *period);
        compare(&mut changes, "Seed", old.seed, next.seed);
        compare(&mut changes, "Relief", old.relief, next.relief);
        compare(&mut changes, "Low", old.low_linear_srgba, next.low_linear_srgba);
        compare(&mut changes, "High", old.high_linear_srgba, next.high_linear_srgba);
        compare(&mut changes, "Cells", old.cells, next.cells);
        compare(&mut changes, "Detail", old.detail, next.detail);
        compare(&mut changes, "Threshold", old.threshold, next.threshold);
        compare(&mut changes, "Feather", old.feather, next.feather);
        changes
    }

    pub fn pattern_regeneration_available(&self) -> Option<Result<(), &str>> {
        self.saved_pattern.as_ref().map(|result| result.as_ref().map(|_| ()).map_err(String::as_str))
    }

    pub fn regenerating_pattern(&self) -> bool {
        matches!(self.scope.recipe, Recipe::Pattern(_, _, Some(_)))
    }

    pub fn set_pattern_regeneration(&mut self, regenerate: bool) -> Result<(), String> {
        if self.pattern_update().is_some() {
            return Err("Discard the update before choosing another destination.".into());
        }
        let craft_plugin_review::tool::Command::Pattern(defaults) = &self.offer.tool.command else { return Err(INVALID.into()) };
        self.scope.recipe = if regenerate {
            let saved = self.saved_pattern.clone().ok_or(INVALID)??;
            Recipe::Pattern(saved.pattern.clone(), saved.period, Some(Box::new(Replacement { original: *saved, update: None })))
        } else {
            Recipe::Pattern(defaults.clone(), self.canvas_size(), None)
        };
        Ok(())
    }

    pub fn pattern_controls(&self) -> Option<(u32, f32)> {
        if let Recipe::Pattern(p, ..) = &self.scope.recipe { Some((p.seed, p.relief)) } else { None }
    }

    pub fn set_pattern_controls(&mut self, seed: u32, relief: f32) -> Result<(), String> {
        let Recipe::Pattern(p, ..) = &mut self.scope.recipe else { return Err(INVALID.into()) };
        let changed = Pattern { seed, relief, ..p.clone() };
        changed.validate()?;
        *p = changed;
        Ok(())
    }
}

/// A hint from the selected layer, never a grant or a source of file paths.
#[derive(Clone, PartialEq)]
pub struct PatternRecovery(Saved);

impl PatternRecovery {
    pub fn description(&self) -> String {
        describe(&self.0.pattern, self.0.period)
    }

    pub fn package(&self) -> (&str, [u32; 3], &str) {
        (&self.0.id, self.0.version, &self.0.digest)
    }

    pub fn settings(&self) -> ([u32; 2], u32, f32) {
        (self.0.period, self.0.pattern.seed, self.0.pattern.relief)
    }

    /// Match the entire completed scan, independent of visible rows. No files are opened.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn library_entry<'a>(&self, catalog: &'a Catalog) -> Result<&'a Entry, String> {
        let entry = match self.0.resolve(catalog) {
            Recovery::Current(entry) => entry,
            Recovery::Missing => return Err("The saved package is missing from this library. Choose another folder or locate the original.".into()),
            Recovery::Changed => {
                return Err("The package ID exists, but the version or contents differ. Locate the original or review a newer version separately.".into());
            }
            Recovery::Conflict => return Err("Conflicting or duplicate packages. Keep one exact source in the folder and refresh.".into()),
            Recovery::NewerState => return Err(NEWER.into()),
            Recovery::Unsupported | Recovery::NativeOnly => return Err(INVALID.into()),
        };
        entry.panel_eligibility(Host::PhotoCraft, &[Route::Tool])?;
        let contract = &entry.descriptor.contract;
        if contract.saved_schema != Some((Host::PhotoCraft, SCHEMA)) || !contract.required().contains_key("tool.pattern") {
            return Err("This library entry cannot edit the saved Pattern format.".into());
        }
        Ok(entry)
    }

    /// Recheck the displayed source on explicit review. Entry::open retains the whole
    /// suite digest so the existing grant verifies it again at Enable and Apply.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn recover_from_library(&self, session: &mut super::Session, catalog: &Catalog, shown: &Entry) -> Result<MatteReview, String> {
        session.clear_plugin_review();
        if session.authorize.is_some() {
            return Err("Choose the package directly in the editor.".into());
        }
        let entry = self.library_entry(catalog)?;
        if entry.path != shown.path
            || entry.descriptor.status.digest != shown.descriptor.status.digest
            || entry.suite.as_ref().map(|s| &s.digest) != shown.suite.as_ref().map(|s| &s.digest)
        {
            return Err("The library match changed. Review the current source again.".into());
        }
        let result = entry.open(&mut session.plugin_review).and_then(|_| self.review(session));
        if result.is_err() {
            session.clear_plugin_review();
        }
        result
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn locate(&self, session: &mut super::Session, path: &std::path::Path) -> Result<MatteReview, String> {
        self.choose(session, path, false)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn choose_update(&self, session: &mut super::Session, path: &std::path::Path) -> Result<MatteReview, String> {
        self.choose(session, path, true)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn choose(&self, session: &mut super::Session, path: &std::path::Path, update: bool) -> Result<MatteReview, String> {
        session.clear_plugin_review();
        if session.authorize.is_some() {
            return Err("Choose the package directly in the editor.".into());
        }
        let result = session.plugin_review.import_file(path).and_then(|_| {
            if !update {
                return self.review(session);
            }
            let mut review = session.review_matte()?.ok_or(INVALID)?;
            let craft_plugin_review::tool::Command::Pattern(defaults) = &review.offer.tool.command else { return Err(INVALID.into()) };
            let original = Saved::read(&review, true)?;
            if original != self.0 {
                return Err("The selected pattern changed. Reopen Plugin Package to review it again.".into());
            }
            let next = Pattern { seed: original.pattern.seed, relief: original.pattern.relief, ..defaults.clone() };
            next.validate()?;
            review.scope.recipe = Recipe::Pattern(
                next,
                original.period,
                Some(Box::new(Replacement { original, update: Some((path.to_owned(), review.offer.status.digest.clone())) })),
            );
            review.saved_pattern = None;
            Ok(review)
        });
        if result.is_err() {
            session.clear_plugin_review();
        }
        result
    }

    #[cfg(any(test, not(target_arch = "wasm32")))]
    pub(crate) fn review(&self, session: &super::Session) -> Result<MatteReview, String> {
        self.0.check_package(&session.plugin_review_status().ok_or(INVALID)?)?;
        let mut review = session.review_matte()?.ok_or(INVALID)?;
        review.set_pattern_regeneration(true)?;
        if !matches!(&review.scope.recipe, Recipe::Pattern(_, _, Some(saved)) if saved.original == self.0) {
            return Err("The selected pattern changed. Reopen Plugin Package to review it again.".into());
        }
        Ok(review)
    }
}

impl super::Session {
    /// Inspect only the selected layer's bounded packet. Leave output checks to preview.
    pub fn saved_pattern(&self) -> Option<Result<PatternRecovery, String>> {
        let layer = crate::active_layer_of(self).ok()?;
        let packet = layer.xmp.as_deref()?;
        packet.starts_with(OPEN).then(|| {
            let saved = Saved::decode(packet)?;
            if saved.owner != layer.id.0 {
                return Err("This is a copy. Select the original pattern layer to regenerate it.".into());
            }
            Ok(PatternRecovery(saved))
        })
    }
}
