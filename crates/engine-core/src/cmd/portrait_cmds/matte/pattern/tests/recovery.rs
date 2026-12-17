use super::*;
use craft_plugin_review::{library::Catalog, suite::Suite};

fn collection(sibling_version: u32) -> Vec<u8> {
    let sibling = revised("studio.example.other", [sibling_version, 0, 0]);
    Suite::build("studio.example.collection", "Collection", [1, 0, 0], &[sibling, package()]).unwrap()
}

#[test]
fn library_lookup_is_inert_and_refuses_changed_ambiguous_or_incompatible_sources() {
    let mut s = generated();
    s.clear_plugin_review();
    let saved = s.saved_pattern().unwrap().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let scan = || Catalog::scan(folder.path(), || false).unwrap();
    let path = folder.path().join("pattern.craftplugin");
    assert!(saved.library_entry(&scan()).unwrap_err().contains("missing"));
    std::fs::write(&path, revised(saved.package().0, [1, 0, 0])).unwrap();
    assert!(saved.library_entry(&scan()).unwrap_err().contains("differ"));
    std::fs::write(&path, package()).unwrap();
    let mut catalog = scan();
    let shown = saved.library_entry(&catalog).unwrap().clone();
    assert!(shown.suite.is_none());
    assert!(s.plugin_review_status().is_none());
    assert!(saved.recover_from_library(&mut s, &catalog, &shown).unwrap().regenerating_pattern());
    assert!(!s.plugin_review_status().unwrap().enabled);
    s.clear_plugin_review();
    catalog.entries[0].descriptor.contract.saved_schema = Some((craft_plugin_review::library::Host::PhotoCraft, 2));
    assert!(saved.library_entry(&catalog).is_err());
    std::fs::write(folder.path().join("collection.craftplugin"), collection(1)).unwrap();
    let duplicates = scan();
    assert!(saved.library_entry(&duplicates).unwrap_err().contains("duplicate"));
    assert!(saved.recover_from_library(&mut s, &duplicates, &shown).is_err());
    std::fs::write(&path, revised(saved.package().0, [1, 0, 0])).unwrap();
    assert!(saved.library_entry(&scan()).unwrap_err().contains("Conflicting"));
    assert!(s.plugin_review_status().is_none());
}

#[test]
fn reopened_pattern_recovers_only_the_exact_member_with_fresh_consent_and_one_undo() {
    let original = generated();
    let active = original.active().unwrap();
    let bytes = photocraft_format::save_to_bytes(&active.doc, &Default::default()).unwrap();
    let mut s = crate::session();
    s.add_document(photocraft_format::load_from_bytes(&bytes).unwrap(), None);
    s.set_active_layer(active.active_layer);
    let before = s.active().unwrap().doc.clone();
    let steps = s.active().unwrap().history.past_len();
    let saved = s.saved_pattern().unwrap().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("collection.craftplugin");
    std::fs::write(&path, collection(1)).unwrap();
    let catalog = Catalog::scan(folder.path(), || false).unwrap();
    let shown = saved.library_entry(&catalog).unwrap();
    assert!(shown.suite.is_some());
    assert_eq!(shown.descriptor.status.digest, saved.package().2);
    assert!(s.plugin_review_status().is_none());
    s.authorize = Some(|_, _| Ok(()));
    assert!(saved.recover_from_library(&mut s, &catalog, shown).is_err());
    s.authorize = None;
    assert!(s.plugin_review_status().is_none());
    let mut review = saved.recover_from_library(&mut s, &catalog, shown).unwrap();
    assert!(!s.plugin_review_status().unwrap().enabled);
    assert!(review.regenerating_pattern());
    assert_eq!(review.pattern_period(), Some([17, 11]));
    assert_eq!(review.pattern_controls(), Some((42, 0.25)));
    review.set_pattern_controls(123, 0.5).unwrap();
    let mut tool = review.enable(&s).unwrap();
    let output = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, output).unwrap();
    assert!(std::sync::Arc::ptr_eq(&before, &s.active().unwrap().doc));
    tool.apply(&mut s).unwrap();
    assert_eq!(s.active().unwrap().history.past_len(), steps + 1);
    assert_eq!(s.saved_pattern().unwrap().unwrap().settings(), ([17, 11], 123, 0.5));
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.saved_pattern().unwrap().unwrap() == saved);
    assert_eq!(s.active().unwrap().doc.channels, before.channels);
}

#[test]
fn swapping_only_a_sibling_expires_library_recovery_and_pending_pattern_edits() {
    let mut s = generated();
    let before = s.active().unwrap().doc.clone();
    let saved = s.saved_pattern().unwrap().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("collection.craftplugin");
    let original = collection(1);
    let replacement = collection(2);
    std::fs::write(&path, &original).unwrap();
    let catalog = Catalog::scan(folder.path(), || false).unwrap();
    let shown = saved.library_entry(&catalog).unwrap();
    std::fs::write(&path, &replacement).unwrap();
    let refreshed = Catalog::scan(folder.path(), || false).unwrap();
    assert!(saved.recover_from_library(&mut s, &refreshed, shown).is_err());
    assert!(saved.recover_from_library(&mut s, &catalog, shown).is_err());
    assert!(s.plugin_review_status().is_none());

    std::fs::write(&path, &original).unwrap();
    let review = saved.recover_from_library(&mut s, &catalog, shown).unwrap();
    std::fs::write(&path, &replacement).unwrap();
    assert!(review.enable(&s).is_err());
    std::fs::write(&path, &original).unwrap();
    let review = saved.recover_from_library(&mut s, &catalog, shown).unwrap();
    let mut tool = review.enable(&s).unwrap();
    let output = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, output).unwrap();
    std::fs::write(&path, &replacement).unwrap();
    assert!(tool.apply(&mut s).is_err());
    assert!(std::sync::Arc::ptr_eq(&before, &s.active().unwrap().doc));
}

#[test]
fn failed_explicit_recovery_invalidates_a_prior_preview_even_for_identical_bytes() {
    let mut s = generated();
    let saved = s.saved_pattern().unwrap().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let package = collection(1);
    std::fs::write(folder.path().join("first.craftplugin"), &package).unwrap();
    let original = Catalog::scan(folder.path(), || false).unwrap();
    let shown = saved.library_entry(&original).unwrap();
    let mut review = saved.recover_from_library(&mut s, &original, shown).unwrap();
    review.set_pattern_controls(77, 0.5).unwrap();
    let mut tool = review.enable(&s).unwrap();
    let output = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, output).unwrap();
    std::fs::write(folder.path().join("second.craftplugin"), &package).unwrap();
    let refreshed = Catalog::scan(folder.path(), || false).unwrap();
    assert!(saved.library_entry(&refreshed).is_err());
    assert!(s.plugin_review_status().is_some());
    assert!(saved.recover_from_library(&mut s, &refreshed, shown).is_err());
    assert!(s.plugin_review_status().is_none());
    assert!(tool.apply(&mut s).is_err());
    assert!(s.saved_pattern().unwrap().unwrap() == saved);
}
