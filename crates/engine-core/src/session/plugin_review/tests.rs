use crate::Session;
use serde_json::json;
use std::sync::{Arc, atomic::AtomicBool};

fn selected() -> Session {
    let mut s = crate::session();
    s.execute("file.new", json!({"width":32,"height":24,"mode":"rgb","depth":8})).unwrap();
    s.execute("select.all", json!({})).unwrap();
    s
}

#[test]
fn switch_back_never_restores_an_offer_worker_or_late_result() {
    for pending in [true, false] {
        let mut s = selected();
        let first = s.plugin_document().clone();
        let mut enabled = s.import_bundled_grade().unwrap().enable(&s).unwrap();
        let job = enabled.start(&s, &json!({})).unwrap();
        let (job, result) = if pending { (Some(job), None) } else { (None, Some(job.render().unwrap())) };
        let revision = s.active().unwrap().revision;
        s.execute("file.new", json!({"width":32,"height":24})).unwrap();
        assert!(s.plugin_review_status().is_none());
        assert!(s.set_active(0));
        assert!(!Arc::ptr_eq(&first, s.plugin_document()));
        assert!(s.review_portrait().is_err());
        if let Some(job) = job {
            assert!(job.render().is_err());
        }
        let fresh = s.import_bundled_grade().unwrap();
        if let Some(result) = result {
            assert!(enabled.accept(&s, result).is_err());
        }
        assert!(enabled.controls(&s).is_err());
        assert!(fresh.enable(&s).is_ok());
        assert_eq!(s.active().unwrap().revision, revision);
    }
}

#[test]
fn only_closing_the_reviewed_tab_retires_it_even_if_the_same_file_returns() {
    let mut s = selected();
    s.execute("file.new", json!({"width":32,"height":24})).unwrap();
    s.execute("select.all", json!({})).unwrap();
    let review = s.import_bundled_portrait().unwrap();
    let current = s.plugin_document().clone();
    assert_eq!(s.move_document(1, 0), Some(0));
    assert!(s.set_active(0));
    assert!(!s.set_active(9));
    assert!(s.close(9).is_none());
    s.close(1).unwrap();
    assert!(Arc::ptr_eq(&current, s.plugin_document()));
    let mut enabled = review.enable(&s).unwrap();
    let job = enabled.start(&s, &json!({})).unwrap();
    let closed = s.close(0).unwrap();
    assert!(s.plugin_review_status().is_none());
    assert!(job.render().is_err());
    s.add_document((*closed.doc).clone(), None);
    assert!(enabled.controls(&s).is_err());
    assert!(s.plugin_review_status().is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn only_successful_revert_retires_the_review_in_place() {
    let mut s = selected();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.pcraft");
    let original = s.active().unwrap().doc.clone();
    let bytes = photocraft_format::save_to_bytes(&original, &Default::default()).unwrap();
    s.saved_to(path.to_string_lossy().into_owned());
    s.execute("layer.new.layer", json!({})).unwrap();
    let enabled = s.import_bundled_grade().unwrap().enable(&s).unwrap();
    let current = s.plugin_document().clone();
    assert!(s.execute("file.revert", json!({})).is_err());
    assert!(enabled.controls(&s).is_ok());
    std::fs::write(&path, bytes).unwrap();
    s.execute("file.revert", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.id, original.id);
    assert!(!s.active().unwrap().is_dirty());
    assert!(!Arc::ptr_eq(&current, s.plugin_document()));
    assert!(s.plugin_review_status().is_none());
    s.execute("edit.undo", json!({})).unwrap();
    assert!(enabled.controls(&s).is_err());
}

#[test]
fn match_results_cannot_cross_a_switch_but_applied_curves_survive() {
    use craft_plugin_review::tool::{Command, Tool};
    use photocraft_doc::{Adjustment, Layer, LayerContent, PixelFormat};
    use photocraft_raster::Surface;

    let mut s = crate::session();
    s.execute("file.new", json!({"width":96,"height":1,"mode":"rgb","depth":8})).unwrap();
    s.edit("Two ramps", |doc, active| {
        let id = active.unwrap();
        crate::extra_cmds::background_to_layer_for_mask(doc, id);
        doc.icc_profile = Some(craft_cms::Builtin::Srgb.profile().to_bytes());
        let mut target = Surface::new(PixelFormat::RGBA8);
        let mut reference = Surface::new(PixelFormat::RGBA8);
        let mut selection = Surface::new(PixelFormat::GRAY8);
        for x in 0..96 {
            let v = (x as f32 + 10.) / 160.;
            target.write_pixel(x, 0, &[v, v, v, 1.]);
            reference.write_pixel(x, 0, &[v + 0.2, v + 0.2, v + 0.2, 1.]);
            selection.write_pixel(x, 0, &[1.]);
        }
        doc.layer_mut(id).unwrap().content = LayerContent::Raster(target);
        doc.layers.insert(0, Layer::new("Reference", LayerContent::Raster(reference)));
        doc.selection = Some(selection);
        Ok(())
    })
    .unwrap();
    let bytes = Tool {
        schema: "craft.tool.1".into(),
        id: "studio.example.match".into(),
        title: "Match".into(),
        version: [1, 0, 0],
        command: Command::Match(Default::default()),
    }
    .pack()
    .unwrap();
    let enable = |s: &mut Session| {
        s.import_plugin_for_review(&bytes).unwrap();
        let mut review = s.review_matte().unwrap().unwrap();
        review.choose_match_reference(0).unwrap();
        review.enable(s).unwrap()
    };
    let mut stale = enable(&mut s);
    let late = stale.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    s.execute("file.new", json!({"width":8,"height":8})).unwrap();
    assert!(s.set_active(0));
    let mut fresh = enable(&mut s);
    assert!(stale.accept(&s, late).is_err());
    assert!(stale.apply(&mut s).is_err());
    let result = fresh.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    fresh.accept(&s, result).unwrap();
    fresh.apply(&mut s).unwrap();
    let revision = s.active().unwrap().revision;
    s.saved_to("match.pcraft".into());
    assert!(s.set_active(1));
    assert!(s.set_active(0));
    let state = s.active().unwrap();
    assert_eq!(state.revision, revision);
    assert!(!state.is_dirty());
    let saved = photocraft_format::save_to_bytes(&state.doc, &Default::default()).unwrap();
    let reopened = photocraft_format::load_from_bytes(&saved).unwrap();
    assert!(matches!(reopened.layers[2].content, LayerContent::Adjustment(Adjustment::Curves { .. })));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layers.len(), 2);
}
