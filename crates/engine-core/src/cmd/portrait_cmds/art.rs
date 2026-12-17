//! Desktop-only path exchange. No file name, file handle or geometry enters command parameters.
use crate::Session;
use craft_plugin_review::{
    art::{self, Affine, Art, Import, Origin},
    library::Host,
    tool::{Command, Ticket, ToolGrant, ToolOffer},
};
use photocraft_doc::{DocId, Document, Knot, LayerId, NamedPath, Path, PathOp, Subpath};
use photocraft_geom::Point;
use serde_json::json;
use std::{
    fs::File,
    io::{Read, Write},
    path::Path as FilePath,
};

#[derive(Clone, PartialEq)]
struct Stamp {
    id: DocId,
    document: String,
    canvas: [u32; 2],
    revision: u64,
    active: u64,
    layer_changes: u64,
    layer: Option<LayerId>,
    selected: Vec<LayerId>,
    selection: Option<u64>,
    generation: u64,
}

impl Stamp {
    fn read(s: &Session) -> Result<Self, String> {
        // Recheck the package menu’s raster locks even though only document paths can change.
        super::enabled(s)?;
        let d = s.active().ok_or("Open a document first.")?;
        let doc = &d.doc;
        if s.authorize.is_some() || doc.timeline.is_some() || s.color_restrict.is_some() || s.filter_mask_layer.is_some() {
            return Err("Use the editor directly on a still document in composite view.".into());
        }
        let canvas = [doc.size.width, doc.size.height];
        if !canvas.iter().all(|n| (1..=100_000).contains(n)) {
            return Err("Choose a canvas from 1 to 100000 pixels per side.".into());
        }
        Ok(Self {
            id: doc.id,
            document: doc.name.clone(),
            canvas,
            revision: d.revision,
            active: s.active_generation(),
            layer_changes: s.active_layer_changes(),
            layer: d.active_layer,
            selected: d.selected_layers().to_vec(),
            selection: doc.selection.as_ref().map(|m| m.generation()),
            generation: s.art_generation,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Work,
    Saved(usize),
}

impl Source {
    fn path(self, doc: &Document) -> Result<&Path, String> {
        match self {
            Self::Work => doc.work_path.as_ref(),
            Self::Saved(i) => doc.paths.get(i).filter(|p| p.symmetry.is_none()).map(|p| &p.path),
        }
        .ok_or_else(|| "Choose an existing work path or a plain saved path.".into())
    }
}

fn encode(path: &Path, canvas: [u32; 2]) -> Result<Vec<u8>, String> {
    if path.inverted || path.fill_rule != Default::default() || path.subpaths.iter().any(|p| p.op != PathOp::Combine) {
        return Err("Use non-inverted Combine outlines with the default fill rule.".into());
    }
    if path.subpaths.len() > art::MAX_SUBPATHS || path.subpaths.iter().map(|p| p.knots.len()).sum::<usize>() > art::MAX_KNOTS {
        return Err("Use at most 64 contours and 2048 knots.".into());
    }
    photocraft_vector::flatten::validate_path(path)?;
    let pair = |p: Point| [p.x, p.y];
    Art {
        schema: art::SCHEMA_ID.into(),
        origin: Origin::PhotoCraft,
        canvas,
        to_canvas: Affine::IDENTITY,
        subpaths: path
            .subpaths
            .iter()
            .map(|p| art::Subpath {
                closed: p.closed,
                knots: p
                    .knots
                    .iter()
                    .map(|k| art::Knot { anchor: pair(k.anchor), in_ctrl: pair(k.in_ctrl), out_ctrl: pair(k.out_ctrl), smooth: k.smooth })
                    .collect(),
            })
            .collect(),
    }
    .write()
}

fn native(input: &Import, placement: Affine) -> Result<Path, String> {
    let point = |[x, y]| Point::new(x, y);
    let path = Path::new(
        input
            .art()
            .mapped(placement)?
            .into_iter()
            .map(|p| Subpath {
                closed: p.closed,
                op: PathOp::Combine,
                knots: p
                    .knots
                    .into_iter()
                    .map(|k| Knot { anchor: point(k.anchor), in_ctrl: point(k.in_ctrl), out_ctrl: point(k.out_ctrl), smooth: k.smooth })
                    .collect(),
            })
            .collect(),
    );
    photocraft_vector::flatten::validate_path(&path)?;
    Ok(path)
}

fn fresh(doc: &Document) -> Result<String, String> {
    let mut used = doc.paths.iter().map(|p| p.name.as_str()).collect::<std::collections::HashSet<_>>();
    if let Some(clip) = &doc.clipping_path {
        used.insert(&clip.name);
    }
    (1..=used.len() + 1).map(|i| format!("Imported Path {i}")).find(|name| !used.contains(name.as_str())).ok_or_else(|| "No free path name.".into())
}

pub struct Review {
    offer: ToolOffer,
    stamp: Stamp,
    fit: bool,
    sources: Vec<(Source, String)>,
}

impl Session {
    pub fn review_art(&self) -> Result<Option<Review>, String> {
        if self.plugin_review.status().is_none_or(|s| s.schema != craft_plugin_review::tool::SCHEMA_ID) {
            return Ok(None);
        }
        let offer = self.plugin_review.tool_offer(Host::PhotoCraft)?;
        let Command::Art { fit } = &offer.tool.command else { return Ok(None) };
        let fit = *fit;
        let stamp = Stamp::read(self)?;
        let doc = &self.active().ok_or("Document closed.")?.doc;
        let mut sources = Vec::new();
        if doc.work_path.is_some() {
            sources.push((Source::Work, "Work Path".into()));
        }
        sources.extend(doc.paths.iter().enumerate().filter(|(_, p)| p.symmetry.is_none()).map(|(i, p)| (Source::Saved(i), format!("#{} · {}", i + 1, p.name))));
        Ok(Some(Review { offer, stamp, fit, sources }))
    }
}

impl Review {
    pub fn package(&self) -> &ToolOffer {
        &self.offer
    }
    pub fn sources(&self) -> &[(Source, String)] {
        &self.sources
    }
    pub fn fit(&self) -> bool {
        self.fit
    }
    pub fn document(&self) -> String {
        let d = &self.stamp;
        format!("{} #{} · revision {} · {} × {}", d.document, d.id.0, d.revision, d.canvas[0], d.canvas[1])
    }
    pub fn check(&self, s: &Session) -> Result<(), String> {
        if self.stamp != Stamp::read(s)? {
            return Err("Document or selection changed. Review the tool again.".into());
        }
        Ok(())
    }
    // Retire every outstanding preview before attempting any new source, including failed reads.
    fn start(&mut self, s: &mut Session) -> Result<ToolGrant<Stamp>, String> {
        self.check(s)?;
        s.art_generation = s.art_generation.wrapping_add(1);
        self.stamp.generation = s.art_generation;
        // Verify the package identity before any host file read.
        s.plugin_review.enable_tool(&self.offer, self.stamp.clone())
    }
    pub fn export(&mut self, s: &mut Session, source: Source) -> Result<Preview, String> {
        let grant = self.start(s)?;
        let doc = &s.active().ok_or("Document closed.")?.doc;
        let bytes = encode(source.path(doc)?, self.stamp.canvas)?;
        self.stage(s, grant, Art::read(&bytes)?, Operation::Export(source, bytes), Affine::IDENTITY)
    }
    pub fn import(&mut self, s: &mut Session, file: &FilePath) -> Result<Preview, String> {
        let grant = self.start(s)?;
        if !file.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err("Choose a regular local art file.".into());
        }
        let mut bytes = Vec::new();
        File::open(file).and_then(|f| f.take(art::MAX_BYTES as u64 + 1).read_to_end(&mut bytes)).map_err(|_| "Could not read the selected art file.")?;
        let input = Art::read(&bytes)?;
        let [w, h] = input.art().canvas;
        let [tw, th] = self.stamp.canvas;
        let placement = if self.fit { Affine([f64::from(tw) / f64::from(w), 0., 0., f64::from(th) / f64::from(h), 0., 0.]) } else { Affine::IDENTITY };
        let name = fresh(&s.active().ok_or("Document closed.")?.doc)?;
        self.stage(s, grant, input, Operation::Append(name), placement)
    }
    fn stage(&self, s: &Session, grant: ToolGrant<Stamp>, input: Import, operation: Operation, placement: Affine) -> Result<Preview, String> {
        let path = native(&input, placement)?;
        let ticket = grant.begin(&s.plugin_review, &self.stamp)?;
        Ok(Preview { grant, ticket, input, operation, placement, path, canvas: self.stamp.canvas })
    }
}

enum Operation {
    Export(Source, Vec<u8>),
    Append(String),
}

/// Non-cloneable proposal. The exact bytes, transforms and destination travel with one ticket.
pub struct Preview {
    grant: ToolGrant<Stamp>,
    ticket: Ticket,
    input: Import,
    operation: Operation,
    placement: Affine,
    path: Path,
    canvas: [u32; 2],
}

impl Preview {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn canvas(&self) -> [u32; 2] {
        self.canvas
    }
    pub fn digest(&self) -> &str {
        self.input.digest()
    }
    pub fn description(&self) -> String {
        let a = self.input.art();
        format!("{:?} · {} × {} · source {:?} · placement {:?}", a.origin, a.canvas[0], a.canvas[1], a.to_canvas.0, self.placement.0)
    }
    pub fn destination(&self) -> Option<&str> {
        match &self.operation {
            Operation::Append(name) => Some(name),
            _ => None,
        }
    }
    pub fn check(&self, s: &Session) -> Result<(), String> {
        self.grant.check(&s.plugin_review, &Stamp::read(s)?)
    }
    pub fn save(self, s: &Session, file: &FilePath) -> Result<(), String> {
        let Operation::Export(source, bytes) = self.operation else { return Err("Preview an export first.".into()) };
        let stamp = Stamp::read(s)?;
        self.grant.finish(&s.plugin_review, &stamp, &self.ticket)?;
        if encode(source.path(&s.active().ok_or("Document closed.")?.doc)?, stamp.canvas)? != bytes {
            return Err("Source changed. Preview again.".into());
        }
        let mut output = File::create_new(file).map_err(|_| "Choose a new writable file. Existing files cannot be replaced.")?;
        output.write_all(&bytes).and_then(|()| output.flush()).map_err(|_| "Write failed. The new file may be incomplete.".into())
    }
    pub fn apply(self, s: &mut Session) -> crate::Result<serde_json::Value> {
        if self.destination().is_none() {
            return Err(super::refuse("Preview an import first."));
        }
        s.art_apply = Some(Box::new(self));
        let result = s.execute(super::ID, json!({}));
        s.art_apply = None;
        result
    }
    pub(super) fn commit(self, s: &mut Session) -> crate::Result<serde_json::Value> {
        let Operation::Append(name) = self.operation else { return Err(super::refuse("Preview an import first.")) };
        let stamp = Stamp::read(s).map_err(super::refuse)?;
        self.grant.finish(&s.plugin_review, &stamp, &self.ticket).map_err(super::refuse)?;
        let doc = &s.active().ok_or_else(|| super::refuse("Document closed."))?.doc;
        if fresh(doc).map_err(super::refuse)? != name {
            return Err(super::refuse("Path name changed. Preview again."));
        }
        photocraft_vector::flatten::validate_path(&self.path).map_err(super::refuse)?;
        s.edit("Import Path", |doc, _| {
            doc.paths.push(NamedPath { name, path: self.path, psd_raw: None, symmetry: None });
            Ok(())
        })?;
        Ok(json!({"applied":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_plugin_review::tool::Tool;

    // Original synthetic contours, including unused open ends and a two-knot closed loop.
    fn outlines() -> Path {
        let mut open = Subpath::polyline(&[(2., 3.), (9., 5.)]);
        open.knots[0] = Knot::smooth(Point::new(2., 3.), Point::new(-1., 1.), Point::new(5., 5.));
        open.knots[1].in_ctrl = Point::new(8., -2.);
        open.knots[1].out_ctrl = Point::new(12., 7.);
        let mut closed = open.clone();
        closed.closed = true;
        Path::new(vec![open, closed])
    }
    fn package(fit: bool) -> Vec<u8> {
        Tool {
            schema: "craft.tool.1".into(),
            id: "studio.example.outlines".into(),
            title: "Outlines".into(),
            version: [1, 0, 0],
            command: Command::Art { fit },
        }
        .pack()
        .unwrap()
    }
    fn image() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":40,"height":30,"mode":"rgb"})).unwrap();
        s.edit("Original", |doc, _| {
            doc.work_path = Some(outlines());
            doc.paths.push(NamedPath {
                name: "Imported Path 1".into(),
                path: Path::new(vec![Subpath::polyline(&[(1., 1.), (2., 2.)])]),
                symmetry: None,
                psd_raw: None,
            });
            Ok(())
        })
        .unwrap();
        s
    }

    #[test]
    fn picker_export_and_library_import_are_distinct_and_round_trip_as_native_paths() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("outlines.craftplugin");
        let file = dir.path().join("outlines.json");
        std::fs::write(&tool, package(false)).unwrap();
        let mut s = image();
        assert!(s.import_package_file(&tool).unwrap().is_none());
        let mut review = s.review_art().unwrap().unwrap();
        let before = s.active().unwrap().history.past_len();
        let export = review.export(&mut s, Source::Work).unwrap();
        assert_eq!(export.path(), &outlines());
        assert!(export.destination().is_none());
        export.save(&s, &file).unwrap();
        let original = std::fs::read(&file).unwrap();
        let other = review.export(&mut s, Source::Saved(0)).unwrap();
        assert_ne!(other.path(), &outlines());
        assert!(other.save(&s, &file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), original);
        let catalog = super::super::library::Catalog::scan(dir.path(), || false).unwrap();
        assert!(s.import_package_entry(&catalog.entries[0]).unwrap().is_none());
        assert!(!s.plugin_review_status().unwrap().enabled);
        assert!(review.import(&mut s, &file).is_err());
        let preview = s.review_art().unwrap().unwrap().import(&mut s, &file).unwrap();
        assert_eq!(preview.digest(), Art::read(&original).unwrap().digest());
        assert_eq!(preview.path(), &outlines());
        assert!(s.execute(super::super::ID, json!({})).is_err());
        assert_eq!(s.active().unwrap().history.past_len(), before);
        std::fs::remove_file(file).unwrap();
        preview.apply(&mut s).unwrap();
        s.clear_plugin_review();
        let state = s.active().unwrap();
        assert_eq!(state.history.past_len(), before + 1);
        assert_eq!(state.doc.work_path.as_ref(), Some(&outlines()));
        assert_ne!(state.doc.paths[0].name, state.doc.paths[1].name);
        assert_eq!(state.doc.paths[1].path, outlines());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.paths.len(), 1);
        s.execute("edit.redo", json!({})).unwrap();
        let data = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
        let reopened = photocraft_format::load_from_bytes(&data).unwrap();
        assert_eq!(reopened.paths[1].path, outlines());
        assert!(reopened.paths[1].psd_raw.is_none() && reopened.paths[1].symmetry.is_none());
    }

    #[test]
    fn reflection_then_explicit_stretch_maps_absolute_handles_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("curve.json");
        let mut a = Art::read(&encode(&outlines(), [20, 10]).unwrap()).unwrap().art().clone();
        a.origin = Origin::EffectCraft;
        a.to_canvas = Affine([-1., 0., 1., 1., 5., -2.]);
        std::fs::write(&file, a.write().unwrap()).unwrap();
        let mut s = image();
        for (fit, x, y) in [(false, 1., 1.), (true, 2., 3.)] {
            s.import_plugin_for_review(&package(fit)).unwrap();
            let p = s.review_art().unwrap().unwrap().import(&mut s, &file).unwrap();
            let k = p.path().subpaths[0].knots[0];
            assert_eq!(k.anchor, Point::new(6. * x, y));
            assert_eq!(k.in_ctrl, Point::new(7. * x, -y));
            assert_eq!(k.out_ctrl, Point::new(5. * x, 3. * y));
            assert!(k.smooth);
        }
    }

    #[test]
    fn failed_read_replacement_cancel_and_stale_source_consume_authority() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("path.json");
        let mut s = image();
        s.import_plugin_for_review(&package(false)).unwrap();
        let mut r = s.review_art().unwrap().unwrap();
        r.export(&mut s, Source::Work).unwrap().save(&s, &file).unwrap();
        let first = r.import(&mut s, &file).unwrap();
        let second = r.import(&mut s, &file).unwrap();
        assert!(first.apply(&mut s).is_err());
        std::fs::write(&file, vec![b' '; art::MAX_BYTES + 1]).unwrap();
        assert!(r.import(&mut s, &file).is_err());
        assert!(second.apply(&mut s).is_err());
        let cancelled = r.export(&mut s, Source::Work).unwrap();
        s.clear_plugin_review();
        let target = dir.path().join("new.json");
        assert!(cancelled.save(&s, &target).is_err());
        s.import_plugin_for_review(&package(false)).unwrap();
        let stale = s.review_art().unwrap().unwrap().export(&mut s, Source::Work).unwrap();
        s.edit("Change", |doc, _| {
            doc.work_path = None;
            Ok(())
        })
        .unwrap();
        assert!(stale.save(&s, &target).is_err());
        assert!(!target.exists());
        assert_eq!(s.active().unwrap().doc.paths.len(), 1);
    }

    #[test]
    fn changing_the_receiving_document_rejects_the_entire_append() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("curve.json");
        std::fs::write(&file, encode(&outlines(), [40, 30]).unwrap()).unwrap();
        let mut s = image();
        s.import_plugin_for_review(&package(false)).unwrap();
        let proposal = s.review_art().unwrap().unwrap().import(&mut s, &file).unwrap();
        s.edit("Rename path", |doc, _| {
            doc.paths[0].name = proposal.destination().unwrap().to_owned();
            Ok(())
        })
        .unwrap();
        let before = s.active().unwrap().history.past_len();
        assert!(proposal.apply(&mut s).is_err());
        let state = s.active().unwrap();
        assert_eq!(state.history.past_len(), before);
        assert_eq!(state.doc.paths.len(), 1);
        assert_eq!(state.doc.work_path.as_ref(), Some(&outlines()));
    }

    #[test]
    fn unsupported_appearance_is_never_silently_flattened() {
        let mut path = outlines();
        path.inverted = true;
        assert!(encode(&path, [20, 10]).is_err());
        path.inverted = false;
        path.subpaths[1].op = PathOp::Subtract;
        assert!(encode(&path, [20, 10]).is_err());
    }
}
