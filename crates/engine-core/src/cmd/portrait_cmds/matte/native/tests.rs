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
    let mut s = source_image(overlay);
    let bytes = Tool { schema: "craft.tool.1".into(), id: "studio.example.layer".into(), title: "Layer".into(), version: [1, 0, 0], command }.pack().unwrap();
    s.import_plugin_for_review(&bytes).unwrap();
    let review = s.review_matte().unwrap().unwrap();
    assert!(!s.plugin_review_status().unwrap().enabled);
    let tool = review.enable(&s).unwrap();
    (s, tool)
}

fn source_image(overlay: bool) -> Session {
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
    s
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
fn a_single_curve_stack_requires_the_selection_and_copies_its_feathered_mask() {
    let (mut s, mut tool) = fixture(stack(1));
    let job = tool.start(&s).unwrap();
    assert!(job.pixels.is_none());
    let result = job.render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, result).unwrap();
    tool.apply(&mut s).unwrap();
    let doc = &s.active().unwrap().doc;
    assert_eq!(doc.layers.len(), 2);
    let mask = &doc.layers[1].mask.as_ref().unwrap().surface;
    assert_eq!(mask.try_read_region(doc.bounds()).unwrap(), doc.selection.as_ref().unwrap().try_read_region(doc.bounds()).unwrap());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layers.len(), 1);

    let mut s = source_image(false);
    std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut()).selection = None;
    let bytes =
        Tool { schema: "craft.tool.1".into(), id: "studio.example.one".into(), title: "One".into(), version: [1, 0, 0], command: stack(1) }.pack().unwrap();
    s.import_plugin_for_review(&bytes).unwrap();
    assert!(s.review_matte().is_err());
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

fn develop() -> (Session, super::super::MatteReview) {
    use craft_plugin_review::develop::{Combine, Develop};
    use photocraft_doc::{AlphaChannel, ColorIndicates};
    let mut s = source_image(false);
    s.edit("Save alpha channels", |doc, _| {
        doc.selection = None;
        let mut first = AlphaChannel::new("Subject", Surface::new(PixelFormat::GRAY8));
        first.surface.write_region(doc.bounds(), &[1., 1., 1., 0., 0., 0.]);
        let mut second = AlphaChannel::new("Shadows", Surface::new(PixelFormat::GRAY8));
        second.indicates = ColorIndicates::SelectedAreas;
        second.surface.write_region(doc.bounds(), &[0., 1., 0.5, 0., 1., 1.]);
        doc.channels.extend([first, second]);
        Ok(())
    })
    .unwrap();
    let Command::CurveStack(adjustments) = stack(2) else { unreachable!() };
    let command = Command::Develop(Develop { blend: Combine::Subtract, invert: false, adjustments });
    let bytes =
        Tool { schema: "craft.tool.1".into(), id: "studio.example.develop".into(), title: "Develop".into(), version: [1, 0, 0], command }.pack().unwrap();
    s.import_plugin_for_review(&bytes).unwrap();
    let review = s.review_matte().unwrap().unwrap();
    (s, review)
}

#[test]
fn develop_combines_polarities_and_reopens_independent_masks_in_one_edit() {
    let (mut s, mut review) = develop();
    let (pair, name) = review.alpha_inputs().unwrap();
    *pair = [Some(0), Some(1)];
    *name = "Highlights".into();
    let before = s.active().unwrap().history.past_len();
    let sources = s.active().unwrap().doc.channels.clone();
    let mut tool = review.enable(&s).unwrap();
    let job = tool.start(&s).unwrap();
    let display = job.display.clone();
    let (size, preview) = tool.accept(&s, job.render(&AtomicBool::new(false)).unwrap()).unwrap();
    assert_eq!(size, [6, 2]);
    assert_eq!([preview[24], preview[28], preview[32], preview[36]], [0, 255, 128, 0]);
    assert_eq!(s.active().unwrap().doc.channels, sources);
    tool.apply(&mut s).unwrap();
    let d = s.active().unwrap();
    assert_eq!(d.history.past_len(), before + 1);
    assert!(d.doc.selection.is_none());
    assert_eq!(&d.doc.channels[..2], sources.as_slice());
    let native = photocraft_compose::render(&d.doc, d.doc.bounds()).into_px();
    assert!(native[1][0] > 0.4 && native[1][0] < 0.6);
    let expected = super::super::super::native_optics::display_bytes(native.into_flattened(), display.as_deref(), &|| false).unwrap();
    assert_eq!(&preview[..24], expected.as_slice());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layers.len(), 1);
    assert_eq!(s.active().unwrap().doc.channels, sources);
    s.execute("edit.redo", json!({})).unwrap();
    s.clear_plugin_review();
    let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
    let mut doc = photocraft_format::load_from_bytes(&bytes).unwrap();
    assert_eq!(doc.channels[2].name, "Highlights");
    assert_eq!(doc.layers.len(), 3);
    for layer in &doc.layers[1..] {
        assert!(matches!(layer.content, LayerContent::Adjustment(Adjustment::Curves { .. })));
        assert_eq!(layer.mask.as_ref().unwrap().surface, doc.channels[2].surface);
    }
    doc.layers[1].mask.as_mut().unwrap().surface.write_pixel(1, 0, &[0.]);
    assert_eq!(doc.layers[2].mask.as_ref().unwrap().surface.sample_channel(1, 0, 0), 1.);
    assert_eq!(doc.channels[2].surface.sample_channel(1, 0, 0), 1.);
}

