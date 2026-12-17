//! Two explicitly mapped variables. No data-set lookup, pixel replacement or file access.
use crate::{Session, color_cmds::ColorExt};
pub use craft_plugin_review::card::Values;
use craft_plugin_review::card::{CardGrant, CardOffer};
use photocraft_doc::{DocId, Document, LayerContent, LayerId, TextLayer, VarKind, VariableDef};
use serde_json::json;

#[derive(Clone, PartialEq)]
struct Stamp {
    id: DocId,
    name: String,
    revision: u64,
    active: u64,
    layer_changes: u64,
    layer: Option<LayerId>,
    selected: Vec<LayerId>,
    selection: Option<u64>,
    display: u64,
}

fn stamp(s: &Session) -> Result<Stamp, String> {
    let d = s.active().ok_or("Open a document first.")?;
    if s.authorize.is_some()
        || crate::float_cmds::floating(d).is_some()
        || d.doc.quick_mask.is_some()
        || d.channel_view.target != crate::channel_cmds::ChannelTarget::Composite
        || crate::mask_view_cmds::current(d).is_some()
        || s.color_restrict.is_some()
        || s.filter_mask_layer.is_some()
    {
        return Err("Use the editor directly on the composite image without a floating selection or mask edit.".into());
    }
    let size = d.doc.size;
    if d.doc.mode != photocraft_color::ColorMode::Rgb
        || d.doc.timeline.is_some()
        || size.width.max(size.height) > 8192
        || size.width.saturating_mul(size.height) > 16_777_216
    {
        return Err("Choose a still RGB document up to 8192 pixels per side and 16 megapixels.".into());
    }
    Ok(Stamp {
        id: d.doc.id,
        name: d.doc.name.clone(),
        revision: d.revision,
        active: s.active_generation(),
        layer_changes: s.active_layer_changes(),
        layer: d.active_layer,
        selected: d.selected_layers().to_vec(),
        selection: d.doc.selection.as_ref().map(|m| m.generation()),
        display: s.color().display_signature_for(&d.doc, s.color().main_display),
    })
}

#[derive(Clone, PartialEq)]
struct Binding {
    index: usize,
    def: VariableDef,
    layer_name: String,
}

impl Binding {
    fn check(&self, doc: &Document, kind: VarKind) -> Result<(), String> {
        let defs = &doc.variables.defs;
        let id = self.def.layer;
        if defs.get(self.index) != Some(&self.def)
            || self.def.kind != kind
            || self.def.name.trim().is_empty()
            || defs.iter().filter(|d| d.name == self.def.name || (d.layer == id && d.kind == kind)).count() != 1
        {
            return Err("Variable changed or ambiguous. Define one unique name per property and import again.".into());
        }
        let layer = doc.layer(id).ok_or("Variable layer was removed.")?;
        if layer.name != self.layer_name || (kind == VarKind::TextReplacement && !matches!(layer.content, LayerContent::Text(_))) {
            return Err("The mapped layer changed. Import again.".into());
        }
        let path = doc.path_of(id).ok_or("Missing layer.")?;
        for depth in 1..=path.len() {
            let l = doc.layer_at(&path[..depth]).ok_or("Missing layer.")?;
            if l.locks != Default::default() || l.link_group.is_some() || l.video.is_some() || matches!(l.content, LayerContent::Smart(_)) {
                return Err(format!("Choose an unlocked, unlinked still layer. Check “{}” and its groups.", l.name));
            }
        }
        Ok(())
    }
    fn label(&self) -> String {
        format!("{} → {} (#{})", self.def.name, self.layer_name, self.def.layer.0)
    }
}

#[derive(Clone, PartialEq)]
struct Target {
    stamp: Stamp,
    text: Binding,
    badge: Binding,
}

impl Target {
    fn current(&self, s: &Session) -> Result<Self, String> {
        let stamp = stamp(s)?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        self.text.check(doc, VarKind::TextReplacement)?;
        self.badge.check(doc, VarKind::Visibility)?;
        if self.text.def.layer == self.badge.def.layer {
            return Err("Choose distinct text and badge layers.".into());
        }
        Ok(Self { stamp, ..self.clone() })
    }

