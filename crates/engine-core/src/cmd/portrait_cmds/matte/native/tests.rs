use super::*;
use crate::Session;
use craft_plugin_review::{
    field::filters::Direction,
    tool::{Command, Tool},
};
use serde_json::json;
use std::sync::atomic::AtomicBool;

fn fixture(command: Command) -> (Session, super::super::EnabledMatte) {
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
fn curves_copy_soft_coverage_without_a_pixel_snapshot() {
    let (mut s, mut tool) = fixture(Command::Curves(Curves { red: vec![[0, 0], [127, 200], [255, 255]], ..Default::default() }));
    let job = tool.start(&s).unwrap();
    assert!(job.pixels.is_none());
    let result = job.render(&AtomicBool::new(false)).unwrap();
    let (_, preview) = tool.accept(&s, result).unwrap();
    assert!(preview[8] > 0 && preview[8] < 255);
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
