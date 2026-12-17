use super::*;
use craft_plugin_review::{library::Catalog, suite::Suite};

fn collection(sibling_version: u32) -> Vec<u8> {
    let sibling = revised("studio.example.other", [sibling_version, 0, 0]);
    Suite::build("studio.example.collection", "Collection", [1, 0, 0], &[sibling, package()]).unwrap()
}

fn reopen(s: &mut Session) {
    let name = "pattern.pcraft";
    let (bytes, _) = crate::file_cmds::encode(&s.active().unwrap().doc, name, None).unwrap();
    let closed = s.close(0).unwrap();
    crate::file_cmds::open_bytes_as(s, name, &bytes, None, None).unwrap();
    s.set_active_layer(closed.active_layer);
    assert!(s.plugin_review_status().is_none());
    assert!(s.review_matte().unwrap().is_none());
    let before = closed.doc.layer(closed.active_layer.unwrap()).unwrap();
    let after = crate::active_layer_of(s).unwrap();
    assert_eq!(after.xmp, before.xmp);
    assert_eq!(after.surface(), before.surface());
    assert_eq!(s.active().unwrap().doc.channels, closed.doc.channels);
}

#[test]
fn native_resave_keeps_missing_and_unrecognized_recipes_inert() {
    let mut s = generated();
    let packet = crate::active_layer_of(&s).unwrap().xmp.clone().unwrap();
    let mut future = packet.replace(r#""schema":1"#, r#""schema":2,"future":{"blend":true}"#);
    let at = future.find(r#""future""#).unwrap();
    future.insert_str(at, &" ".repeat(4096 - future.len()));
    let mut oversized = future.clone();
    oversized.insert(at, ' ');
    for (metadata, newer) in [
        (None, false),
        (Some(future), true),
        (Some(oversized), false),
        (Some(packet.replace(r#""schema":1"#, r#""schema":1,"extra":true"#)), false),
        (Some(packet.replace(r#""schema":1"#, r#""schema":0"#)), false),
    ] {
        s.edit("Change recipe", |doc, active| {
            doc.layer_mut(active.unwrap()).unwrap().xmp = metadata.clone().map(Into::into);
            Ok(())
        })
        .unwrap();
        reopen(&mut s);
        if metadata.is_some() {
            let reason = s.saved_pattern().unwrap().err().unwrap();
            assert_eq!(reason.contains("newer"), newer);
        } else {
            assert!(s.saved_pattern().is_none());
        }
        s.import_plugin_for_review(&package()).unwrap();
        assert!(s.review_matte().unwrap().unwrap().set_pattern_regeneration(true).is_err());
        assert!(!s.plugin_review_status().unwrap().enabled);
        s.edit("Rename layer", |doc, active| {
            doc.layer_mut(active.unwrap()).unwrap().name.push('!');
            Ok(())
        })
        .unwrap();
        reopen(&mut s);
        assert_eq!(crate::active_layer_of(&s).unwrap().xmp.as_deref(), metadata.as_deref());
    }
}

#[test]
fn incompatible_recipe_cannot_offer_recovery_after_reopening() {
    let mut s = generated();
    let packet = crate::active_layer_of(&s).unwrap().xmp.clone().unwrap();
    let saved = s.saved_pattern().unwrap().unwrap();
    for metadata in [
        packet.replace(saved.package().0, "invalid..id"),
        packet.replace(saved.package().2, &"A".repeat(64)),
        packet.replace(r#""space":"srgb""#, r#""space":"linear-srgb""#),
        packet.replace(r#""canvas":[34,22]"#, r#""canvas":[9000,22]"#),
    ] {
        s.edit("Change recipe", |doc, active| {
            doc.layer_mut(active.unwrap()).unwrap().xmp = Some(metadata.into());
            Ok(())
        })
        .unwrap();
        reopen(&mut s);
        assert!(s.saved_pattern().unwrap().is_err());
        assert!(s.plugin_review_status().is_none());
    }
}

#[test]
fn native_update_undo_and_redo_keep_the_recipe_and_five_planes_together() {
    let mut s = generated();
    reopen(&mut s);
    let original = s.saved_pattern().unwrap().unwrap();
    let before = s.active().unwrap().doc.clone();
    let id = s.active().unwrap().active_layer.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("update.craftplugin");
    std::fs::write(&path, revised(original.package().0, [2, 0, 0])).unwrap();
    let review = original.choose_update(&mut s, &path).unwrap();
    assert!(!s.plugin_review_status().unwrap().enabled);
    let mut tool = review.enable(&s).unwrap();
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, result).unwrap();
    tool.apply(&mut s).unwrap();
    let updated = s.saved_pattern().unwrap().unwrap();
    assert_ne!(updated.package(), original.package());
    assert_eq!(updated.settings(), original.settings());
    let after = s.active().unwrap().doc.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layer(id), before.layer(id));
    assert_eq!(s.active().unwrap().doc.channels, before.channels);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layer(id), after.layer(id));
    assert_eq!(s.active().unwrap().doc.channels, after.channels);
    std::fs::remove_file(path).unwrap();
    reopen(&mut s);
    assert!(s.saved_pattern().unwrap().unwrap() == updated);
    assert!(updated.library_entry(&Catalog::scan(folder.path(), || false).unwrap()).unwrap_err().contains("missing"));
    assert!(s.plugin_review_status().is_none());
}

#[test]
fn reopened_paint_blocks_both_regeneration_and_update_without_touching_the_edit() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("update.craftplugin");
    for color in [true, false] {
        let mut s = generated();
        reopen(&mut s);
        s.edit("Paint without the package", |doc, active| {
            if color {
                doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap().write_region(Rect::new(0, 0, 1, 1), &[1., 0., 1., 0.]);
            } else {
                doc.channels[2].surface.write_region(Rect::new(36, 0, 37, 1), &[1.]);
            }
            Ok(())
        })
        .unwrap();
        reopen(&mut s);
        let before = s.active().unwrap().doc.clone();
        let steps = s.active().unwrap().history.past_len();
        let saved = s.saved_pattern().unwrap().unwrap();
        assert!(saved.library_entry(&Catalog::default()).unwrap_err().contains("missing"));
        std::fs::write(&path, revised(saved.package().0, [2, 0, 0])).unwrap();
        for update in [false, true] {
            let review = if update {
                saved.choose_update(&mut s, &path).unwrap()
            } else {
                s.import_plugin_for_review(&package()).unwrap();
                saved.review(&s).unwrap()
            };
            assert!(!s.plugin_review_status().unwrap().enabled);
            let mut tool = review.enable(&s).unwrap();
            let result = tool.start(&s).unwrap().render(&AtomicBool::new(false));
            assert!(matches!(result, Err(reason) if reason.contains("changed")));
            assert!(tool.apply(&mut s).is_err());
            assert!(std::sync::Arc::ptr_eq(&before, &s.active().unwrap().doc));
            assert_eq!(s.active().unwrap().history.past_len(), steps);
        }
    }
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
