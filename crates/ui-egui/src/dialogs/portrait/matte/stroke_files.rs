//! Local, one-use file decisions. Picker completion checks metadata only.
use super::super::{PhotocraftApp, Portrait, automated_review, dialog_id};
use super::{Action, Form, PenSample, Politeness, announce};
use craft::host::{PickKind, PickRequest, Picked};
use photocraft_engine::portrait_cmds::{StrokeDestination, matte::StrokeSource};
use std::sync::Arc;

type Paths = Vec<Vec<PenSample>>;

pub(in crate::dialogs::portrait) enum Request {
    Choose(PickKind),
    Confirm(std::sync::Weak<()>),
    Restore,
}

enum Pending {
    Read(StrokeSource),
    Write(StrokeDestination),
    Replace(Paths),
}

#[derive(Default)]
pub(super) struct Files {
    decision: Arc<()>,
    pending: Option<Pending>,
    previous: Option<Paths>,
    message: Option<String>,
}

fn counts(paths: &[Vec<PenSample>]) -> String {
    format!("{} {} · {} {}", paths.len(), tl!("strokes"), paths.iter().map(Vec::len).sum::<usize>(), tl!("samples"))
}

impl Files {
    pub(super) fn reset(&mut self) {
        if Arc::weak_count(&self.decision) != 0 {
            self.decision = Arc::new(());
        }
        self.pending = None;
        self.message = None;
    }

    fn current(&self, token: &std::sync::Weak<()>) -> bool {
        token.ptr_eq(&Arc::downgrade(&self.decision))
    }

    fn begin(&mut self, request: &Request) -> Result<Option<Pending>, String> {
        match request {
            // ask_owned_file must see a still-valid picker on retry so it can offer recovery.
            Request::Choose(_) if self.pending.is_none() => return Ok(None),
            Request::Confirm(token) if self.current(token) => {}
            Request::Restore if self.pending.is_none() => {}
            _ => return Err("Stroke file decision expired.".into()),
        }
        let pending = self.pending.take();
        self.reset();
        Ok(pending)
    }

    pub(super) fn forget_previous(&mut self) {
        self.previous = None;
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

impl Form {
    pub(super) fn stroke_files(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let Some(pad) = &self.pad else { return };
        let [w, h] = self.review.canvas_size();
        ui.label(format!("{} · {w} × {h} px · {}", counts(&pad.strokes), tl!("Exact package and selection required.")));
        ui.label(tl!("Local file contains paths, pressure, tilt, package identity, canvas size and selection fingerprint. No image pixels or brush settings."));
        let files = &mut self.files;
        if let Some(message) = &files.message {
            ui.label(message);
        }
        if let Some(pending) = &files.pending {
            let label = match pending {
                Pending::Write(path) => {
                    ui.monospace(path.path().display().to_string());
                    tl!("Write one new file without replacing")
                }
                Pending::Read(source) => {
                    ui.monospace(source.path().display().to_string());
                    tl!("Read this file once")
                }
                Pending::Replace(paths) => {
                    ui.strong(format!("{} {}", tl!("Incoming"), counts(paths)));
                    ui.label(tl!("Keeps current brush controls and discards the preview. You can restore the previous strokes."));
                    tl!("Replace current strokes")
                }
            };
            if ui.button(label).clicked() {
                *action = Some(Action::StrokeFile(Request::Confirm(Arc::downgrade(&files.decision))));
            }
            if ui.button(tl!("Cancel file operation")).clicked() {
                files.reset();
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(pad.ready(), egui::Button::new(tl!("Save strokes…"))).clicked() {
                *action = Some(Action::StrokeFile(Request::Choose(PickKind::Save)));
            }
            if ui.add_enabled(!pad.drawing && pad.error.is_none(), egui::Button::new(tl!("Load strokes…"))).clicked() {
                *action = Some(Action::StrokeFile(Request::Choose(PickKind::Open)));
            }
            if files.previous.is_some() && ui.add_enabled(!pad.drawing, egui::Button::new(tl!("Undo stroke load"))).clicked() {
                *action = Some(Action::StrokeFile(Request::Restore));
            }
        });
    }
}

pub(in crate::dialogs::portrait) fn request(app: &mut PhotocraftApp, ctx: &egui::Context, request: Request) -> Result<(), String> {
    if automated_review(app, ctx) {
        return Err(tl!("Choose stroke files yourself in the editor.").into());
    }
    let serial = app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")).ok_or("Review closed.")?;
    let dialog = app.framework.dialogs.get_mut::<Portrait>().ok_or("Review closed.")?;
    dialog.error = None;
    let form = dialog.matte.as_mut().filter(|f| !f.review.is_retouch()).ok_or("Review Stroke first.")?;
    let tool = form.enabled.as_ref().ok_or("Enable Stroke first.")?;
    tool.check(&app.session)?;
    let pad = form.pad.as_mut().filter(|p| !p.drawing).ok_or("Finish drawing first.")?;
    let files = &mut form.files;
    let pending = files.begin(&request)?;
    let message = match (request, pending) {
        (Request::Choose(kind), None) => {
            form.refresh.due = None;
            let save = kind == PickKind::Save;
            let picker = PickRequest::new(kind, "file").filter("PhotoCraft strokes", &["pcstrokes"]);
            let picker = if save { picker.file_name("strokes.pcstrokes").suggested_extension("pcstrokes") } else { picker };
            let token = Arc::downgrade(&files.decision);
            let response = token.clone();
            let document = app.session.plugin_document().clone();
            let current = move |app: &PhotocraftApp| {
                Arc::ptr_eq(&document, app.session.plugin_document())
                    && app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) == Some(serial)
                    && token.upgrade().is_some()
            };
            app.ask_owned_file(picker, current, move |app, picked| {
                if automated_review(app, app.ctx()) || response.upgrade().is_none() {
                    return Err("Stroke file request expired.".into());
                }
                let dialog = app.framework.dialogs.get_mut::<Portrait>().ok_or("Review closed.")?;
                let form = dialog.matte.as_mut().ok_or("Review closed.")?;
                form.enabled.as_ref().ok_or("Enable Stroke first.")?.check(&app.session)?;
                let path = match picked {
                    Picked::Paths(mut paths) if paths.len() == 1 => paths.pop().ok_or("Choose one file.")?,
                    Picked::Saved { path, .. } if save => path,
                    _ => return Err(tl!("Choose one local file.").into()),
                };
                form.files.reset();
                form.files.pending = Some(if save { Pending::Write(StrokeDestination::capture(&path)?) } else { Pending::Read(StrokeSource::capture(&path)?) });
                announce(app.ctx(), tl!("Confirm access to the selected stroke file.").to_string(), Politeness::Polite);
                Ok(serde_json::Value::Null)
            })?;
            return Ok(());
        }
        (Request::Confirm(_), Some(Pending::Write(path))) if pad.ready() => {
            tool.save_strokes_to(&app.session, &path, &pad.strokes)?;
            tl!("Stroke file saved.").to_string()
        }
        (Request::Confirm(_), Some(Pending::Read(source))) => {
            let paths = tool.load_strokes_from(&app.session, source)?;
            let message = format!("{} {}", tl!("Ready to replace with"), counts(&paths));
            files.pending = Some(Pending::Replace(paths));
            message
        }
        (Request::Confirm(_), Some(Pending::Replace(paths))) => {
            files.previous = Some(std::mem::replace(&mut pad.strokes, paths));
            pad.rejected = None;
            form.invalidate();
            tl!("Strokes loaded. Preview coverage again.").to_string()
        }
        (Request::Restore, None) => {
            pad.strokes = files.previous.take().ok_or("No previous strokes.")?;
            pad.error = None;
            pad.rejected = None;
            form.invalidate();
            tl!("Previous strokes restored. Preview coverage again.").to_string()
        }
        _ => return Err("Stroke file decision expired.".into()),
    };
    form.files.message = (!form.files.pending()).then(|| message.clone());
    announce(ctx, message, Politeness::Polite);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Pad, StrokeGuide};
    use super::*;