#[test]
fn develop_requires_distinct_inputs_fresh_outputs_and_current_consent() {
    let (mut s, mut review) = develop();
    assert!(review.enable(&s).is_err());
    for (pair, name) in [([0, 0], "Result"), ([0, 99], "Result"), ([1, 0], "SUBJECT"), ([0, 1], "RGB")] {
        let (choices, out) = review.alpha_inputs().unwrap();
        *choices = pair.map(Some);
        *out = name.into();
        assert!(review.enable(&s).is_err());
    }
    *review.alpha_inputs().unwrap().1 = "Result".into();
    let mut tool = review.enable(&s).unwrap();
    assert!(tool.start(&s).unwrap().render(&AtomicBool::new(true)).is_err());
    let old = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let current = tool.start(&s).unwrap();
    assert!(tool.accept(&s, old).is_err());
    tool.accept(&s, current.render(&AtomicBool::new(false)).unwrap()).unwrap();
    s.edit("Reorder channels", |doc, _| {
        doc.channels.swap(0, 1);
        Ok(())
    })
    .unwrap();
    let before = s.active().unwrap().history.past_len();
    assert!(tool.apply(&mut s).is_err());
    assert_eq!(s.active().unwrap().history.past_len(), before);
    assert_eq!(s.active().unwrap().doc.channels.len(), 2);
    assert_eq!(s.active().unwrap().doc.layers.len(), 1);
}

#[test]
fn develop_respects_reversed_source_order_and_ignores_an_existing_selection() {
    let (mut s, _) = develop();
    s.edit("Select elsewhere", |doc, _| {
        let mut selection = Surface::new(PixelFormat::GRAY8);
        selection.write_pixel(1, 0, &[1.]);
        doc.selection = Some(selection);
        Ok(())
    })
    .unwrap();
    let selection = s.active().unwrap().doc.selection.clone();
    let mut review = s.review_matte().unwrap().unwrap();
    *review.alpha_inputs().unwrap().0 = [Some(1), Some(0)];
    let mut tool = review.enable(&s).unwrap();
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let (_, preview) = tool.accept(&s, result).unwrap();
    assert_eq!([preview[28], preview[36]], [0, 255]);
    tool.apply(&mut s).unwrap();
    let doc = &s.active().unwrap().doc;
    assert_eq!(doc.selection, selection);
    assert_eq!(doc.channels[2].surface.sample_channel(3, 0, 0), 1.);
}

