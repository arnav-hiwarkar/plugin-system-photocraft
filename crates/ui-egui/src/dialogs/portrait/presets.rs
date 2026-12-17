//! One desktop picker per preset decision. The shared panel owns all file confirmations.
use super::{PhotocraftApp, Politeness, Portrait, PresetPicker, announce, automated_review, dialog_id};
use craft::host::{PickKind, PickRequest, Picked};
use std::sync::Arc;

fn check(app: &mut PhotocraftApp, ctx: &egui::Context, picker: &PresetPicker) -> Result<(), String> {
    if automated_review(app, ctx) {
        return Err(tl!("Choose preset files directly in the editor.").into());
    }
    let dialog = app.framework.dialogs.get_mut::<Portrait>().ok_or("Review closed.")?;
    let enabled = dialog.enabled.as_ref().ok_or("Enable the package first.")?;
    enabled.controls(&app.session).map_err(|error| error.to_string())?;
    // A canvas handle can edit values after the inspector draws, before a file reply arrives.
    dialog.presets.display(&enabled.package().status, &dialog.values);
    if !picker.live() {
        return Err(tl!("The preset choice expired. Choose the file again.").into());
    }
    Ok(())
}

pub(super) fn request(app: &mut PhotocraftApp, ctx: &egui::Context, picker: PresetPicker) -> Result<(), String> {
    check(app, ctx, &picker)?;
    let serial = app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")).ok_or("Review closed.")?;
    let document = app.session.plugin_document().clone();
    let owner = picker.clone();
    let current = move |app: &PhotocraftApp| {
        owner.live()
            && Arc::ptr_eq(&document, app.session.plugin_document())
            && app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) == Some(serial)
    };
    let kind = if picker.saving() { PickKind::Save } else { PickKind::Open };
    let request = PickRequest::new(kind, "file").filter(tl!("Package preset"), &["json"]);
    let request = if picker.saving() { request.file_name("preset.json").suggested_extension("json") } else { request };
    let cancel = picker.clone();
    let ctx = ctx.clone();
    app.ask_owned_file(request, current, move |app, picked| {
        check(app, &ctx, &picker)?;
        let path = match picked {
            Picked::Paths(mut paths) if paths.len() == 1 => paths.pop().ok_or("Choose one preset file.")?,
            Picked::Saved { path, .. } if picker.saving() => path,
            _ => return Err(tl!("Choose one local preset file.").into()),
        };
        let dialog = app.framework.dialogs.get_mut::<Portrait>().ok_or("Review closed.")?;
        dialog.presets.selected(picker, &path)?;
        dialog.error = None;
        announce(&ctx, tl!("Review the preset file before confirming access.").to_string(), Politeness::Polite);
        ctx.request_repaint();
        Ok(serde_json::Value::Null)
    })?;
    // Cancel and native errors skip the path callback. Attach cleanup only after the picker
    // opens, so a retry can offer Linux recovery without resetting the original owner.
    app.after_file_dialog(move |app, result| {
        if result.is_err()
            && cancel.live()
            && let Some(dialog) = app.framework.dialogs.get_mut::<Portrait>()
        {
            dialog.presets.reset();
        }
        result
    });
    Ok(())
}

#[cfg(test)]
mod tests;
