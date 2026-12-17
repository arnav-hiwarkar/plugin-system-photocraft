pub mod removal;
use crate::Session;
use craft_plugin_review::{
    inspection::{Item, MAX_ITEMS, MAX_LABEL_BYTES, Report, Rules},
    library::Host,
    tool::{Command, Ticket, ToolGrant, ToolOffer},
};
use photocraft_doc::{DocId, Layer};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq)]
struct Target {
    document: DocId,
    active: u64,
    revision: craft_tracked::Revision,
}

impl Target {
    fn read(s: &Session) -> Result<Self, String> {
        if s.authorize.is_some() {
            return Err("Inspect the document directly in the editor.".into());
        }
        let d = s.active_tracked().ok_or("Open a document first.")?;
        Ok(Self { document: d.doc.id, active: s.active_generation(), revision: d.revision() })
    }
}

pub struct Review {
    target: Target,
    offer: ToolOffer,
    rules: Rules,
}

impl Session {
    pub fn review_inspection(&self) -> Result<Option<Review>, String> {
        if self.plugin_review.status().is_none_or(|s| s.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        let Command::Inspect(rules) = &offer.tool.command else { return Ok(None) };
        rules.validate()?;
        Ok(Some(Review { target: Target::read(self)?, rules: rules.clone(), offer }))
    }
}

impl Review {
    pub fn package(&self) -> &ToolOffer {
        &self.offer
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    pub fn document(&self) -> u64 {
        self.target.document.0
    }

    pub fn check(&self, s: &Session) -> Result<(), String> {
        if !self.offer.is_current(&s.plugin_review) || Target::read(s)? != self.target {
            return Err("The document or package changed. Review the package again.".into());
        }
        Ok(())
    }

    pub fn inspect(&self, s: &Session) -> Result<Job, String> {
        self.check(s)?;
        let grant = s.plugin_review.enable_tool(&self.offer, self.target)?;
        let ticket = grant.begin(&s.plugin_review, &self.target)?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        let layers = collect_layers(&doc.layers, || ticket.is_cancelled())?;
        Ok(Job { grant, ticket, layers, size: [doc.size.width, doc.size.height], rules: self.rules.clone() })
    }
}

struct Metadata {
    name: String,
    visible: bool,
    locked: bool,
}

fn collect_layers(roots: &[Layer], mut cancelled: impl FnMut() -> bool) -> Result<Vec<Metadata>, String> {
    let too_many = "Inspection supports up to 4,096 layers including groups.";
    if roots.len() > MAX_ITEMS {
        return Err(too_many.into());
    }
    let mut pending: Vec<_> = roots.iter().collect();
    let mut layers = Vec::new();
    let mut remaining = MAX_LABEL_BYTES;
    while let Some(layer) = pending.pop() {
        if cancelled() {
            return Err("Inspection stopped.".into());
        }
        let children = layer.children().unwrap_or_default();
        if children.len() > MAX_ITEMS - layers.len() - pending.len() - 1 {
            return Err(too_many.into());
        }
        pending.extend(children);
        remaining = remaining.checked_sub(layer.name.len()).ok_or("Layer names exceed the 4 MiB inspection limit.")?;
        let locks = &layer.locks;
        layers.push(Metadata {
            name: layer.name.clone(),
            visible: layer.visible,
            locked: locks.all || locks.artboard || locks.position || locks.pixels || locks.transparency,
        });
    }
    Ok(layers)
}

pub struct Job {
    grant: ToolGrant<Target>,
    ticket: Ticket,
    size: [u32; 2],
    layers: Vec<Metadata>,
    rules: Rules,
}

pub struct Pending {
    grant: ToolGrant<Target>,
    ticket: Ticket,
    results: Results,
}

pub struct Results {
    report: Report,
    size: [u32; 2],
    layers: Vec<Metadata>,
}

impl Job {
    pub fn run(self, stop: &AtomicBool) -> Result<Pending, String> {
        let cancelled = || stop.load(Ordering::Acquire) || self.ticket.is_cancelled();
        if cancelled() {
            return Err("Inspection stopped.".into());
        }
        let items: Vec<_> = self.layers.iter().map(|l| Item { label: &l.name, visible: l.visible, locked: l.locked }).collect();
        let report = self.rules.inspect(self.size, &items, cancelled)?;
        if cancelled() {
            return Err("Inspection stopped.".into());
        }
        Ok(Pending { grant: self.grant, ticket: self.ticket, results: Results { report, size: self.size, layers: self.layers } })
    }
}

impl Pending {
    pub fn accept(self, s: &Session) -> Result<Results, String> {
        self.grant.finish(&s.plugin_review, &Target::read(s)?, &self.ticket)?;
        Ok(self.results)
    }
}

impl Results {
    pub fn report(&self) -> &Report {
        &self.report
    }
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn label(&self, index: usize) -> Option<&str> {
        self.layers.get(index).map(|layer| layer.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_review::tool::Tool;
    use serde_json::json;

    fn image() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":8,"height":6,"mode":"rgb","depth":8})).unwrap();
        s
    }

    fn package(id: &str) -> Vec<u8> {
        Tool {
            schema: "craft.tool.1".into(),
            id: id.into(),
            version: [1, 0, 0],
            title: "Check layers".into(),
            command: Command::Inspect(Rules { locked: true, ..Rules::default() }),
        }
        .pack()
        .unwrap()
    }

    fn import(s: &mut Session) -> Review {
        s.import_plugin_for_review(&package("studio.example.inspection")).unwrap();
        s.review_inspection().unwrap().unwrap()
    }

    #[test]
    fn standalone_and_suite_consent_recheck_the_original_source() {
        use craft_plugin_review::{
            library::{Catalog, Route},
            suite::Suite,
        };
        let mut s = image();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("review.craftplugin");
        let bytes = package("studio.example.inspection");
        std::fs::write(&path, &bytes).unwrap();
        assert!(s.import_package_file(&path).unwrap().is_none());
        let standalone = s.review_inspection().unwrap().unwrap();
        let original_digest = standalone.package().status.digest.clone();
        let suite = Suite::build("studio.example.collection", "Collection", [1, 0, 0], &[bytes.clone(), package("studio.example.second")]).unwrap();
        std::fs::write(&path, suite).unwrap();
        assert!(standalone.inspect(&s).is_err());
        let catalog = Catalog::scan(folder.path(), || false).unwrap();
        let member = catalog.entries.iter().find(|entry| entry.descriptor.status.id == "studio.example.inspection").unwrap();
        assert_eq!(member.target(Host::PhotoCraft).unwrap().route, Route::Tool);
        assert!(s.import_package_entry(member).unwrap().is_none());
        let review = s.review_inspection().unwrap().unwrap();
        assert_eq!(review.package().status.digest, original_digest);
        let pending = review.inspect(&s).unwrap().run(&AtomicBool::new(false)).unwrap();
        let sibling = catalog.entries.iter().find(|entry| entry.descriptor.status.id == "studio.example.second").unwrap();
        assert!(s.import_package_entry(sibling).unwrap().is_none());
        let second = s.review_inspection().unwrap().unwrap();
        assert_ne!(second.package().status.digest, original_digest);
        assert_eq!(review.package().status.digest, original_digest);
        assert!(pending.accept(&s).is_err());
        assert!(s.import_package_entry(member).unwrap().is_none());
        let review = s.review_inspection().unwrap().unwrap();
        assert_eq!(review.package().status.digest, original_digest);
        review.inspect(&s).unwrap().run(&AtomicBool::new(false)).unwrap().accept(&s).unwrap();
        std::fs::write(&path, bytes).unwrap();
        assert!(review.inspect(&s).is_err());
    }

    #[test]
    fn switching_away_and_back_retires_the_offer() {
        let mut s = image();
        let review = import(&mut s);
        let original = s.active_index().unwrap();
        s.execute("file.new", json!({"width":8,"height":6,"mode":"rgb","depth":8})).unwrap();
        s.set_active(original);
        assert!(review.inspect(&s).is_err());
    }

    #[test]
    fn group_and_children_follow_panel_order_without_changing_document_or_history() {
        let mut s = image();
        let mut child = Layer::group("Private child", vec![]);
        child.locks.position = true;
        let mut group = Layer::group("Private group", vec![child]);
        group.visible = false;
        std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut()).layers.push(group);
        let before = s.active_tracked().unwrap().revision();
        let steps = s.active().unwrap().history.past_len();
        let review = import(&mut s);
        assert!(!s.plugin_review_status().unwrap().enabled);
        let results = review.inspect(&s).unwrap().run(&AtomicBool::new(false)).unwrap().accept(&s).unwrap();
        assert_eq!(results.label(0), Some("Private group"));
        assert_eq!(results.label(1), Some("Private child"));
        assert_eq!(results.report().checked, s.active().unwrap().doc.layers.len() + 1);
        assert_eq!(results.report().findings.iter().filter_map(|f| f.index).take(2).collect::<Vec<_>>(), [0, 1]);
        assert!(results.report().findings.iter().all(|f| !f.message.contains("Private")));
        assert_eq!(s.active_tracked().unwrap().revision(), before);
        assert_eq!(s.active().unwrap().history.past_len(), steps);
    }

