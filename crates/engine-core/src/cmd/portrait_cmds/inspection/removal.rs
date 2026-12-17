use super::{Command, Host, Session, Target, Ticket, ToolGrant, ToolOffer};
use photocraft_doc::{BlendMode, Effects, Layer, LayerContent, LayerId, PixelFormat};
use photocraft_raster::Surface;
use std::collections::HashSet;

pub struct Review {
    offer: ToolOffer,
    target: Target,
    prefix: String,
}

impl Session {
    pub fn review_empty_layer(&self) -> Result<Option<Review>, String> {
        if self.plugin_review.status().is_none_or(|s| s.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        let Command::RemoveEmptyLayer { prefix } = &offer.tool.command else { return Ok(None) };
        offer.tool.validate()?;
        Ok(Some(Review { target: Target::read(self)?, prefix: prefix.clone(), offer }))
    }
}

#[derive(PartialEq)]
pub struct Choice {
    id: LayerId,
    name: String,
    row: usize,
}

impl Choice {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn row(&self) -> usize {
        self.row
    }
    pub fn id(&self) -> u64 {
        self.id.0
    }
}

pub struct Choices {
    grant: ToolGrant<Target>,
    items: Vec<Choice>,
    count: usize,
}

pub struct Preview {
    grant: ToolGrant<Target>,
    ticket: Ticket,
    choice: Choice,
    count: usize,
}

impl Review {
    pub fn package(&self) -> &ToolOffer {
        &self.offer
    }
    pub fn document(&self) -> u64 {
        self.target.document.0
    }
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn check(&self, s: &Session) -> Result<(), String> {
        if !self.offer.is_current(&s.plugin_review) || Target::read(s)? != self.target {
            return Err("Document or package changed. Review again.".into());
        }
        Ok(())
    }

    pub fn allow(&self, s: &Session) -> Result<Choices, String> {
        self.check(s)?;
        let grant = s.plugin_review.enable_tool(&self.offer, self.target)?;
        let items = candidates(s, &self.prefix)?;
        if items.is_empty() {
            return Err("No eligible empty layers. Keep another layer active and check the prefix and locks.".into());
        }
        Ok(Choices { grant, items, count: s.active().ok_or("Document closed.")?.doc.layers.len() })
    }
}

impl Choices {
    pub fn items(&self) -> &[Choice] {
        &self.items
    }

    pub fn preview(self, s: &Session, index: usize) -> Result<Preview, String> {
        let choice = self.items.into_iter().nth(index).ok_or("Choose one empty layer.")?;
        let ticket = self.grant.begin(&s.plugin_review, &Target::read(s)?)?;
        Ok(Preview { grant: self.grant, ticket, choice, count: self.count })
    }
}

impl Preview {
    pub fn choice(&self) -> &Choice {
        &self.choice
    }
    pub fn count(&self) -> usize {
        self.count
    }

