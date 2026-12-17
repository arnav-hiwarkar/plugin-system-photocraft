use super::*;
use craft_cms::Builtin;
use craft_plugin_review::tool::Tool;

fn package() -> Vec<u8> {
    Tool {
        schema: "craft.tool.1".into(),
        id: "studio.example.exposures".into(),
        version: [1, 0, 0],
        title: "HDR merge".into(),
        command: Command::Fusion(Fusion::default()),
    }
    .pack()
    .unwrap()
}

fn image() -> Session {
    let mut s = crate::session();
    s.execute("file.new", json!({"width":64,"height":48,"mode":"rgb","depth":32})).unwrap();
    s.edit("Prepare exposures", |doc, active| {
        doc.icc_profile = Some(Builtin::LinearSrgb.profile().to_bytes());
        let format = PixelFormat::RGBA8.with_sample(doc.depth);
        for (index, name) in ["Short", "Reference", "Long"].into_iter().enumerate() {
            let mut surface = Surface::new(format);
            let gain = 2.0_f32.powf(Fusion::default().ev[index]);
            for y in 0..48 {
                for x in 0..64 {
                    let level = (((x * 31 + y * 13 + x * y) % 43) as f32 + 1.) / 64.;
                    surface.write_pixel(x, y, &[level * gain, level * gain, level * gain, 1.]);
                }
            }
            if index == 1 {
                surface.write_pixel(0, 0, &[-0.5, 4., 0.25, 0.]);
                surface.write_pixel(1, 0, &[0.25, 0.25, 0.25, 0.5]);
            }
            *active = Some(doc.insert_above(*active, Layer::new(name, LayerContent::Raster(surface))));
        }
        Ok(())
    })
    .unwrap();
    s.import_plugin_for_review(&package()).unwrap();
    s
}

fn enable(s: &Session) -> Enabled {
    s.review_fusion().unwrap().unwrap().enable(s, None).unwrap()
}

fn preview(tool: &mut Enabled, s: &Session) -> Preview {
    tool.start(s).unwrap().render(&AtomicBool::new(false)).unwrap()
}

#[test]
fn reviewed_stack_is_private_and_commits_one_reopenable_float_layer() {
    let mut s = image();
    let state = s.active().unwrap();
    let before = state.history.past_len();
    let originals = state.doc.layers.clone();
    let review = s.review_fusion().unwrap().unwrap();
    let destination = review.destination();
    for (role, layer) in ["Top", "Middle", "Bottom"].into_iter().zip(originals.iter().rev()) {
        assert!(destination.contains(&format!("{role} {:?} #{}", layer.name, layer.id.0)));
    }
    assert!(s.execute(super::super::ID, json!({})).is_err());
    assert!(enable(&s).apply(&mut s).is_err());
    let mut tool = review.enable(&s, None).unwrap();
    let result = preview(&mut tool, &s);
    let staged = result.output.clone();
    let (size, rgba) = tool.accept(&s, result).unwrap();
    assert_eq!(size, [64, 48]);
    assert_eq!(rgba[3], 0);
    assert_eq!(staged.rgba(0, 0), [-0.5, 4., 0.25, 0.]);
    assert_eq!(staged.rgba(1, 0)[3], 0.5);
    assert!(tool.alignment().unwrap().confidence.into_iter().all(f32::is_finite));
    assert_eq!(s.active().unwrap().doc.layers, originals);
    assert_eq!(s.active().unwrap().history.past_len(), before);
    tool.apply(&mut s).unwrap();
    s.clear_plugin_review();
    let state = s.active().unwrap();
    assert_eq!(state.history.past_len(), before + 1);
    assert_eq!(state.doc.layers.len(), originals.len() + 1);
    let id = state.active_layer.unwrap();
    assert_eq!(state.doc.layers.last().unwrap().id, id);
    let bytes = photocraft_format::save_to_bytes(&state.doc, &Default::default()).unwrap();
    let reopened = photocraft_format::load_from_bytes(&bytes).unwrap();
    assert_eq!(reopened.layer(id).unwrap().surface(), Some(&staged));
    for layer in originals.iter().rev().take(3) {
        let saved = reopened.layer(layer.id).unwrap();
        assert!(!saved.visible);
        assert_eq!(saved.surface(), layer.surface());
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layers, originals);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(crate::active_layer_of(&s).unwrap().surface(), Some(&staged));
}