    #[test]
    fn selection_reimport_and_unrecorded_writes_retire_private_work() {
        let mut s = image();
        let review = import(&mut s);
        s.execute("select.rect", json!({"x":1,"y":1,"width":2,"height":2})).unwrap();
        assert!(review.inspect(&s).is_err());
        let review = import(&mut s);
        let late = review.inspect(&s).unwrap().run(&AtomicBool::new(false)).unwrap();
        let active = s.active().unwrap().active_layer;
        s.active_mut().unwrap().set_active_layer(None);
        s.active_mut().unwrap().set_active_layer(active);
        assert!(late.accept(&s).is_err());
        let review = import(&mut s);
        let job = review.inspect(&s).unwrap();
        let fresh = import(&mut s);
        assert!(review.check(&s).is_err());
        assert!(job.run(&AtomicBool::new(false)).is_err());
        assert!(fresh.inspect(&s).unwrap().run(&AtomicBool::new(true)).is_err());
        let late = fresh.inspect(&s).unwrap().run(&AtomicBool::new(false)).unwrap();
        std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut()).layers.push(Layer::group("New", vec![]));
        assert!(late.accept(&s).is_err());
    }

    #[test]
    fn over_budget_metadata_fails_only_after_explicit_consent() {
        let mut s = image();
        let doc = std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut());
        doc.layers.push(Layer::group("x".repeat(MAX_LABEL_BYTES + 1), vec![]));
        let review = import(&mut s);
        assert!(review.inspect(&s).is_err());
        let children = (0..MAX_ITEMS).map(|_| Layer::group("Child", vec![])).collect();
        let doc = std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut());
        doc.layers = vec![Layer::group("Parent", children)].into();
        assert!(import(&mut s).inspect(&s).is_err());
    }
}