    fn values(&self, doc: &Document) -> Result<Values, String> {
        let Some(LayerContent::Text(t)) = doc.layer(self.text.def.layer).map(|l| &l.content) else { return Err("Missing text layer.".into()) };
        Ok(Values { headline: t.text.clone(), badge: doc.layer(self.badge.def.layer).ok_or("Missing badge.")?.visible })
    }
}

pub struct CardReview {
    offer: CardOffer,
    stamp: Stamp,
    choices: Vec<Binding>,
}

impl Session {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn import_package_file(&mut self, path: &std::path::Path) -> Result<Option<CardReview>, String> {
        self.clear_plugin_review();
        self.plugin_review.import_file(path)?;
        self.package_card_review()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn import_package_entry(&mut self, entry: &super::library::Entry) -> Result<Option<CardReview>, String> {
        self.clear_plugin_review();
        entry.open(&mut self.plugin_review)?;
        self.package_card_review()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn package_card_review(&self) -> Result<Option<CardReview>, String> {
        match self.plugin_review.card_offer() {
            Ok(offer) => self.review_card(offer).map(Some),
            Err(_) => Ok(None),
        }
    }

    #[cfg(any(test, not(target_arch = "wasm32")))]
    fn review_card(&self, offer: CardOffer) -> Result<CardReview, String> {
        let stamp = stamp(self)?;
        let doc = &self.active().ok_or("Document closed.")?.doc;
        let choices = doc
            .variables
            .defs
            .iter()
            .enumerate()
            .filter_map(|(index, def)| {
                if !matches!(def.kind, VarKind::Visibility | VarKind::TextReplacement) {
                    return None;
                }
                Some(Binding { index, def: def.clone(), layer_name: doc.layer(def.layer)?.name.clone() })
            })
            .collect::<Vec<_>>();
        if !choices.iter().any(|b| b.def.kind == VarKind::TextReplacement) || !choices.iter().any(|b| b.def.kind == VarKind::Visibility) {
            return Err("Define both Text Replacement and Visibility under Image › Variables first.".into());
        }
        Ok(CardReview { offer, stamp, choices })
    }
}

impl CardReview {
    pub fn package(&self) -> &CardOffer {
        &self.offer
    }
    pub fn document(&self) -> String {
        format!("{} · #{} · revision {}", self.stamp.name, self.stamp.id.0, self.stamp.revision)
    }
    pub fn choices(&self, text: bool) -> impl Iterator<Item = (usize, String)> + '_ {
        self.choices.iter().enumerate().filter(move |(_, b)| matches!(b.def.kind, VarKind::TextReplacement) == text).map(|(i, b)| (i, b.label()))
    }
    pub fn enable(&self, s: &Session, text: usize, badge: usize) -> Result<EnabledCard, String> {
        let choice = |i: usize| self.choices.get(i).cloned().ok_or("Choose both variables.");
        let target = Target { stamp: self.stamp.clone(), text: choice(text)?, badge: choice(badge)? };
        if target.current(s)? != target {
            return Err("Document or selection changed. Import again.".into());
        }
        let grant = s.plugin_review.enable_card(&self.offer, target.clone())?;
        let original = target.values(&s.active().ok_or("Document closed.")?.doc)?;
        Ok(EnabledCard { grant, target, original, proposal: None })
    }
}

struct Proposal {
    text: Option<TextLayer>,
    values: Values,
}

impl Proposal {
    fn write(&self, doc: &mut Document, target: &Target) -> crate::Result<()> {
        let text = target.text.def.layer;
        let badge = target.badge.def.layer;
        if let Some(t) = &self.text {
            let Some(LayerContent::Text(dest)) = doc.layer_mut(text).map(|l| &mut l.content) else { return Err(crate::EngineError::NoLayer(text)) };
            *dest = t.clone();
        }
        doc.layer_mut(badge).ok_or(crate::EngineError::NoLayer(badge))?.visible = self.values.badge;
        Ok(())
    }
}

pub struct EnabledCard {
    grant: CardGrant<Target>,
    target: Target,
    original: Values,
    proposal: Option<Proposal>,
}

impl EnabledCard {
    pub fn original(&self) -> &Values {
        &self.original
    }
    pub fn check(&self, s: &Session) -> Result<(), String> {
        self.grant.check(&s.plugin_review, &self.target.current(s)?)?;
        if self.target.values(&s.active().ok_or("Document closed.")?.doc)? != self.original {
            return Err("The mapped fields changed. Import again.".into());
        }
        Ok(())
    }
    pub fn preview(&mut self, s: &Session, values: &Values) -> Result<([usize; 2], Vec<u8>), String> {
        self.proposal = None;
        self.check(s)?;
        let values = self.grant.propose(&s.plugin_review, &self.target.current(s)?, values)?;
        if values == self.original {
            return Err("No changes. Edit the text or visibility first.".into());
        }
        let doc = &s.active().ok_or("Document closed.")?.doc;
        doc.scratch_health()?;
        let layers = doc.walk();
        if layers.len() != doc.layer_count() {
            return Err("Ambiguous layer IDs. Choose another document.".into());
        }
        if layers.iter().any(|(_, _, l)| matches!(l.content, LayerContent::Smart(_)) || l.video.is_some()) {
            return Err("Use a document without smart objects or video for a self-contained preview.".into());
        }
        let text = if values.headline != self.original.headline {
            let Some(LayerContent::Text(t)) = doc.layer(self.target.text.def.layer).map(|l| &l.content) else { return Err("Missing text.".into()) };
            if t.char_runs().windows(2).any(|r| r[0].style != r[1].style) || t.paragraph_runs().windows(2).any(|r| r[0].style != r[1].style) {
                return Err("Choose text with one character and paragraph style.".into());
            }
            let mut t = t.clone();
            crate::variables_cmds::replace_type_value(&mut t, &values.headline);
            if let Some(warning) = crate::type_extra_cmds::missing_font_warnings_for_layer(&t).first() {
                return Err(warning.clone());
            }
            crate::type_cmds::refresh_checked(doc, &mut t).map_err(|_| "Text exceeds the rendering limits.")?;
            Some(t)
        } else {
            None
        };
        let proposal = Proposal { text, values };
        let mut copy = (**doc).clone();
        proposal.write(&mut copy, &self.target).map_err(|e| e.to_string())?;
        let generation = photocraft_raster::spill::read_error_generation();
        let color = s.color();
        let display = color.main_display;
        let canvas = color.canvas_display_for(doc, display).map_err(|e| e.to_string())?;
        let transform = if canvas.transform.is_some() || color.proof_ref(doc.id).is_some_and(|p| p.enabled) {
            Some(color.display_transform_for(doc, display).map_err(|e| e.to_string())?)
        } else {
            None
        };
        let expected = doc.size.width as usize * doc.size.height as usize * 4;
        let mut image = Vec::new();
        image.try_reserve_exact(expected).map_err(|_| "Not enough memory for this preview.")?;
        let cancellation = self.grant.cancellation();
        photocraft_compose::try_render_bands(&copy, copy.bounds(), 256, |band| {
            let samples = band.into_px().into_flattened();
            image.extend(super::native_optics::display_bytes(samples, transform.as_deref(), &|| cancellation.is_cancelled())?);
            Ok::<_, String>(())
        })
        .map_err(|e| match e {
            photocraft_compose::RenderBandsError::Allocation(_) => "Not enough memory for this preview.".to_owned(),
            photocraft_compose::RenderBandsError::Sink(reason) => reason,
        })?;
        if image.len() != expected || image.is_empty() {
            return Err("Incomplete document preview.".into());
        }
        photocraft_raster::spill::check_since(generation)?;
        copy.scratch_health()?;
        self.proposal = Some(proposal);
        Ok(([doc.size.width as usize, doc.size.height as usize], image))
    }

