use super::*;
use crate::Session;
use craft_plugin_review::{
    field::filters::Direction,
    tool::{Command, Tool},
};
use serde_json::json;
use std::sync::atomic::AtomicBool;

fn fixture(command: Command) -> (Session, super::super::EnabledMatte) {
    fixture_with_overlay(command, false)
}

fn fixture_with_overlay(command: Command, overlay: bool) -> (Session, super::super::EnabledMatte) {
    let mut s = crate::session();
    s.execute("file.new", json!({"width":6,"height":1,"mode":"rgb","depth":8})).unwrap();
    s.edit("Source", |doc, active| {
        let id = active.unwrap();
        crate::extra_cmds::background_to_layer_for_mask(doc, id);
        doc.icc_profile = Some(craft_cms::Builtin::Srgb.profile().to_bytes());
        let mut pixels = Surface::new(PixelFormat::RGBA8);
        for (x, p) in [[1., 1., 1., 1.], [0., 1., 0., 1.], [1., 0., 1., 1.], [1., 0., 0., 1.], [0., 0., 1., 0.5], [1., 1., 0., 1.]].iter().enumerate() {
            pixels.write_pixel(x as i32, 0, p);
        }
        doc.layer_mut(id).unwrap().content = LayerContent::Raster(pixels);
        let mut mask = Surface::new(PixelFormat::GRAY8);
        mask.write_region(doc.bounds(), &[1., 1., 0.5, 1., 1., 0.]);
        doc.selection = Some(mask);
        if overlay {
            let mut top = Surface::new(PixelFormat::RGBA8);
            top.write_pixel(1, 0, &[0., 0., 1., 1.]);
            doc.layers.push(Layer::new("Curves", LayerContent::Raster(top)));
        }
        Ok(())
    })
    .unwrap();
    let bytes = Tool { schema: "craft.tool.1".into(), id: "studio.example.layer".into(), title: "Layer".into(), version: [1, 0, 0], command }.pack().unwrap();
    s.import_plugin_for_review(&bytes).unwrap();
    let review = s.review_matte().unwrap().unwrap();
    assert!(!s.plugin_review_status().unwrap().enabled);
    let tool = review.enable(&s).unwrap();
    (s, tool)
}

fn sort() -> Command {
    Command::Filter(Filter::PixelSort { direction: Direction::Right, luminance: [0., 2.], max_run: 8 })
}

#[test]
fn curves_preview_color_and_copy_soft_coverage_without_a_package_pixel_input() {
    let (mut s, mut tool) = fixture(Command::Curves(Curves { red: vec![[0, 64], [127, 200], [255, 255]], ..Default::default() }));
    let job = tool.start(&s).unwrap();
    assert!(job.pixels.is_none());
    let result = job.render(&AtomicBool::new(false)).unwrap();
    let (size, preview) = tool.accept(&s, result).unwrap();
    assert_eq!(size, [6, 2]);
    assert!(preview[4] > 0);
    assert!(preview[32] > 0 && preview[32] < 255);
    assert_eq!(preview[44], 0);
    assert_eq!(preview[19], preview[32]);
    tool.apply(&mut s).unwrap();
    s.clear_plugin_review();
    let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
    let doc = photocraft_format::load_from_bytes(&bytes).unwrap();
    let layer = doc.layers.last().unwrap();
    let LayerContent::Adjustment(Adjustment::Curves { per_channel, .. }) = &layer.content else { panic!() };
    assert!(per_channel[0][1].output > per_channel[0][1].input);
    let mask = &layer.mask.as_ref().unwrap().surface;
    assert_eq!(mask.sample_channel(2, 0, 0), doc.selection.as_ref().unwrap().sample_channel(2, 0, 0));
    assert_eq!(mask.sample_channel(5, 0, 0), 0.);
}

#[test]
fn sort_moves_alpha_with_color_and_cannot_cross_a_soft_gap() {
    let (mut s, mut tool) = fixture(sort());
    let history = s.active().unwrap().history.past_len();
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let (size, preview) = tool.accept(&s, result).unwrap();
    assert_eq!(size, [5, 2]);
    assert_eq!(preview[11], 0);
    assert_eq!(preview[15], preview[32]);
    assert_eq!(s.active().unwrap().history.past_len(), history);
    tool.apply(&mut s).unwrap();
    assert_eq!(s.active().unwrap().history.past_len(), history + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layers.len(), 1);
    s.execute("edit.redo", json!({})).unwrap();
    s.clear_plugin_review();
    let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
    let doc = photocraft_format::load_from_bytes(&bytes).unwrap();
    let source = doc.layers[0].surface().unwrap();
    let out = doc.layers[1].surface().unwrap();
    for (x, from) in [(0, 1), (1, 0), (3, 4), (4, 3)] {
        assert_eq!(out.rgba(x, 0), source.rgba(from, 0));
    }
    assert_eq!(out.rgba(2, 0), [0.; 4]);
    assert_eq!(out.rgba(5, 0), [0.; 4]);
    assert_eq!(source.rgba(2, 0), [1., 0., 1., 1.]);
}