    pub fn confirm(self, s: &mut Session, review: &Review) -> Result<(), String> {
        let id = self.choice().id;
        review.check(s)?;
        self.grant.finish(&s.plugin_review, &Target::read(s)?, &self.ticket)?;
        let fresh = review.allow(s)?;
        if fresh.count != self.count || !fresh.items.contains(&self.choice) {
            return Err("Layer choices changed. Review again.".into());
        }
        s.edit("Remove Empty Layer", |doc, _| {
            doc.remove(id).ok_or(crate::EngineError::NoLayer(id))?;
            Ok(())
        })
        .map_err(|e| e.to_string())
    }
}

fn candidates(s: &Session, prefix: &str) -> Result<Vec<Choice>, String> {
    let st = s.active().ok_or("Document closed.")?;
    let d = &st.doc;
    let active = st.active_layer.ok_or("Select one layer to keep.")?;
    if !(2..=256).contains(&d.layers.len())
        || st.selection() != [active]
        || st.layer_anchor.is_some_and(|id| id != active)
        || st.source_read_only
        || st.floating.is_some()
        || st.show_only.is_some()
        || !st.isolated_layers.is_empty()
        || !st.fx_collapsed.is_empty()
        || st.channel_view != Default::default()
        || s.coalesce_request.is_some()
        || st.history.max_states == 0
        || s.action_history.is_some()
        || s.live_commit.is_some()
        || !s.smart_links.is_empty()
        || s.filter_mask_layer.is_some()
        || s.color_restrict.is_some()
        || s.recording.batch_depth != 0
        || s.recording.script_depth != 0
        || s.recording.target.is_some()
        || s.recording.playing != 0
        || s.type_tool_working_layer
        || d.color_indices.is_some()
        || d.metadata != Default::default()
        || d.timeline.is_some()
        || !d.slices.is_empty()
        || !d.variables.defs.is_empty()
        || !d.variables.data_sets.is_empty()
        || d.variables.active.is_some()
        || !d.layer_comps.is_empty()
        || d.last_document_state.is_some()
        || d.last_applied_comp.is_some()
        || d.quick_mask.is_some()
    {
        return Err("Use a writable document with 2–256 flat raster layers, one selected layer and no layer references or imported metadata.".into());
    }
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for (i, layer) in d.layers.iter().rev().enumerate() {
        if !seen.insert(layer.id)
            || layer.name.len() > 256
            || !matches!(layer.content, LayerContent::Raster(_))
            || layer.clipped
            || layer.link_group.is_some()
            || layer.frame.is_some()
            || layer.video.is_some()
            || !layer.psd_blocks.is_empty()
            || layer.psd_id.is_some()
            || layer.psd_rect.is_some()
            || layer.xmp.is_some()
            || layer.mask.is_some()
            || layer.vector_mask.is_some()
            || layer.effects != (Effects { enabled: true, ..Default::default() })
        {
            return Err("Use plain raster layers with short names, no clipping, links, masks, effects or imported layer data.".into());
        }
        if i + 1 < d.layers.len()
            && layer.id != active
            && layer.name.starts_with(prefix)
            && !layer.name.chars().any(char::is_control)
            && empty(layer, d.pixel_format())
        {
            items.push(Choice { id: layer.id, name: layer.name.clone(), row: i + 1 });
        }
    }
    if !seen.contains(&active) {
        return Err("Select an existing layer to keep.".into());
    }
    Ok(items)
}

fn empty(l: &Layer, format: PixelFormat) -> bool {
    l.visible
        && l.locks == Default::default()
        && l.blend == BlendMode::Normal
        && l.opacity == 1.0
        && l.fill_opacity == 1.0
        && l.label == Default::default()
        && l.fill_cache.is_none()
        && l.excluded_channels == 0
        && l.blend_if == Default::default()
        && l.advanced == Default::default()
        && matches!(&l.content, LayerContent::Raster(surface) if surface.tile_count() == 0 && surface == &Surface::new(format))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_review::tool::Tool;
    use serde_json::json;
    use std::sync::Arc;

    fn package() -> Vec<u8> {
        Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.empty".into(),
            version: [1, 0, 0],
            title: "Remove one empty layer".into(),
            command: Command::RemoveEmptyLayer { prefix: "Draft ·".into() },
        }
        .pack()
        .unwrap()
    }