    pub fn apply(self, s: &mut Session) -> crate::Result<serde_json::Value> {
        if self.proposal.is_none() {
            return Err(super::refuse("Preview first."));
        }
        s.card_apply = Some(Box::new(self));
        let result = s.execute(super::ID, json!({}));
        s.card_apply = None;
        result
    }

    pub(super) fn commit(self, s: &mut Session) -> crate::Result<serde_json::Value> {
        self.check(s).map_err(super::refuse)?;
        let proposal = self.proposal.ok_or_else(|| super::refuse("Preview first."))?;
        let current = self.target.current(s).map_err(super::refuse)?;
        self.grant.finish_preview(&s.plugin_review, &current, &proposal.values).map_err(super::refuse)?;
        s.edit("Fill Variables", |doc, _| proposal.write(doc, &current))?;
        Ok(json!({"applied":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_review::card::Card;
    use photocraft_doc::{DataSet, DataValue, Layer, variables::Value};

    fn template() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":200,"height":64,"background":"white"})).unwrap();
        s.edit("Template", |doc, active| {
            let mut badge = Layer::raster("Same name", doc.pixel_format());
            badge.surface_mut().unwrap().fill_rect(photocraft_geom::Rect::new(0, 0, 8, 8), &[1., 0., 0., 1.]);
            let text = Layer::new(
                "Same name",
                LayerContent::Text(TextLayer { text: "Old".into(), transform: photocraft_geom::Affine::translate(8., 36.), ..Default::default() }),
            );
            let sibling = Layer::new("Same name", LayerContent::Text(TextLayer { text: "Sibling".into(), ..Default::default() }));
            doc.variables.defs = vec![
                VariableDef { name: "show".into(), layer: badge.id, kind: VarKind::Visibility },
                VariableDef {
                    name: "photo".into(),
                    layer: badge.id,
                    kind: VarKind::PixelReplacement { method: Default::default(), align: Default::default(), clip: false },
                },
                VariableDef { name: "name".into(), layer: text.id, kind: VarKind::TextReplacement },
                VariableDef { name: "other".into(), layer: sibling.id, kind: VarKind::TextReplacement },
            ];
            doc.variables.data_sets.push(DataSet {
                name: "Unrelated".into(),
                values: vec![
                    DataValue { variable: "photo".into(), value: Value::Pixels("must-never-open.png".into()) },
                    DataValue { variable: "other".into(), value: Value::Text("Wrong".into()) },
                ],
            });
            doc.variables.active = Some(0);
            *active = Some(text.id);
            doc.layers.push(badge);
            doc.layers.push(text);
            doc.layers.push(sibling);
            Ok(())
        })
        .unwrap();
        s
    }

    fn import(s: &mut Session) -> CardReview {
        s.import_plugin_for_review(&Card::guest().pack().unwrap()).unwrap();
        s.review_card(s.plugin_review.card_offer().unwrap()).unwrap()
    }

    fn values() -> Values {
        Values { headline: "Renée".into(), badge: false }
    }

    fn verify(doc: &Document, text: &str, badge: bool) {
        let layer = |name: &str| doc.layer(doc.variables.def(name).unwrap().layer).unwrap();
        assert_eq!(layer("show").visible, badge);
        for (name, expected) in [("name", text), ("other", "Sibling")] {
            let LayerContent::Text(t) = &layer(name).content else { panic!() };
            assert_eq!(t.text, expected);
        }
        assert_eq!(doc.variables.active, Some(0));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn missing_library_card_cannot_commit_an_earlier_private_preview() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("template.craftplugin");
        std::fs::write(&path, Card::guest().pack().unwrap()).unwrap();
        let catalog = super::super::library::Catalog::scan(folder.path(), || false).unwrap();
        let entry = &catalog.entries[0];
        let mut s = template();
        let history = s.active().unwrap().history.past_len();
        let review = s.import_package_entry(entry).unwrap().unwrap();
        assert!(!s.plugin_review_status().unwrap().enabled);
        let mut card = review.enable(&s, 1, 0).unwrap();
        card.preview(&s, &values()).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(s.import_package_entry(entry).is_err());
        assert!(s.plugin_review_status().is_none());
        assert!(card.apply(&mut s).is_err());
        verify(&s.active().unwrap().doc, "Old", true);
        assert_eq!(s.active().unwrap().history.past_len(), history);
    }

    #[test]
    fn private_preview_and_one_native_edit_survive_removal() {
        let mut s = template();
        assert!(s.is_enabled(super::super::ID));
        let review = import(&mut s);
        assert!(s.execute(super::super::ID, json!({})).is_err());
        assert!(review.enable(&s, 0, 1).is_err());
        let mut card = review.enable(&s, 1, 0).unwrap();
        let history = s.active().unwrap().history.past_len();
        let vars = s.active().unwrap().doc.variables.clone();
        let (_, preview) = card.preview(&s, &values()).unwrap();
        verify(&s.active().unwrap().doc, "Old", true);
        assert_eq!(s.active().unwrap().history.past_len(), history);
        card.apply(&mut s).unwrap();
        s.clear_plugin_review();
        let d = s.active().unwrap();
        assert_eq!(d.history.past_len(), history + 1);
        assert_eq!(d.doc.variables, vars);
        verify(&d.doc, "Renée", false);
        assert_eq!(preview, photocraft_compose::flatten(&d.doc).to_rgba8().pixels);
        assert!(preview.chunks_exact(4).any(|p| p[0] < 128), "the edited type should be rendered");
        s.execute("edit.undo", json!({})).unwrap();
        verify(&s.active().unwrap().doc, "Old", true);
        s.execute("edit.redo", json!({})).unwrap();
        let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
        verify(&photocraft_format::load_from_bytes(&bytes).unwrap(), "Renée", false);
    }

    #[test]
    fn stale_last_destination_or_reimport_never_creates_a_history_step() {
        for case in 0..6 {
            let mut s = template();
            let mut card = import(&mut s).enable(&s, 1, 0).unwrap();
            card.preview(&s, &values()).unwrap();
            let badge = card.target.badge.def.layer;
            match case {
                0 => {
                    import(&mut s);
                }
                1 => s.set_active_layer(Some(badge)),
                2 => {
                    s.execute("edit.undo", json!({})).unwrap();
                    s.execute("edit.redo", json!({})).unwrap();
                }
                _ => {
                    // Deliberately bypass the revision to exercise the independent binding checks.
                    let doc = std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut());
                    match case {
                        3 => doc.layer_mut(badge).unwrap().locks.all = true,
                        4 => doc.layer_mut(badge).unwrap().link_group = Some(7),
                        _ => doc.variables.defs.swap(0, 2),
                    }
                }
            }
            let history = s.active().unwrap().history.past_len();
            assert!(card.apply(&mut s).is_err());
            assert_eq!(s.active().unwrap().history.past_len(), history);
            verify(&s.active().unwrap().doc, "Old", true);
        }
    }

    #[test]
    fn cancelled_invalid_and_unchanged_previews_cannot_commit_an_older_proposal() {
        let mut s = template();
        let history = s.active().unwrap().history.past_len();
        for case in 0..3 {
            let mut card = import(&mut s).enable(&s, 1, 0).unwrap();
            card.preview(&s, &values()).unwrap();
            if case == 0 {
                card.grant.cancel();
            } else {
                let mut next = card.original().clone();
                if case == 1 {
                    next.headline = "猫".repeat(161);
                }
                assert!(card.preview(&s, &next).is_err());
            }
            assert!(card.apply(&mut s).is_err());
            assert_eq!(s.active().unwrap().history.past_len(), history);
            verify(&s.active().unwrap().doc, "Old", true);
        }
    }
}
