//! Consent binds one immutable layout to a canvas or the active selection.
use crate::Session;
use craft_plugin_review::{
    field::guides::{Bounds, Guides, MAX_EXISTING, Positions},
    library::Host,
    tool::{Command, Ticket, ToolGrant, ToolOffer},
};
use photocraft_doc::{DocId, PixelFormat};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Canvas,
    Selection,
}

#[derive(Clone, PartialEq)]
struct Stamp {
    id: DocId,
    revision: u64,
    active: u64,
    size: [u32; 2],
    selection: Option<u64>,
}

impl Stamp {
    fn read(s: &Session) -> Result<Self, String> {
        let d = s.active().ok_or("Open a document first.")?;
        if s.authorize.is_some() || d.doc.quick_mask.is_some() || crate::float_cmds::floating(d).is_some() {
            return Err("Review guides directly in the editor after leaving Quick Mask and dropping floating selections.".into());
        }
        if !(1..=300_000).contains(&d.doc.size.width) || !(1..=300_000).contains(&d.doc.size.height) {
            return Err("Use a canvas of 1 to 300000 pixels per side.".into());
        }
        let guides = &d.doc.guides;
        if guides.vertical.len().saturating_add(guides.horizontal.len()) > MAX_EXISTING {
            return Err("Too many guides to compare.".into());
        }
        Ok(Self {
            id: d.doc.id,
            revision: d.revision,
            active: s.active_generation(),
            size: [d.doc.size.width, d.doc.size.height],
            selection: d.doc.selection.as_ref().map(Surface::generation),
        })
    }
}

pub struct Review {
    offer: ToolOffer,
    stamp: Stamp,
    layout: Guides,
}

impl Session {
    pub fn review_guides(&self) -> Result<Option<Review>, String> {
        if self.plugin_review.status().is_none_or(|s| s.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        let Command::Guides(layout) = &offer.tool.command else { return Ok(None) };
        layout.validate()?;
        Ok(Some(Review { layout: layout.clone(), offer, stamp: Stamp::read(self)? }))
    }
}

impl Review {
    pub fn document(&self) -> String {
        format!("#{} · revision {}", self.stamp.id.0, self.stamp.revision)
    }
    pub fn package(&self) -> &ToolOffer {
        &self.offer
    }
    pub fn layout(&self) -> &Guides {
        &self.layout
    }
    pub fn size(&self) -> [u32; 2] {
        self.stamp.size
    }
    pub fn has_selection(&self) -> bool {
        self.stamp.selection.is_some()
    }

    pub fn enable(&self, s: &Session, target: Target) -> Result<Enabled, String> {
        let stamp = Stamp::read(s)?;
        if stamp != self.stamp {
            return Err("Document changed. Import again.".into());
        }
        if target == Target::Selection {
            let doc = &s.active().ok_or("Document closed.")?.doc;
            let mask = doc.selection.as_ref().ok_or("Make a selection first.")?;
            if mask.format() != PixelFormat::GRAY8 || doc.size.width.saturating_mul(doc.size.height) > 16_777_216 {
                return Err("Use an 8-bit selection on a canvas up to 16 megapixels.".into());
            }
        }
        let grant = s.plugin_review.enable_tool(&self.offer, (stamp, target))?;
        Ok(Enabled { grant, target, layout: self.layout.clone(), pending: None, result: None })
    }
}

pub struct Enabled {
    grant: ToolGrant<(Stamp, Target)>,
    target: Target,
    layout: Guides,
    pending: Option<Arc<AtomicBool>>,
    result: Option<Preview>,
}

pub struct Job {
    ticket: Ticket,
    stop: Arc<AtomicBool>,
    layout: Guides,
    stamp: Stamp,
    existing: Positions,
    mask: Option<Surface>,
}

pub struct Preview {
    ticket: Ticket,
    stop: Arc<AtomicBool>,
    existing: Positions,
    additions: Positions,
    bounds: Option<Bounds>,
}

impl Preview {
    pub fn existing(&self) -> &Positions {
        &self.existing
    }
    fn check_positions(&self, s: &Session) -> Result<(), String> {
        let guides = &s.active().ok_or("Document closed.")?.doc.guides;
        if self.existing.vertical != guides.vertical || self.existing.horizontal != guides.horizontal {
            return Err("Guides changed. Review again.".into());
        }
        Ok(())
    }
    pub fn additions(&self) -> &Positions {
        &self.additions
    }
    pub fn bounds(&self) -> Option<Bounds> {
        self.bounds
    }
}

impl Job {
    pub fn render(self, interrupt: &AtomicBool) -> Result<Preview, String> {
        let stopped = || interrupt.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) || self.ticket.is_cancelled();
        let [w, h] = self.stamp.size;
        // Scan only canvas pixels. A partially off-canvas tile can contain unrelated coverage.
        let bounds = if let Some(mask) = &self.mask {
            let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
            for y in 0..h {
                if stopped() {
                    return Err("Guide preview stopped.".into());
                }
                let row = mask.try_read_region(Rect::new(0, y as i32, w as i32, y as i32 + 1)).map_err(|_| "Cannot read selection.")?;
                if let Some(x) = row.iter().position(|&v| v > 0.) {
                    left = left.min(x as u32);
                    right = right.max(row.iter().rposition(|&v| v > 0.).unwrap_or(x) as u32 + 1);
                    top = top.min(y);
                    bottom = y + 1;
                }
            }
            if bottom == 0 {
                return Err("Select pixels inside the canvas.".into());
            }
            Some(Bounds { left: left.into(), right: right.into(), top: top.into(), bottom: bottom.into() })
        } else {
            None
        };
        let additions = self.layout.plan(w, h, bounds, &self.existing, stopped)?;
        let count = additions.vertical.len() + additions.horizontal.len();
        if count == 0 {
            return Err("All guides are already present.".into());
        }
        if count + self.existing.vertical.len() + self.existing.horizontal.len() > MAX_EXISTING {
            return Err("This layout would exceed 16000 guides.".into());
        }
        Ok(Preview { existing: self.existing, ticket: self.ticket, stop: self.stop, additions, bounds })
    }
}

