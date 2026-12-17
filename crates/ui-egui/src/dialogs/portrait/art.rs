use super::{Action, PhotocraftApp, Politeness, Portrait, announce, dialog_id};
use craft::host::{PickKind, PickRequest, Picked};
use photocraft_engine::{
    Session,
    portrait_cmds::art::{Preview, Review, Source},
};
use serde_json::json;
use std::sync::Arc;

pub(super) enum Request {
    Preview(Source),
    Read,
    Write,
}

pub(super) struct Form {
    review: Review,
    preview: Option<Preview>,
    source: Option<String>,
    approved: bool,
    picker: Arc<()>,
    saved: bool,
}

impl Form {
    pub(super) fn new(review: Review) -> Self {
        Self { review, preview: None, source: None, approved: false, picker: Arc::new(()), saved: false }
    }
    pub(super) fn check(&self, s: &Session) -> Result<(), String> {
        self.review.check(s)?;
        if let Some(p) = &self.preview {
            p.check(s)?;
        }
        Ok(())
    }
    pub(super) fn ready(&self) -> bool {
        self.approved && self.preview.as_ref().and_then(Preview::destination).is_some()
    }
    pub(super) fn accept(&mut self) -> Option<Box<Preview>> {
        if !self.ready() {
            return None;
        }
        self.preview.take().map(Box::new)
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let offer = self.review.package();
        ui.heading(&offer.tool.title);
        let [a, b, c] = offer.status.version;
        ui.label(format!("{} · {a}.{b}.{c}", offer.status.id));
        ui.monospace(&offer.status.digest);
        ui.label(offer.tool.command.permission());
        ui.strong(self.review.document());
        ui.label(tl!("Static outlines only. No paint, masks, timing or links. The receiving editor may drop smooth handle links."));
        if let Some(p) = &self.preview {
            if let Some(source) = &self.source {
                ui.strong(source);
            }
            if p.destination().is_some() {
                ui.label(if self.review.fit() { tl!("Stretch to document size") } else { tl!("Preserve pixel coordinates") });
            }
            ui.label(p.description());
            ui.monospace(p.digest());
            draw(ui, p);
            if let Some(name) = p.destination() {
                ui.strong(name);
                ui.checkbox(&mut self.approved, tl!("Allow Apply to append this editable path. Keep the work path."));
            } else if ui.button(tl!("Save these outlines to a new JSON file…")).clicked() {
                *action = Some(Action::Art(Request::Write));
            }
            if ui.button(tl!("Discard and choose another source")).clicked() {
                self.preview = None;
                self.approved = false;
                self.source = None;
            }
        } else {
            ui.strong(tl!("Off"));
            if self.saved {
                ui.label(tl!("Outlines saved. Receiving requires separate approval."));
            }
            ui.label(if self.review.fit() {
                tl!("Import stretches X and Y independently to the document size.")
            } else {
                tl!("Import preserves pixel coordinates at the top left.")
            });
            if ui.button(tl!("Choose and preview art JSON…")).clicked() {
                *action = Some(Action::Art(Request::Read));
            }
            ui.separator();
            ui.label(tl!("Choose one path to preview for export at its original size."));
            if self.review.sources().is_empty() {
                ui.label(tl!("Draw a work path or save a plain path first."));
            }
            for (source, label) in self.review.sources() {
                if ui.button(label.as_str()).clicked() {
                    *action = Some(Action::Art(Request::Preview(*source)));
                }
            }
        }
        if ui.button(tl!("Disable and discard preview")).clicked() {
            *action = Some(Action::Discard);
        }
    }
}