    fn image() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":8,"height":6,"mode":"rgb","depth":8})).unwrap();
        s.execute("layer.new.layer", json!({"name":"Draft · private"})).unwrap();
        s.execute("layer.new.layer", json!({"name":"Keep"})).unwrap();
        s
    }

    fn import(s: &mut Session) -> Review {
        s.import_plugin_for_review(&package()).unwrap();
        assert!(s.review_inspection().unwrap().is_none());
        s.review_empty_layer().unwrap().unwrap()
    }

    #[test]
    fn only_the_chosen_duplicate_is_removed_and_undo_restores_the_document() {
        let mut s = image();
        s.execute("layer.new.layer", json!({"name":"Draft · private"})).unwrap();
        s.execute("layer.new.layer", json!({"name":"Draft · selected"})).unwrap();
        s.execute("select.rect", json!({"x":1,"y":1,"width":2,"height":2})).unwrap();
        let st = s.active().unwrap();
        let before = st.doc.clone();
        let selected = st.selection().to_vec();
        let steps = st.history.past_len();
        let review = import(&mut s);
        let choices = review.allow(&s).unwrap();
        assert_eq!(choices.items().len(), 2);
        let preview = choices.preview(&s, 1).unwrap();
        assert_eq!(preview.choice().row(), 4);
        assert_eq!(s.active().unwrap().doc, before);
        assert_eq!(s.active().unwrap().history.past_len(), steps);
        let mut expected = (*before).clone();
        expected.remove(preview.choice().id).unwrap();
        preview.confirm(&mut s, &review).unwrap();
        let st = s.active().unwrap();
        assert_eq!(*st.doc, expected);
        assert_eq!(st.selection(), selected);
        assert_eq!(st.active_layer, selected.first().copied());
        assert_eq!(st.history.past_len(), steps + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc, before);
    }

    #[test]
    fn references_metadata_manual_content_hidden_color_and_excess_names_are_ineligible() {
        let edits: &[fn(&mut Layer)] = &[
            |l| l.locks.position = true,
            |l| l.clipped = true,
            |l| l.link_group = Some(1),
            |l| l.mask = Some(photocraft_doc::LayerMask::reveal_all()),
            |l| l.xmp = Some("private".into()),
            |l| l.opacity = 0.5,
            |l| l.name = "draft · private".into(),
            |l| l.name.push_str(&"x".repeat(256)),
            |l| *l = Layer::group("Draft · group", vec![]),
            |l| {
                if let LayerContent::Raster(p) = &mut l.content {
                    p.write_pixel(-1, 0, &[1., 0., 0., 0.]);
                }
            },
            |l| {
                if let LayerContent::Raster(p) = &mut l.content {
                    p.write_pixel(0, 0, &[1.; 4]);
                }
            },
            |l| {
                if let LayerContent::Raster(p) = &mut l.content {
                    *p = Surface::with_default(p.format(), &[1., 0., 0., 0.]);
                }
            },
        ];
        for edit in edits {
            let mut s = image();
            let d = Arc::make_mut(s.active_mut().unwrap().doc_mut());
            let target = d.layers.iter_mut().find(|l| l.name.starts_with("Draft")).unwrap();
            edit(target);
            let review = import(&mut s);
            assert!(review.allow(&s).is_err());
        }
    }

    #[test]
    fn a_slice_reference_or_excess_layer_count_blocks_review_after_consent() {
        let mut s = image();
        let d = Arc::make_mut(s.active_mut().unwrap().doc_mut());
        let id = d.layers.iter().find(|l| l.name.starts_with("Draft")).unwrap().id;
        d.slices.list.push(photocraft_doc::Slice { layer: Some(id), ..Default::default() });
        assert!(import(&mut s).allow(&s).is_err());
        let d = Arc::make_mut(s.active_mut().unwrap().doc_mut());
        d.slices.list.clear();
        let format = d.pixel_format();
        for _ in d.layers.len()..257 {
            d.layers.push(Layer::raster("Keep", format));
        }
        assert!(import(&mut s).allow(&s).is_err());
    }

    #[test]
    fn automation_reimport_selection_and_late_locks_reject_confirmation() {
        for change in 0..4 {
            let mut s = image();
            let review = import(&mut s);
            let preview = review.allow(&s).unwrap().preview(&s, 0).unwrap();
            match change {
                0 => s.authorize = Some(|_, _| Ok(())),
                1 => {
                    import(&mut s);
                }
                2 => {
                    s.execute("select.rect", json!({"x":1,"y":1,"width":2,"height":2})).unwrap();
                }
                _ => Arc::make_mut(s.active_mut().unwrap().doc_mut()).layer_mut(preview.choice().id).unwrap().locks.all = true,
            }
            let before = s.active().unwrap().doc.clone();
            assert!(preview.confirm(&mut s, &review).is_err());
            assert_eq!(s.active().unwrap().doc, before);
        }
    }

    #[test]
    fn replacing_the_package_after_preview_leaves_history_untouched() {
        let mut s = image();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.craftplugin");
        std::fs::write(&path, package()).unwrap();
        s.import_package_file(&path).unwrap();
        let review = s.review_empty_layer().unwrap().unwrap();
        let preview = review.allow(&s).unwrap().preview(&s, 0).unwrap();
        let steps = s.active().unwrap().history.past_len();
        std::fs::write(path, b"changed").unwrap();
        assert!(preview.confirm(&mut s, &review).is_err());
        assert_eq!(s.active().unwrap().history.past_len(), steps);
    }
}
