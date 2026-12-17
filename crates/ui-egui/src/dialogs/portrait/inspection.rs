use super::{Action, Politeness, PreviewTask, announce};
use photocraft_engine::{
    Session,
    portrait_cmds::inspection::{Pending, Results, Review},
};

pub(super) struct Form {
    pub(super) review: Review,
    state: State,
}

enum State {
    Off,
    Running(PreviewTask<Pending>),
    Ready(Results, usize),
}

impl Form {
    pub(super) fn new(review: Review) -> Self {
        Self { review, state: State::Off }
    }

    pub(super) fn start(&mut self, s: &Session, ctx: &egui::Context) -> Result<(), String> {
        let job = self.review.inspect(s)?;
        let wake = ctx.clone();
        self.state =
            State::Running(PreviewTask::start_reviewed(&self.review.package().status.digest, move |stop| job.run(&stop), move || wake.request_repaint())?);
        announce(ctx, tl!("Inspecting layers…").to_string(), Politeness::Polite);
        Ok(())
    }

    pub(super) fn poll(&mut self, s: &Session) -> Option<Result<String, String>> {
        let State::Running(task) = &self.state else { return None };
        let outcome = task.poll()?;
        self.state = State::Off;
        Some(outcome.and_then(|pending| pending.accept(s)).map(|results| {
            let message = summary(&results);
            self.state = State::Ready(results, 0);
            message
        }))
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let offer = self.review.package();
        let [a, b, c] = offer.status.version;
        ui.heading(&offer.tool.title);
        ui.label(format!("{} · {a}.{b}.{c}", offer.status.id));
        ui.strong(format!("{} #{}", tl!("Active document"), self.review.document()));
        ui.separator();
        match &mut self.state {
            State::Off => {
                ui.monospace(&offer.status.digest);
                ui.strong(tl!("Read once · This document only"));
                ui.label(tl!("Inspect reads layer names, visibility, locks, layer count and canvas dimensions. Includes groups and their contents. No pixels, paths or thumbnails. No edits or saved report."));
                let rules = self.review.rules();
                let mut checks = Vec::new();
                for (on, label) in [
                    (rules.duplicate_names, tl!("Duplicate names")),
                    (rules.empty_names, tl!("Empty names")),
                    (rules.hidden, tl!("Hidden layers")),
                    (rules.locked, tl!("Locked layers")),
                ] {
                    if on {
                        checks.push(label.to_string());
                    }
                }
                if rules.max_items > 0 {
                    checks.push(format!("{} {}", tl!("Layer limit"), rules.max_items));
                }
                if rules.max_pixels > 0 {
                    checks.push(format!("{} {}", tl!("Pixel limit"), rules.max_pixels));
                }
                ui.label(checks.join(" · "));
                ui.label(tl!("Up to 4,096 layers and 4 MiB of names. Larger documents receive no partial report."));
                if ui.button(tl!("Inspect")).clicked() {
                    *action = Some(Action::InspectDocument);
                }
            }
            State::Running(_) => {
                ui.label(tl!("Inspecting layers…"));
                if ui.button(tl!("Stop inspection")).clicked() {
                    self.state = State::Off;
                    announce(ui.ctx(), tl!("Inspection stopped.").to_string(), Politeness::Polite);
                }
            }
            State::Ready(results, position) => findings(ui, results, position),
        }
        ui.separator();
        if ui.button(tl!("Back to packages")).clicked() {
            *action = Some(Action::Discard);
        }
    }
}

fn summary(results: &Results) -> String {
    let report = results.report();
    format!("{} {} · {} {}", tl!("Layers checked"), report.checked, tl!("Findings"), report.findings.len())
}

fn findings(ui: &mut egui::Ui, results: &Results, position: &mut usize) {
    let [w, h] = results.size();
    ui.strong(tl!("Private results"));
    ui.label(format!("{w} × {h} px · {}", summary(results)));
    let rows = &results.report().findings;
    if rows.is_empty() {
        ui.label(tl!("No issues found under these rules."));
        return;
    }
    let previous = *position;
    navigate(ui, position, rows.len());
    let Some(row) = rows.get(*position) else { return };
    ui.group(|ui| {
        if let Some(index) = row.index {
            ui.strong(format!("{} {}", tl!("Layer"), index + 1));
            let name = results.label(index).unwrap_or_default();
            let mut chars = name.chars();
            let mut label: String = chars.by_ref().take(160).map(|c| if c.is_control() { ' ' } else { c }).collect();
            if chars.next().is_some() {
                label.push('…');
            }
            ui.label(if label.trim().is_empty() { tl!("(Unnamed)").to_string() } else { label });
        } else {
            ui.strong(tl!("Document"));
        }
        ui.label(tl!(row.message.as_str()));
    });
    ui.label(tl!("Count from the top of the Layers panel, including every group and its children. Navigation leaves your selection unchanged."));
    if previous != *position {
        announce(ui.ctx(), format!("{} / {} · {}", *position + 1, rows.len(), row.message), Politeness::Polite);
    }
}

fn navigate(ui: &mut egui::Ui, position: &mut usize, count: usize) {
    ui.horizontal_wrapped(|ui| {
        let back = ui.add_enabled(*position > 0, egui::Button::new(tl!("Previous")));
        let next = ui.add_enabled(*position + 1 < count, egui::Button::new(tl!("Next")));
        if back.clicked() {
            *position -= 1;
            if *position == 0 {
                next.request_focus();
            }
        } else if next.clicked() {
            *position += 1;
            if *position + 1 == count {
                back.request_focus();
            }
        }
        ui.label(format!("{} / {count}", *position + 1));
    });
}

#[cfg(test)]
mod tests {
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn moving_between_findings_by_keyboard_updates_the_visible_position() {
        let mut h = Harness::builder().build_ui_state(|ui, position| super::navigate(ui, position, 3), 0usize);
        for (button, expected) in [("Next", "2 / 3"), ("Next", "3 / 3"), ("Previous", "2 / 3"), ("Previous", "1 / 3")] {
            h.get_by_label(button).focus();
            h.run_steps(2);
            h.key_press(egui::Key::Space);
            h.run_steps(3);
            assert!(h.query_by_label(expected).is_some());
        }
    }
}