fn match_session(space: craft_cms::Builtin) -> Session {
    let mut s = crate::session();
    s.execute("file.new", json!({"width":96,"height":1,"mode":"rgb","depth":8})).unwrap();
    s.edit("Two ramps", |doc, active| {
        let id = active.unwrap();
        crate::extra_cmds::background_to_layer_for_mask(doc, id);
        doc.icc_profile = Some(space.profile().to_bytes());
        let mut target = Surface::new(PixelFormat::RGBA8);
        let mut reference = Surface::new(PixelFormat::RGBA8);
        let mut selection = Surface::new(PixelFormat::GRAY8);
        for x in 0..96 {
            let v = (x as f32 + 10.) / 160.;
            target.write_pixel(x, 0, &[v, v, v, if x == 40 { 0. } else { 1. }]);
            reference.write_pixel(x, 0, &[v + 0.2, v + 0.2, v + 0.2, 1.]);
            selection.write_pixel(
                x,
                0,
                &[match x {
                    0..=5 | 32 => 0.,
                    33 => 0.5,
                    _ => 1.,
                }],
            );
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
    s.import_plugin_for_review(&bytes).unwrap();
    s
}

#[test]
fn match_requires_a_distinct_reference_and_rejects_stale_or_cancelled_samples() {
    assert!(match_session(craft_cms::Builtin::DisplayP3).review_matte().is_err());
    let mut s = match_session(craft_cms::Builtin::Srgb);
    let mut review = s.review_matte().unwrap().unwrap();
    assert_eq!(review.match_references().count(), 1);
    assert!(review.match_references().next().unwrap().contains("Reference"));
    assert!(review.enable(&s).is_err());
    review.choose_match_reference(0).unwrap();
    let mut tool = review.enable(&s).unwrap();
    assert!(tool.start(&s).unwrap().render(&AtomicBool::new(true)).is_err());
    assert!(tool.match_proposal().is_none());
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, result).unwrap();
    let doc = std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut());
    doc.layers[0].surface_mut().unwrap().write_pixel(21, 0, &[0.; 4]);
    assert!(tool.apply(&mut s).is_err());
    assert_eq!(s.active().unwrap().doc.layers.len(), 2);
}

#[test]
fn match_preview_is_a_single_persistent_clipped_edit_with_selection_coverage() {
    let mut s = match_session(craft_cms::Builtin::Srgb);
    let mut review = s.review_matte().unwrap().unwrap();
    review.choose_match_reference(0).unwrap();
    let mut tool = review.enable(&s).unwrap();
    let before = &s.active().unwrap().doc;
    let original = photocraft_compose::render(before, before.bounds()).into_px();
    let job = tool.start(&s).unwrap();
    let display = job.display.clone();
    let (_, preview) = tool.accept(&s, job.render(&AtomicBool::new(false)).unwrap()).unwrap();
    assert!(tool.match_proposal().unwrap().contains("confidence"));
    assert_eq!(s.active().unwrap().doc.layers.len(), 2);
    tool.apply(&mut s).unwrap();
    s.clear_plugin_review();
    let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().doc, &Default::default()).unwrap();
    let doc = photocraft_format::load_from_bytes(&bytes).unwrap();
    let layer = &doc.layers[2];
    assert!(layer.clipped);
    assert!(matches!(layer.content, LayerContent::Adjustment(Adjustment::Curves { .. })));
    assert_eq!(layer.mask.as_ref().unwrap().surface.sample_channel(33, 0, 0), doc.selection.as_ref().unwrap().sample_channel(33, 0, 0));
    let native = photocraft_compose::render(&doc, doc.bounds()).into_px();
    assert!(native[50][0] > original[50][0]);
    for i in [0, 32, 40] {
        assert_eq!(native[i], original[i]);
    }
    let expected = super::super::super::native_optics::display_bytes(native.into_flattened(), display.as_deref(), &|| false).unwrap();
    assert_eq!(&preview[..expected.len()], expected.as_slice());
    s.execute("edit.undo", json!({})).unwrap();
    let restored = &s.active().unwrap().doc;
    assert_eq!(restored.layers.len(), 2);
    assert_eq!(photocraft_compose::render(restored, restored.bounds()).into_px(), original);
}

fn finish(retouch: bool, count: usize) -> Command {
    use craft_plugin_review::field::{
        matte::{Matte, Operation, Source},
        retouch::Retouch,
    };
    let Command::CurveStack(adjustments) = stack(count) else { unreachable!() };
    Command::Finish(craft_plugin_review::finish::Finish {
        matte: Matte { operation: Operation::ReplaceMask, source: Source::Alpha, limit_to_selection: true, ..Default::default() },
        retouch: retouch.then(|| Retouch { texture_gain: 0., tone_smoothing: 0., ..Default::default() }),
        adjustments,
    })
}

