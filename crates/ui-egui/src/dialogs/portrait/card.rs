use super::{Action, Thumbnail};
use photocraft_engine::Session;
use photocraft_engine::portrait_cmds::card::{CardReview, EnabledCard, Values};

pub(super) struct Form {
    review: CardReview,
    mapping: [Option<usize>; 2],
    pub(super) enabled: Option<EnabledCard>,
    values: Values,
    preview: Option<Thumbnail>,
}

impl Form {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn new(review: CardReview) -> Self {
        let values = review.package().card.defaults();
        Self { review, mapping: [None, None], enabled: None, values, preview: None }
    }

    pub(super) fn ready(&self) -> bool {
        self.enabled.is_some() && self.preview.is_some()
    }

    pub(super) fn enable(&mut self, s: &Session) -> Result<(), String> {
        let [Some(text), Some(badge)] = self.mapping else { return Err("Choose both variables.".into()) };
        let enabled = self.review.enable(s, text, badge)?;
        self.values = enabled.original().clone();
        self.enabled = Some(enabled);
        Ok(())
    }

    pub(super) fn preview(&mut self, s: &Session) -> Result<(), String> {
        self.preview = None;
        let (size, pixels) = self.enabled.as_mut().ok_or("Enable the mapped variables first.")?.preview(s, &self.values)?;
        self.preview = Some(Thumbnail::Pixels(size, pixels));
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let offer = self.review.package();
        let card = &offer.card;
        let status = &offer.status;
        let [a, b, c] = status.version;
        ui.heading(&card.title);
        ui.label(format!("{} · {a}.{b}.{c}", status.id));
        ui.monospace(&status.digest);
        ui.strong(self.review.document());
        ui.label(tl!("Read the document to preview locally. Apply writes only the mapped text and visibility in one undo step. Data sets stay unchanged."));
        for (i, label) in [tl!("Text Replacement"), tl!("Visibility")].into_iter().enumerate() {
            let slot = if i == 0 { &card.headline.label } else { &card.badge.label };
            ui.separator();
            ui.strong(format!("{label} · {slot}"));
            ui.push_id(i, |ui| {
                for (key, name) in self.review.choices(i == 0) {
                    if self.enabled.is_none() {
                        ui.radio_value(&mut self.mapping[i], Some(key), name);
                    } else if self.mapping[i] == Some(key) {
                        ui.label(name);
                    }
                }
            });
        }
        ui.separator();
        if let Some(enabled) = &self.enabled {
            let original = enabled.original();
            let visibility = if original.badge { tl!("Visible") } else { tl!("Hidden") };
            ui.label(format!("{} {:?} · {visibility}", tl!("Current text and visibility"), original.headline));
            let label = ui.label(format!("{} · {} / {} {}", card.headline.label, self.values.headline.len(), card.headline.max_bytes, tl!("bytes")));
            let mut changed =
                ui.add(egui::TextEdit::singleline(&mut self.values.headline).char_limit(usize::from(card.headline.max_bytes))).labelled_by(label.id).changed();
            changed |= ui.checkbox(&mut self.values.badge, card.badge.label.as_str()).changed();
            if ui.button(tl!("Use package defaults")).clicked() {
                self.values = card.defaults();
                changed = true;
            }
            if changed {
                self.preview = None;
            }
            if let Err(reason) = card.validate_values(&self.values) {
                ui.label(reason);
            } else if ui.button(tl!("Preview changes")).clicked() {
                *action = Some(Action::CardPreview);
            }
            if let Some(image) = &mut self.preview {
                let caption = ui.label(tl!("Private preview · 8-bit composite"));
                let texture = image.texture(ui.ctx(), "Variable preview", egui::TextureOptions::LINEAR);
                ui.add(egui::Image::new(&texture).max_width(ui.available_width()).max_height(360.0).maintain_aspect_ratio(true)).labelled_by(caption.id);
            }
        } else {
            ui.strong(tl!("Off"));
            if ui.add_enabled(self.mapping.iter().all(Option::is_some), egui::Button::new(tl!("Enable for these variables"))).clicked() {
                *action = Some(Action::CardEnable);
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tl!("Disable and discard preview")).clicked() {
                *action = Some(Action::Discard);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if ui.button(tl!("Choose .craftplugin…")).clicked() {
                *action = Some(Action::Choose);
            }
        });
    }
}
