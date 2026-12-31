use super::*;

pub(super) fn matches(m: &Message, q: &str) -> bool {
    if m.expires.is_some_and(|t| t <= now()) {
        return false;
    }
    let contains = |text: &str| text.to_lowercase().contains(q);
    contains(&m.text)
        || m.transcript.as_deref().is_some_and(contains)
        || m.media
            .as_ref()
            .is_some_and(|v| contains(&v.name) || contains(&v.caption))
        || m.options.iter().any(|(s, _)| contains(s))
}

#[derive(Default)]
pub(super) struct Search {
    pub open: bool,
    focus: bool,
    text: String,
    pub dirty: bool,
    hits: Vec<usize>,
    pos: usize,
    selected: Option<Id>,
}

impl Search {
    pub fn start(&mut self, text: &str) {
        self.open = true;
        self.focus = text.is_empty();
        self.dirty = true;
        self.text = text.into();
        self.selected = None;
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
    // Scan only when the query or history changes. Keep the current match when
    // new messages arrive and render a bounded amount of its surrounding history.
    fn update(&mut self, r: &Row) {
        let q = self.text.trim().to_lowercase();
        self.hits.clear();
        if !q.is_empty() {
            self.hits.extend(
                r.messages
                    .iter()
                    .enumerate()
                    .filter_map(|(i, m)| matches(m, &q).then_some(i)),
            );
        }
        self.pos = self
            .hits
            .iter()
            .position(|&i| Some(r.messages[i].id) == self.selected)
            .unwrap_or(self.hits.len().saturating_sub(1));
        self.dirty = false;
    }
    pub fn bar(&mut self, ui: &mut Ui, r: &Row, pin: &mut Option<Id>) -> Option<usize> {
        if !self.open {
            return None;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            ui.spacing_mut().button_padding.x = 8.;
            let edit = ui.add(
                TextEdit::singleline(&mut self.text)
                    .desired_width((ui.available_width() - 179.).max(60.))
                    .hint_text("Поиск по чату")
                    .margin(Margin::symmetric(10, 7)),
            );
            if std::mem::take(&mut self.focus) {
                edit.request_focus();
            }
            if edit.changed() {
                self.selected = None;
                self.dirty = true;
            }
            if self.dirty {
                self.update(r);
            }
            let count = self.hits.len();
            ui.small(if count == 0 {
                "0 / 0".into()
            } else {
                format!("{} / {}", self.pos + 1, count)
            });
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let prev = ui
                .add_enabled(count > 1, Button::new("↑"))
                .on_hover_text("Предыдущее")
                .clicked();
            let next = ui
                .add_enabled(count > 1, Button::new("↓"))
                .on_hover_text("Следующее")
                .clicked();
            if count > 0 {
                if prev || enter {
                    self.pos = (self.pos + count - 1) % count;
                } else if next {
                    self.pos = (self.pos + 1) % count;
                }
            }
            if enter {
                edit.request_focus();
            }
            if ui.button("×").on_hover_text("Закрыть поиск").clicked() {
                self.clear();
            }
        });
        if self.hits.is_empty() && !self.is_empty() {
            ui.weak("Совпадений нет");
        }
        let i = *self.hits.get(self.pos)?;
        let id = r.messages.get(i)?.id;
        if self.selected != Some(id) {
            self.selected = Some(id);
            *pin = Some(id);
        }
        Some(i)
    }
}