#[test]
fn key_removes_green_only_on_the_new_layer() {
    let (mut s, mut tool) = fixture(Command::Filter(Filter::ChromaKey { screen: [0., 1., 0.], tolerance: 0.1, softness: 0.2, refine: 0.5, despill: 0.5 }));
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let (_, preview) = tool.accept(&s, result).unwrap();
    assert_eq!(preview[7], 0);
    tool.apply(&mut s).unwrap();
    let layers = &s.active().unwrap().doc.layers;
    assert_eq!(layers[0].surface().unwrap().rgba(1, 0), [0., 1., 0., 1.]);
    let keyed = layers[1].surface().unwrap();
    assert_eq!(keyed.rgba(1, 0), [0.; 4]);
    assert!(keyed.rgba(3, 0)[3] > 0.);
}

#[test]
fn cancelled_retry_and_stale_selection_reject_apply() {
    for retry in [true, false] {
        let (mut s, mut tool) = fixture(sort());
        let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        tool.accept(&s, result).unwrap();
        if retry {
            assert!(tool.start(&s).unwrap().render(&AtomicBool::new(true)).is_err());
        } else {
            let doc = std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut());
            doc.selection.as_mut().unwrap().write_pixel(2, 0, &[1.]);
        }
        assert!(tool.apply(&mut s).is_err());
        assert_eq!(s.active().unwrap().doc.layers.len(), 1);
    }
}

fn stack(count: usize) -> Command {
    let mut curves = vec![Curves { red: vec![[0, 255], [255, 0]], ..Default::default() }, Curves { red: vec![[0, 0], [255, 128]], ..Default::default() }];
    curves.resize(count, Curves::default());
    Command::CurveStack(curves)
}

#[test]
fn ordered_curves_match_the_native_composite_and_reopen_as_independent_edits() {
    for count in 2..=4 {
        let (mut s, mut tool) = fixture(stack(count));
        let history = s.active().unwrap().history.past_len();
        let job = tool.start(&s).unwrap();
        assert!(job.pixels.is_none());
        let display = job.display.clone();
        let result = job.render(&AtomicBool::new(false)).unwrap();
        let (size, preview) = tool.accept(&s, result).unwrap();
        assert_eq!(size, [6, 2]);
        assert_eq!(s.active().unwrap().doc.layers.len(), 1);
        let response = tool.apply(&mut s).unwrap();
        let d = s.active().unwrap();
        assert_eq!(d.history.past_len(), history + 1);
        assert_eq!(d.doc.layers.len(), count + 1);
        assert_eq!(d.active_layer(), Some(d.doc.layers[count].id));
        let ids: Vec<_> = d.doc.layers.iter().skip(1).map(|l| l.id.0).collect();
        assert_eq!(response["layers"], json!(ids));
        let native = photocraft_compose::render(&d.doc, d.doc.bounds()).into_px();
        // Invert then halve. Reversing the layers would leave green's red at full strength.
        assert!(native[1][0] > 0.4 && native[1][0] < 0.6);
        assert!(native[2][0] < native[1][0]);
        assert_eq!(native[5][0], 1.);
        let expected = super::super::super::native_optics::display_bytes(native.into_flattened(), display.as_deref(), &|| false).unwrap();
        assert_eq!(&preview[..24], expected.as_slice());
        assert_eq!(preview[32], 128);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.layers.len(), 1);
        s.execute("edit.redo", json!({})).unwrap();
        s.clear_plugin_review();
        let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
        let mut doc = photocraft_format::load_from_bytes(&bytes).unwrap();
        let mut names = std::collections::HashSet::new();
        for layer in doc.layers.iter().skip(1) {
            assert!(names.insert(layer.name.clone()));
            assert!(matches!(layer.content, LayerContent::Adjustment(Adjustment::Curves { .. })));
            assert_eq!(layer.mask.as_ref().unwrap().surface.sample_channel(2, 0, 0), doc.selection.as_ref().unwrap().sample_channel(2, 0, 0));
        }
        assert_eq!(names.len(), count);
        doc.layers[1].mask.as_mut().unwrap().surface.write_pixel(2, 0, &[0.]);
        assert!(doc.layers[2].mask.as_ref().unwrap().surface.sample_channel(2, 0, 0) > 0.);
    }
}

#[test]
fn stack_rejects_cancelled_retries_revocation_and_stale_composites() {
    for case in 0..3 {
        let (mut s, mut tool) = fixture(stack(2));
        let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
        tool.accept(&s, result).unwrap();
        match case {
            0 => assert!(tool.start(&s).unwrap().render(&AtomicBool::new(true)).is_err()),
            1 => s.clear_plugin_review(),
            _ => {
                let doc = std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut());
                doc.layers.push(Layer::raster("Over", PixelFormat::RGBA8));
            }
        }
        assert!(tool.apply(&mut s).is_err());
        assert!(s.active().unwrap().doc.layers.iter().all(|l| l.surface().is_some()));
    }
}

#[test]
fn stack_leaves_an_existing_overlying_layer_visible_and_avoids_its_name() {
    let (mut s, mut tool) = fixture_with_overlay(stack(2), true);
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let (_, preview) = tool.accept(&s, result).unwrap();
    assert!(preview[6] > preview[5] && preview[6] > preview[4]);
    tool.apply(&mut s).unwrap();
    let layers = &s.active().unwrap().doc.layers;
    assert!(layers[3].surface().is_some());
    assert!(layers[1..3].iter().all(|l| l.name != layers[3].name));
}