impl Enabled {
    pub fn check(&self, s: &Session) -> Result<(), String> {
        self.grant.check(&s.plugin_review, &(Stamp::read(s)?, self.target))
    }
    pub fn invalidate(&mut self) {
        self.result = None;
        if let Some(stop) = self.pending.take() {
            stop.store(true, Ordering::Release)
        }
    }
    pub fn start(&mut self, s: &Session) -> Result<Job, String> {
        self.invalidate();
        let current = (Stamp::read(s)?, self.target);
        let ticket = self.grant.begin(&s.plugin_review, &current)?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        let existing = Positions { vertical: doc.guides.vertical.clone(), horizontal: doc.guides.horizontal.clone() };
        let mask = match self.target {
            Target::Canvas => None,
            Target::Selection => Some(doc.selection.as_ref().ok_or("Selection cleared.")?.snapshot_tiles(doc.bounds())),
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.pending = Some(stop.clone());
        Ok(Job { existing, ticket, stop, layout: self.layout.clone(), stamp: current.0, mask })
    }
    pub fn accept(&mut self, s: &Session, result: Preview) -> Result<(), String> {
        self.check(s)?;
        if result.ticket.is_cancelled() || self.pending.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &result.stop)) {
            return Err("Discarded guide preview.".into());
        }
        result.check_positions(s)?;
        self.pending = None;
        self.result = Some(result);
        Ok(())
    }
    pub fn preview(&self) -> Option<&Preview> {
        self.result.as_ref()
    }
    pub fn apply(self, s: &mut Session) -> crate::Result<serde_json::Value> {
        if self.result.is_none() {
            return Err(super::refuse("Preview guides first."));
        }
        s.guide_apply = Some(Box::new(self));
        let result = s.execute(super::ID, json!({}));
        s.guide_apply = None;
        result
    }
    pub(super) fn commit(self, s: &mut Session) -> crate::Result<serde_json::Value> {
        let result = self.result.ok_or_else(|| super::refuse("Preview guides first."))?;
        let current = (Stamp::read(s).map_err(super::refuse)?, self.target);
        result.check_positions(s).map_err(super::refuse)?;
        self.grant.finish(&s.plugin_review, &current, &result.ticket).map_err(super::refuse)?;
        let Positions { vertical, horizontal } = result.additions;
        s.edit("Add Layout Guides", move |doc, _| {
            let summary = json!({"vertical":vertical.len(),"horizontal":horizontal.len()});
            doc.guides.vertical.extend(vertical);
            doc.guides.horizontal.extend(horizontal);
            Ok(summary)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_review::tool::Tool;

    fn image() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":60,"mode":"rgb","depth":8})).unwrap();
        s
    }
    fn package() -> Vec<u8> {
        Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.layout".into(),
            version: [1, 0, 0],
            title: "Layout".into(),
            command: Command::Guides(Guides {
                columns: 2,
                rows: 1,
                column_gutter_px: 0.,
                row_gutter_px: 0.,
                margins_px: Default::default(),
                baseline: None,
                action_safe_percent: None,
                title_safe_percent: None,
            }),
        }
        .pack()
        .unwrap()
    }
    fn import(s: &mut Session) -> Review {
        s.import_plugin_for_review(&package()).unwrap();
        s.review_guides().unwrap().unwrap()
    }
    fn render(s: &Session, tool: &mut Enabled) -> Preview {
        tool.start(s).unwrap().render(&AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn selection_adds_only_missing_edges_and_round_trips_one_edit() {
        let mut s = image();
        s.execute("select.rect", json!({"x":10,"y":5,"width":41,"height":20})).unwrap();
        s.execute("view.newGuide", json!({"orientation":"vertical","position":10.005,"color":"#ff00ff"})).unwrap();
        let before = s.active().unwrap().doc.guides.clone();
        let steps = s.active().unwrap().history.past_len();
        let review = import(&mut s);
        assert!(!s.plugin_review_status().unwrap().enabled);
        let mut canvas = review.enable(&s, Target::Canvas).unwrap();
        assert_eq!(render(&s, &mut canvas).additions.vertical, [0., 50., 100.]);
        let mut tool = review.enable(&s, Target::Selection).unwrap();
        let result = render(&s, &mut tool);
        assert_eq!(result.additions.vertical, [30.5, 51.]);
        assert_eq!(result.additions.horizontal, [5., 25.]);
        tool.accept(&s, result).unwrap();
        assert_eq!(s.active().unwrap().doc.guides, before);
        tool.apply(&mut s).unwrap();
        assert_eq!(s.active().unwrap().history.past_len(), steps + 1);
        s.clear_plugin_review();
        let doc = &s.active().unwrap().doc;
        assert_eq!(doc.guides.colors, before.colors);
        let bytes = photocraft_format::save_to_bytes(doc, &Default::default()).unwrap();
        let saved = photocraft_format::load_from_bytes(&bytes).unwrap().guides;
        assert_eq!(saved, doc.guides);
        let mut duplicate = import(&mut s).enable(&s, Target::Selection).unwrap();
        assert!(duplicate.start(&s).unwrap().render(&AtomicBool::new(false)).is_err());
        assert!(duplicate.apply(&mut s).is_err());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.guides, before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.guides, saved);
    }

    #[test]
    fn absent_selection_cancel_replacement_and_reimport_never_apply() {
        let mut s = image();
        let review = import(&mut s);
        assert!(review.enable(&s, Target::Selection).is_err());
        let mut tool = review.enable(&s, Target::Canvas).unwrap();
        assert!(tool.start(&s).unwrap().render(&AtomicBool::new(true)).is_err());
        let late = render(&s, &mut tool);
        tool.invalidate();
        assert!(tool.accept(&s, late).is_err());
        let old = render(&s, &mut tool);
        let latest = render(&s, &mut tool);
        assert!(tool.accept(&s, old).is_err());
        tool.accept(&s, latest).unwrap();
        import(&mut s);
        assert!(tool.apply(&mut s).is_err());
        assert!(s.active().unwrap().doc.guides.vertical.is_empty());
    }

    #[test]
    fn changed_selection_or_native_guides_invalidate_review() {
        let mut s = image();
        let review = import(&mut s);
        s.execute("select.rect", json!({"x":1,"y":2,"width":20,"height":10})).unwrap();
        assert!(review.enable(&s, Target::Canvas).is_err());
        let mut tool = import(&mut s).enable(&s, Target::Selection).unwrap();
        let result = render(&s, &mut tool);
        tool.accept(&s, result).unwrap();
        s.execute("view.newGuide", json!({"orientation":"vertical","position":7})).unwrap();
        assert!(tool.apply(&mut s).is_err());
        assert_eq!(s.active().unwrap().doc.guides.vertical, [7.]);
        assert!(s.active().unwrap().doc.guides.horizontal.is_empty());
    }
}