    #[test]
    fn rejected_first_sample_keeps_the_loaded_paths_and_the_previous_drawing() {
        let mut pad = Pad::new(StrokeGuide { origin: [0., 0.], size: [1, 1], rgba: vec![255; 4], extent: [8., 8.], pressure: true, tilt: false });
        pad.add_dab().unwrap();
        let original = pad.strokes.clone();
        let sample = PenSample { x: 1., y: 2., pressure: Some(0.5), tilt: None };
        let loaded = vec![vec![sample]; 64];
        let mut files = Files { previous: Some(std::mem::replace(&mut pad.strokes, loaded.clone())), ..Default::default() };
        let mut reported = false;
        if pad.record_pointer(sample, |_| reported = true) {
            files.forget_previous();
        }
        assert!(reported && pad.ready());
        assert_eq!(pad.strokes, loaded);
        assert_eq!(files.previous.as_ref(), Some(&original));
        pad.strokes = files.previous.take().unwrap();
        assert!(!pad.record_pointer(PenSample { pressure: None, ..sample }, |_| {}));
        assert_eq!(pad.strokes, original);
        assert!(pad.ready());
        assert!(pad.record_pointer(sample, |_| {}));
        assert!(pad.rejected.is_none());
    }

    #[test]
    fn retry_preserves_live_picker_until_the_answer_or_an_edit() {
        let mut files = Files::default();
        let save = Request::Choose(PickKind::Save);
        assert!(files.begin(&save).unwrap().is_none());
        let first = Arc::downgrade(&files.decision);
        assert!(files.begin(&save).unwrap().is_none());
        assert!(files.begin(&Request::Choose(PickKind::Open)).unwrap().is_none());
        assert!(first.upgrade().is_some());
        files.reset();
        let folder = tempfile::tempdir().unwrap();
        files.pending = Some(Pending::Write(StrokeDestination::capture(&folder.path().join("drawing.pcstrokes")).unwrap()));
        assert!(files.begin(&save).is_err());
        assert!(first.upgrade().is_none());
        assert!(files.begin(&Request::Confirm(first)).is_err());
        let confirm = Request::Confirm(Arc::downgrade(&files.decision));
        assert!(matches!(files.begin(&confirm), Ok(Some(Pending::Write(_)))));
        assert!(files.begin(&confirm).is_err());
    }

    #[test]
    fn changing_paths_retires_both_picker_and_confirmation_even_for_the_same_filename() {
        let mut files = Files::default();
        let picker = Arc::downgrade(&files.decision);
        files.reset();
        assert!(picker.upgrade().is_none());
        let folder = tempfile::tempdir().unwrap();
        let path = StrokeDestination::capture(&folder.path().join("local.pcstrokes")).unwrap();
        files.pending = Some(Pending::Write(path.clone()));
        let confirmation = Arc::downgrade(&files.decision);
        assert!(files.current(&confirmation));
        files.reset();
        assert!(!files.pending());
        files.pending = Some(Pending::Write(path));
        assert!(!files.current(&confirmation));
    }
}