#[test]
fn finish_previews_and_persists_only_the_requested_layers_in_one_edit() {
    for (retouch, count) in [(true, 0), (false, 2), (true, 4)] {
        let (mut s, mut tool) = fixture(finish(retouch, count));
        let before = s.active().unwrap().history.past_len();
        let original = s.active().unwrap().doc.clone();
        let job = tool.start(&s).unwrap();
        let display = job.display.clone();
        let result = job.render(&AtomicBool::new(false)).unwrap();
        let (size, preview) = tool.accept(&s, result).unwrap();
        assert_eq!(size, [6, 2]);
        assert_eq!(s.active().unwrap().history.past_len(), before);
        assert_eq!(s.active().unwrap().doc.layers.len(), 1);
        tool.apply(&mut s).unwrap();
        let d = s.active().unwrap();
        assert_eq!(d.history.past_len(), before + 1);
        assert_eq!(d.doc.layers.len(), 1 + usize::from(retouch) + count);
        assert_eq!(d.doc.layers[0], original.layers[0]);
        assert_eq!(d.doc.selection, original.selection);
        let native = photocraft_compose::render(&d.doc, d.doc.bounds()).into_px();
        if !retouch {
            assert!(native[1][0] > 0.4 && native[1][0] < 0.6);
        }
        let expected = super::super::super::native_optics::display_bytes(native.into_flattened(), display.as_deref(), &|| false).unwrap();
        assert_eq!(&preview[..24], expected.as_slice());
        // Soft selection, half-alpha source, then a selection gap.
        assert_eq!([preview[32], preview[40], preview[44]], [128, 128, 0]);
        let bytes = photocraft_format::save_to_bytes(&d.doc, &Default::default()).unwrap();
        let mut doc = photocraft_format::load_from_bytes(&bytes).unwrap();
        for (i, layer) in doc.layers.iter().skip(1).enumerate() {
            assert!(layer.clipped);
            if retouch && i == 0 {
                let correction = layer.surface().unwrap();
                assert_eq!(correction.rgba(5, 0), [0.; 4]);
                assert_eq!(correction.rgba(2, 0)[3], 1.);
            } else {
                assert!(matches!(layer.content, LayerContent::Adjustment(Adjustment::Curves { .. })));
            }
            let mask = &layer.mask.as_ref().unwrap().surface;
            for x in 0..6 {
                assert_eq!((mask.sample_channel(x, 0, 0) * 255.).round() as u8, preview[24 + x as usize * 4]);
            }
        }
        if count > 0 {
            doc.layers[1].mask.as_mut().unwrap().surface.write_pixel(2, 0, &[0.]);
            assert!(doc.layers[2].mask.as_ref().unwrap().surface.sample_channel(2, 0, 0) > 0.);
        }
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.layers, original.layers);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.layers.len(), doc.layers.len());
    }
}

#[test]
fn finish_rejects_superseded_work_and_preserves_manual_masks() {
    let (mut s, mut tool) = fixture(finish(true, 1));
    let old = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let cancelled = tool.start(&s).unwrap();
    assert!(tool.accept(&s, old).is_err());
    assert!(cancelled.render(&AtomicBool::new(true)).is_err());
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    tool.accept(&s, result).unwrap();
    s.edit("Manual mask", |doc, _| {
        doc.layers[0].mask = Some(LayerMask::hide_all());
        Ok(())
    })
    .unwrap();
    let history = s.active().unwrap().history.past_len();
    assert!(tool.apply(&mut s).is_err());
    assert!(s.review_matte().is_err());
    let d = s.active().unwrap();
    assert_eq!(d.history.past_len(), history);
    assert_eq!(d.doc.layers.len(), 1);
    assert_eq!(d.doc.layers[0].mask, Some(LayerMask::hide_all()));
}

#[test]
fn finish_derives_luminance_from_the_target_and_binds_the_overlying_composite() {
    let Command::Finish(mut plan) = finish(false, 1) else { unreachable!() };
    plan.matte.source = craft_plugin_review::field::matte::Source::Luminance;
    let (mut s, mut tool) = fixture_with_overlay(Command::Finish(plan), true);
    let result = tool.start(&s).unwrap().render(&AtomicBool::new(false)).unwrap();
    let (_, preview) = tool.accept(&s, result).unwrap();
    // The blue overlay covers green, yet the mask uses green. Magenta is half selected.
    for (x, value) in [(1, 0.7152_f32), (2, 0.2848 * 0.5), (4, 0.0722 * 0.5), (5, 0.)] {
        assert!((f32::from(preview[24 + x * 4]) / 255. - value).abs() < 0.003);
    }
    let doc = std::sync::Arc::make_mut(s.active_mut().unwrap().doc_mut());
    doc.layers[1].name = "Manual edit".into();
    let before = s.active().unwrap().history.past_len();
    assert!(tool.apply(&mut s).is_err());
    assert_eq!(s.active().unwrap().history.past_len(), before);
    assert_eq!(s.active().unwrap().doc.layers[1].name, "Manual edit");
}
