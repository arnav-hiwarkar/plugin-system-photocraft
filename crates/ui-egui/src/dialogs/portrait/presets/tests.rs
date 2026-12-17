use super::super::{Action, dismiss_stale, open, take};
use super::*;
use craft::host::ScriptedFiles;
use serde_json::json;

fn app() -> (Box<PhotocraftApp>, Arc<ScriptedFiles>) {
    let files = Arc::new(ScriptedFiles::held());
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services { files: Some(files.clone()), ..Default::default() });
    app.run("file.new", json!({"width":40,"height":30,"mode":"rgb"})).unwrap();
    app.run("select.all", json!({})).unwrap();
    open(&mut app).unwrap();
    let package = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../engine-core/src/cmd/fixtures/CrossGrain.craftplugin"));
    app.session.import_plugin_for_review(package).unwrap();
    let review = app.session.review_portrait().unwrap();
    let dialog = app.framework.dialogs.get_mut::<Portrait>().unwrap();
    dialog.imported(Ok(review));
    dialog.action = Some(Action::Enable);
    let ctx = app.ctx().clone();
    take(&mut app, &ctx);
    assert!(!form(&mut app).values.is_empty());
    (app, files)
}

fn form(app: &mut PhotocraftApp) -> &mut Portrait {
    app.framework.dialogs.get_mut::<Portrait>().unwrap()
}

fn choose(app: &mut PhotocraftApp, save: bool) -> PresetPicker {
    let dialog = form(app);
    let enabled = dialog.enabled.as_ref().unwrap();
    let picker = dialog.presets.request(save, &enabled.package().status, enabled.package_controls(), &dialog.values).unwrap();
    dialog.action = Some(Action::PresetFile(picker.clone()));
    let ctx = app.ctx().clone();
    take(app, &ctx);
    picker
}

fn confirm(app: &mut PhotocraftApp) -> bool {
    let dialog = form(app);
    let enabled = dialog.enabled.as_ref().unwrap();
    dialog.presets.confirm(&enabled.package().status, enabled.package_controls(), &mut dialog.values).unwrap()
}

#[test]
fn native_answers_only_queue_confirmation_and_loading_requires_review() {
    let (mut app, files) = app();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("preset.json");
    let revision = app.session.active().unwrap().revision;
    let original = form(&mut app).values.clone();
    choose(&mut app, true);
    assert_eq!(files.requests()[0].kind, PickKind::Save);
    assert_eq!(files.requests()[0].file_name.as_deref(), Some("preset.json"));
    files.answer(Picked::Saved { path: path.clone(), file_type: Some(0) }).unwrap();
    app.poll_file_dialog();
    assert!(!path.exists() && !form(&mut app).ready());
    assert!(!confirm(&mut app));
    assert!(path.is_file());
    form(&mut app).values[0] = 0.25;
    choose(&mut app, false);
    assert_eq!(files.requests()[1].kind, PickKind::Open);
    files.answer(Picked::Paths(vec![path])).unwrap();
    app.poll_file_dialog();
    assert_eq!(form(&mut app).values[0], 0.25);
    assert!(!confirm(&mut app));
    assert_eq!(form(&mut app).values[0], 0.25);
    assert!(confirm(&mut app));
    assert_eq!(form(&mut app).values, original);
    assert_eq!(app.session.active().unwrap().revision, revision);
}

#[test]
fn revocation_retires_a_selected_destination_before_confirmation() {
    let (mut app, files) = app();
    let ctx = app.ctx().clone();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("unused.json");
    choose(&mut app, true);
    files.answer(Picked::Paths(vec![path.clone()])).unwrap();
    app.poll_file_dialog();
    assert!(form(&mut app).pending_preset());
    app.session.clear_plugin_review();
    dismiss_stale(&mut app, &ctx);
    assert!(!form(&mut app).pending_preset());
    assert!(!path.exists());
}

#[test]
fn retry_keeps_the_original_picker_and_cancel_releases_its_decision() {
    let (mut app, files) = app();
    let ctx = app.ctx().clone();
    let first = choose(&mut app, true);
    let retry = form(&mut app).presets.retry().unwrap();
    assert!(request(&mut app, &ctx, retry).is_err());
    assert!(first.live());
    assert_eq!(files.requests().len(), 1);
    files.answer(Picked::Cancelled).unwrap();
    app.poll_file_dialog();
    assert!(!first.live());
    assert!(!form(&mut app).presets.pending());
    let second = choose(&mut app, false);
    assert!(second.live());
    form(&mut app).action = Some(Action::Discard);
    take(&mut app, &ctx);
    assert!(!second.live() && !app.file_dialog_open());
}

#[test]
fn expired_draft_document_and_automation_cannot_accept_a_path() {
    let (mut app, files) = app();
    let ctx = app.ctx().clone();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("unused.json");
    let first = choose(&mut app, true);
    form(&mut app).values[0] = 0.25;
    files.answer(Picked::Paths(vec![path.clone()])).unwrap();
    app.poll_file_dialog();
    assert!(!first.live() && !form(&mut app).presets.pending());
    let second = choose(&mut app, true);
    app.automation_input = true;
    files.answer(Picked::Paths(vec![path.clone()])).unwrap();
    app.poll_file_dialog();
    assert!(!second.live() && !form(&mut app).presets.pending());
    app.automation_input = false;
    let third = choose(&mut app, true);
    app.session.execute("file.new", json!({"width":40,"height":30})).unwrap();
    files.answer(Picked::Paths(vec![path.clone()])).unwrap();
    app.poll_file_dialog();
    dismiss_stale(&mut app, &ctx);
    assert!(!third.live() && !app.file_dialog_open());
    assert!(!path.exists());
}