// Fit the view to the canvas and all handles, including negative coordinates. Never change the staged path.
fn draw(ui: &mut egui::Ui, p: &Preview) {
    let [w, h] = p.canvas();
    let mut bounds = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(w as f32, h as f32));
    let paths = &p.path().subpaths;
    let mut knots = 0;
    for k in paths.iter().flat_map(|s| &s.knots) {
        knots += 1;
        for point in [k.anchor, k.in_ctrl, k.out_ctrl] {
            bounds.extend_with(egui::pos2(point.x as f32, point.y as f32));
        }
    }
    let closed = paths.iter().filter(|s| s.closed).count();
    let label = format!("{} · {} open · {closed} closed · {knots} knots", tl!("Outline preview"), paths.len() - closed);
    ui.label(&label);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(32.), 190.), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, label.clone()));
    let scale = ((rect.width() - 16.) / bounds.width()).min((rect.height() - 16.) / bounds.height());
    let map = |x: f64, y: f64| rect.center() + (egui::pos2(x as f32, y as f32) - bounds.center()) * scale;
    let painter = ui.painter_at(rect);
    let ink = ui.visuals().text_color();
    painter.rect_stroke(egui::Rect::from_min_max(map(0., 0.), map(w.into(), h.into())), 0., egui::Stroke::new(1., ink), egui::StrokeKind::Inside);
    for line in photocraft_vector::flatten::flatten_path(p.path(), 0.5 / f64::from(scale)) {
        let mut points: Vec<_> = line.pts.into_iter().map(|(x, y)| map(x, y)).collect();
        if line.closed
            && let Some(first) = points.first().copied()
        {
            points.push(first);
        }
        if points.len() >= 2 {
            painter.add(egui::Shape::line(points, egui::Stroke::new(2., ink)));
        }
    }
    for k in paths.iter().flat_map(|s| &s.knots) {
        painter.circle_filled(map(k.anchor.x, k.anchor.y), 2.5, ink);
    }
}

pub(super) fn request(app: &mut PhotocraftApp, ctx: &egui::Context, request: Request) -> Result<(), String> {
    let serial = app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")).ok_or("Dialog closed.")?;
    let dialog = app.framework.dialogs.get_mut::<Portrait>().ok_or("Dialog closed.")?;
    let form = dialog.art.as_mut().ok_or("Choose a path tool first.")?;
    dialog.error = None;
    form.picker = Arc::new(());
    form.approved = false;
    form.saved = false;
    let previous = form.preview.take();
    form.source = None;
    if let Request::Preview(source) = request {
        form.preview = Some(form.review.export(&mut app.session, source)?);
        form.source = form.review.sources().iter().find(|(id, _)| *id == source).map(|(_, name)| name.clone());
        announce(ctx, tl!("Outline preview ready.").to_string(), Politeness::Polite);
        return Ok(());
    }
    let output = match request {
        Request::Write => Some(previous.ok_or("Preview an export first.")?),
        _ => None,
    };
    let token = Arc::downgrade(&form.picker);
    let kind = if output.is_some() { PickKind::Save } else { PickKind::Open };
    let picker = PickRequest::new(kind, "file").filter("Art JSON", &["json"]);
    let picker = if output.is_some() { picker.file_name("outlines.json").suggested_extension("json") } else { picker };
    let ctx = ctx.clone();
    let document = app.session.plugin_document().clone();
    app.ask_file(picker, move |app, picked| {
        if !Arc::ptr_eq(&document, app.session.plugin_document()) {
            return Ok(json!(null));
        }
        if app.framework.dialogs.open_serial(dialog_id("photocraft.portrait")) != Some(serial) || token.upgrade().is_none() {
            return Ok(json!(null));
        }
        if app.automation_input || app.control_invoked || app.programmatic_playback || app.session.authorize.is_some() {
            return Err(tl!("Choose the file yourself in the editor.").into());
        }
        let dialog = app.framework.dialogs.get_mut::<Portrait>().ok_or("Dialog closed.")?;
        let form = dialog.art.as_mut().ok_or("Review closed.")?;
        let path = match picked {
            Picked::Paths(mut paths) if paths.len() == 1 => paths.pop().ok_or("Choose one file.")?,
            Picked::Saved { path, .. } if output.is_some() => path,
            _ => return Err(tl!("Choose one local file.").into()),
        };
        let result = if let Some(preview) = output {
            preview.save(&app.session, &path).map(|()| {
                form.saved = true;
                tl!("Outlines saved.").to_string()
            })
        } else {
            form.review.import(&mut app.session, &path).map(|p| {
                form.preview = Some(p);
                tl!("Review the new path before applying.").to_string()
            })
        };
        match result {
            Ok(message) => announce(&ctx, message, Politeness::Polite),
            Err(error) => {
                announce(&ctx, error.clone(), Politeness::Polite);
                dialog.error = Some(error);
            }
        }
        ctx.request_repaint();
        Ok(json!(null))
    })?;
    Ok(())
}
