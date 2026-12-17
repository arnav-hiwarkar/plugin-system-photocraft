use super::{Action, Politeness, PreviewTask, announce};
use photocraft_engine::{
    Session,
    portrait_cmds::guides::{Enabled, Preview, Review, Target},
};

pub(super) struct Form {
    review: Review,
    target: Option<Target>,
    pub(super) enabled: Option<Enabled>,
    running: Option<PreviewTask<Preview>>,
}

impl Form {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn new(review: Review) -> Self {
        Self { review, target: None, enabled: None, running: None }
    }
    pub(super) fn ready(&self) -> bool {
        self.enabled.as_ref().and_then(Enabled::preview).is_some()
    }
    pub(super) fn enable(&mut self, s: &Session) -> Result<(), String> {
        self.enabled = Some(self.review.enable(s, self.target.ok_or("Choose a target first.")?)?);
        Ok(())
    }
    pub(super) fn start(&mut self, s: &Session, ctx: &egui::Context) -> Result<(), String> {
        let enabled = self.enabled.as_mut().ok_or("Enable guides first.")?;
        let job = enabled.start(s)?;
        let wake = ctx.clone();
        self.running = Some(
            PreviewTask::start_reviewed(&self.review.package().status.digest, move |stop| job.render(&stop), move || wake.request_repaint())
                .inspect_err(|_| enabled.invalidate())?,
        );
        Ok(())
    }
    pub(super) fn poll(&mut self, s: &Session) -> Option<Result<(), String>> {
        let outcome = self.running.as_ref()?.poll()?;
        self.running = None;
        Some(outcome.and_then(|result| self.enabled.as_mut().ok_or("Enable guides first.")?.accept(s, result)))
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let offer = self.review.package();
        let [a, b, c] = offer.status.version;
        ui.heading(&offer.tool.title);
        ui.label(format!("{} · {a}.{b}.{c}", offer.status.id));
        ui.monospace(&offer.status.digest);
        let [w, h] = self.review.size();
        let layout = self.review.layout();
        ui.strong(format!("{} · {w} × {h} px", self.review.document()));
        ui.label(format!(
            "{} {} × {} · {} {} / {} px",
            tl!("Columns × rows"),
            layout.columns,
            layout.rows,
            tl!("Gutters"),
            layout.column_gutter_px,
            layout.row_gutter_px
        ));
        let m = layout.margins_px;
        ui.label(format!("{} {} / {} / {} / {} px", tl!("Margins (left, top, right, bottom)"), m.left, m.top, m.right, m.bottom));
        if let Some(b) = layout.baseline {
            ui.label(format!("{} {} / {} px", tl!("Baseline offset and step"), b.offset_px, b.step_px));
        }
        for (label, pct) in [(tl!("Action safe"), layout.action_safe_percent), (tl!("Title safe"), layout.title_safe_percent)] {
            if let Some(p) = pct {
                ui.label(format!("{label} · {p}%"));
            }
        }
        ui.label(tl!("Read canvas dimensions, guide positions and, if chosen, selection coverage. Apply adds editable document guides in one undo step. Image pixels stay unchanged."));
        ui.add_enabled_ui(self.enabled.is_none(), |ui| {
            ui.radio_value(&mut self.target, Some(Target::Canvas), tl!("Entire canvas"));
            ui.add_enabled_ui(self.review.has_selection(), |ui| {
                ui.radio_value(&mut self.target, Some(Target::Selection), tl!("Selection bounds inside canvas"));
            });
        });
        if let Some(enabled) = &mut self.enabled {
            if self.running.is_some() {
                ui.label(tl!("Planning guides…"));
                if ui.button(tl!("Stop preview")).clicked() {
                    enabled.invalidate();
                    self.running = None;
                    announce(ui.ctx(), tl!("Preview stopped.").to_string(), Politeness::Polite);
                }
            } else if let Some(preview) = enabled.preview() {
                draw(ui, &self.review, preview);
            } else if ui.button(tl!("Preview guides")).clicked() {
                *action = Some(Action::GuidePreview);
            }
        } else {
            ui.strong(tl!("Off"));
            if ui.add_enabled(self.target.is_some(), egui::Button::new(tl!("Enable for this target"))).clicked() {
                *action = Some(Action::GuideEnable);
            }
        }
        if ui.button(tl!("Disable and discard preview")).clicked() {
            *action = Some(Action::Discard);
        }
    }
}

fn draw(ui: &mut egui::Ui, review: &Review, preview: &Preview) {
    let added = preview.additions();
    let label = format!("{} {} · {} {}", tl!("New vertical guides"), added.vertical.len(), tl!("New horizontal guides"), added.horizontal.len());
    ui.strong(&label);
    if let Some(b) = preview.bounds() {
        ui.label(format!("{} ({}, {}) – ({}, {}) px", tl!("Selection bounds"), b.left, b.top, b.right, b.bottom));
    }
    ui.label(tl!("Thin lines are existing guides. Thick lines are additions across the full canvas."));
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(32.), 220.), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, label.clone()));
    let painter = ui.painter_at(rect);
    let [w, h] = review.size();
    let size = egui::vec2(w as f32, h as f32);
    let scale = ((rect.width() - 16.) / size.x).min((rect.height() - 16.) / size.y);
    let canvas = egui::Rect::from_center_size(rect.center(), size * scale);
    let map = |x: f64, y: f64| canvas.min + egui::vec2(x as f32, y as f32) * scale;
    let ink = ui.visuals().text_color();
    painter.rect_filled(canvas, 0., ui.visuals().extreme_bg_color);
    if let Some(b) = preview.bounds() {
        painter.rect_filled(egui::Rect::from_min_max(map(b.left, b.top), map(b.right, b.bottom)), 0., ui.visuals().selection.bg_fill.gamma_multiply(0.4));
    }
    painter.rect_stroke(canvas, 0., egui::Stroke::new(1., ink), egui::StrokeKind::Inside);
    for (positions, stroke) in [(preview.existing(), egui::Stroke::new(1., ink.gamma_multiply(0.65))), (added, egui::Stroke::new(2., ink))] {
        for &x in &positions.vertical {
            if (0.0..=f64::from(w)).contains(&x) {
                painter.line_segment([map(x, 0.), map(x, h.into())], stroke);
            }
        }
        for &y in &positions.horizontal {
            if (0.0..=f64::from(h)).contains(&y) {
                painter.line_segment([map(0., y), map(w.into(), y)], stroke);
            }
        }
    }
    for (axis, values) in [("X", &added.vertical), ("Y", &added.horizontal)] {
        if !values.is_empty() {
            let sample = values.iter().take(12).map(|x| format!("{x:.2}")).collect::<Vec<_>>().join(", ");
            ui.label(format!("{axis} (px) · {sample}{}", if values.len() > 12 { "…" } else { "" }));
        }
    }
}