#[test]
fn corrections_require_a_new_preview_and_cancelled_results_are_rejected() {
    let mut s = image();
    let review = s.review_fusion().unwrap().unwrap();
    let mut tool = review.enable(&s, None).unwrap();
    assert!(tool.start(&s).unwrap().render(&AtomicBool::new(true)).is_err());
    let old = tool.start(&s).unwrap();
    let late = preview(&mut tool, &s);
    assert!(old.render(&AtomicBool::new(false)).is_err());
    tool.invalidate();
    assert!(tool.accept(&s, late).is_err());
    let previous = preview(&mut tool, &s);
    drop(tool);
    let offsets = [[1, -1], [-1, 0]];
    let mut corrected = review.enable(&s, Some(offsets)).unwrap();
    let current = preview(&mut corrected, &s);
    assert!(corrected.accept(&s, previous).is_err());
    corrected.accept(&s, current).unwrap();
    let alignment = corrected.alignment().unwrap();
    assert!(alignment.manual);
    assert_eq!(alignment.offsets, offsets);
    s.import_plugin_for_review(&package()).unwrap();
    assert!(corrected.apply(&mut s).is_err());
}

#[test]
fn reordering_before_enable_or_after_preview_invalidates_consent() {
    let mut s = image();
    let review = s.review_fusion().unwrap().unwrap();
    let mut tool = review.enable(&s, None).unwrap();
    let result = preview(&mut tool, &s);
    tool.accept(&s, result).unwrap();
    s.edit("Swap exposures", |doc, _| {
        let n = doc.layers.len();
        doc.layers.swap(n - 3, n - 2);
        Ok(())
    })
    .unwrap();
    let before = s.active().unwrap().doc.layers.clone();
    assert!(review.enable(&s, None).is_err());
    assert!(tool.apply(&mut s).is_err());
    assert_eq!(s.active().unwrap().doc.layers, before);
}

#[test]
fn every_source_must_be_eligible_and_display_changes_discard_pending_results() {
    for position in 0..3 {
        let mut s = image();
        s.edit("Lock input", |doc, _| {
            doc.layers.iter_mut().rev().nth(position).unwrap().locks.pixels = true;
            Ok(())
        })
        .unwrap();
        assert!(s.review_fusion().is_err());
    }
    let mut s = image();
    let mut tool = enable(&s);
    let result = preview(&mut tool, &s);
    let id = s.active().unwrap().doc.id;
    s.color_mut().hdr.entry(id).or_default().exposure = -1.;
    assert!(tool.accept(&s, result).is_err());
    s.color_mut().hdr.remove(&id);
    s.execute("select.all", json!({})).unwrap();
    assert!(s.review_fusion().is_err());
}

#[test]
fn fixed_offsets_use_bottom_middle_top_in_straight_linear_order() {
    let s = image();
    let offsets = [[1, -1], [-1, 0]];
    let mut tool = s.review_fusion().unwrap().unwrap().enable(&s, Some(offsets)).unwrap();
    let state = s.active().unwrap();
    let doc = &state.doc;
    let n = doc.layers.len();
    let planes = [n - 3, n - 2, n - 1].map(|i| doc.layers[i].surface().unwrap().try_read_region(doc.bounds()).unwrap());
    let inputs = planes.each_ref().map(|p| p.as_chunks::<4>().0);
    let recipe = Fusion { radius: 0, offsets, ..Fusion::default() };
    let expected = recipe.render(64, 48, inputs, || false).unwrap();
    let result = preview(&mut tool, &s);
    assert_eq!(result.output.try_read_region(doc.bounds()).unwrap().as_slice(), expected.pixels.as_flattened());
    tool.accept(&s, result).unwrap();
    let values = expected.pixels.iter().filter(|p| p[3] > 0.).flat_map(|p| p[..3].iter().copied());
    let low = values.clone().fold(f32::INFINITY, f32::min);
    let high = values.fold(f32::NEG_INFINITY, f32::max);
    assert_eq!(tool.visible_range(), Some([low, high]));
}
