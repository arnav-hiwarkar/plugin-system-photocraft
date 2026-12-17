//! A complete, private layer XMP packet. Never merge into arbitrary user XML.
use super::super::{MatteReview, Recipe};
use super::{Pattern, Scope, Surface};
use craft_plugin_review::Status;
use photocraft_doc::{Document, LayerId};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const OPEN: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pc="urn:photocraft:pattern"><pc:recipe>"#;
const CLOSE: &str = "</pc:recipe></rdf:Description></rdf:RDF></x:xmpmeta>";
const MAX_PACKET: usize = 4096;
const STALE: &str = "Pattern pixels or channels changed. Create a new pattern instead.";
const INVALID: &str = "Missing or unsupported pattern settings.";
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
    depth: photocraft_color::SampleType,
    pattern: Pattern,
    period: [u32; 2],
    outputs: [u8; 32],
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
            schema: 1,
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
        packet.starts_with(OPEN).then(|| Self::read(review).map(Box::new))
    }

    fn read(review: &MatteReview) -> Result<Self, String> {
        let scope = &review.scope;
        let doc = scope.composite.as_ref().and_then(|c| c.0.upgrade()).ok_or(STALE)?;
        let id = scope.target.layer;
        let layer = doc.layer(id).ok_or(STALE)?;
        let packet = layer.xmp.as_deref().filter(|s| s.len() <= MAX_PACKET).ok_or(INVALID)?;
        let json = packet.strip_prefix(OPEN).and_then(|s| s.strip_suffix(CLOSE)).ok_or(INVALID)?;
        let saved: Self = serde_json::from_str(json).map_err(|_| INVALID)?;
        if saved.schema != 1 || saved.encode()?.as_ref() != packet {
            return Err(INVALID.into());
        }
        let status = &review.offer.status;
        if saved.id != status.id || saved.version != status.version || saved.digest != status.digest {
            return Err("Choose the exact package used to generate this layer.".into());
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
        if saved.pattern != expected {
            return Err(INVALID.into());
        }
        saved.pattern.validate()?;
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
    color: &Surface,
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

impl MatteReview {
    pub fn pattern_regeneration_available(&self) -> Option<Result<(), &str>> {
        self.saved_pattern.as_ref().map(|result| result.as_ref().map(|_| ()).map_err(String::as_str))
    }

    pub fn regenerating_pattern(&self) -> bool {
        matches!(self.scope.recipe, Recipe::Pattern(_, _, Some(_)))
    }

    pub fn set_pattern_regeneration(&mut self, regenerate: bool) -> Result<(), String> {
        let craft_plugin_review::tool::Command::Pattern(defaults) = &self.offer.tool.command else { return Err(INVALID.into()) };
        self.scope.recipe = if regenerate {
            let saved = self.saved_pattern.clone().ok_or(INVALID)??;
            Recipe::Pattern(saved.pattern.clone(), saved.period, Some(saved))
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
