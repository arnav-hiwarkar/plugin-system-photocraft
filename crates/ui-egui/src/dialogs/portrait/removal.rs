use super::Action;
use photocraft_engine::{
    Session,
    portrait_cmds::inspection::removal::{Choices, Preview, Review},
};

pub(super) enum Request {
    Allow,
    Preview(usize),
    Confirm,
}

pub(super) struct Form {
    pub(super) review: Review,
    state: State,
}

enum State {
    Off,
    Choose(Choices),
    Ready(Preview),
}

impl Form {
    pub(super) fn new(review: Review) -> Self {
        Self { review, state: State::Off }
    }

    pub(super) fn update(&mut self, s: &mut Session, request: Request) -> Result<String, String> {
        match (std::mem::replace(&mut self.state, State::Off), request) {
            (State::Off, Request::Allow) => {
                self.state = State::Choose(self.review.allow(s)?);
                Ok(tl!("Choose one empty layer to preview.").to_string())
            }
            (State::Choose(choices), Request::Preview(index)) => {
                self.state = State::Ready(choices.preview(s, index)?);
                Ok(tl!("Removal preview ready. Check the layer before confirming.").to_string())
            }
            (State::Ready(preview), Request::Confirm) => {
                preview.confirm(s, &self.review)?;
                Ok(tl!("Removed one empty layer. Undo restores it.").to_string())
            }
            _ => Err(tl!("Review the package again.").to_string()),
        }
    }

    pub(super) fn show(&self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let offer = self.review.package();
        let [a, b, c] = offer.status.version;
        ui.heading(&offer.tool.title);
        ui.label(format!("{} · {a}.{b}.{c}", offer.status.id));
        ui.strong(format!("{} #{}", tl!("Active document"), self.review.document()));
        ui.label(format!("{} {:?}", tl!("Exact name prefix"), self.review.prefix()));
        ui.separator();
        match &self.state {
            State::Off => {
                ui.monospace(&offer.status.digest);
                ui.label(tl!("Allow PhotoCraft to check layer names, references, locks and raster storage in this document. Only unselected empty layers qualify. Nothing is removed until you confirm."));
                if ui.button(tl!("Allow private layer review")).clicked() {
                    *action = Some(Action::Removal(Request::Allow));
                }
            }
            State::Choose(choices) => {
                ui.label(tl!("Choose one layer to preview. Rows count from the top of the Layers panel."));
                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for (index, item) in choices.items().iter().enumerate() {
                        if ui.button(format!("{} {} · #{} · {:?}", tl!("Preview row"), item.row(), item.id(), item.name())).clicked() {
                            *action = Some(Action::Removal(Request::Preview(index)));
                        }
                    }
                });
            }
            State::Ready(preview) => {
                let item = preview.choice();
                ui.strong(tl!("Removal preview"));
                ui.label(format!("{} {} · #{} · {:?}", tl!("Row"), item.row(), item.id(), item.name()));
                ui.label(format!("{} {} → {}", tl!("Layers"), preview.count(), preview.count() - 1));
                ui.label(tl!("No stored pixels. The image and selection stay unchanged. Undo restores the layer. Close to cancel."));
                if ui.button(tl!("Confirm removal of this empty layer")).clicked() {
                    *action = Some(Action::Removal(Request::Confirm));
                }
            }
        }
    }
}
