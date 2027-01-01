use super::*;
use crate::{
    recognizer,
    speech::{Job, Model, Progress},
};

#[derive(Default, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
enum Mode {
    Off,
    #[default]
    Manual,
    Auto,
}
#[derive(Default, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct Preferences {
    mode: Mode,
    model: Model,
    compact: bool,
}
#[derive(Default)]
pub(super) struct Speech {
    prefs: Preferences,
    ready: bool,
    installed: bool,
    busy: bool,
    current: Option<Id>,
    status: String,
    expanded: HashSet<Id>,
    attempted: HashSet<Id>,
    confirm: bool,
}

impl App {
    pub(super) fn load_speech(&mut self, n: &Node) {
        self.speech.prefs = n
            .local_get("native-speech")
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.check_models();
    }
    fn check_models(&mut self) {
        let d = self.root.join("stt");
        self.speech.ready = recognizer::ready(&d, self.speech.prefs.model.key());
        self.speech.installed = d.is_dir();
    }
    fn speech_job(&mut self, job: Job) {
        if self.speech.busy {
            return;
        }
        self.speech.current = match job {
            Job::Note(id, ..) => Some(id),
            _ => None,
        };
        self.speech.busy = true;
        self.speech.status = match job {
            Job::Delete => "Удаление…",
            Job::Download(_) => "Загрузка модели…",
            Job::Note(..) => "Распознавание…",
        }
        .into();
        self.send(Action::Speech(job));
    }
    pub(super) fn speech_progress(&mut self, update: Progress) {
        let v = &mut self.speech;
        match update {
            Progress::Download(done, total) => {
                v.status = format!(
                    "Загрузка  {:.1} из {:.1} МБ",
                    done as f64 / 1e6,
                    total as f64 / 1e6
                )
            }
            Progress::Note(t, pct) => v.status = format!("{t}  {pct}%"),
            Progress::Done(result) => {
                v.busy = false;
                v.status.clear();
                v.current = None;
                if let Err(e) = result {
                    self.error = true;
                    self.notice = format!("{e:#}");
                }
                self.check_models();
            }
        }
    }
    pub(super) fn speech_settings(&mut self, ui: &mut Ui) {
        theme::section(ui, "Расшифровка голосовых", self.colors.muted);
        let before = self.speech.prefs;
        ui.add_enabled_ui(!self.speech.busy, |ui| {
            let p = &mut self.speech.prefs;
            let modes=[Mode::Manual,Mode::Auto,Mode::Off];
            let mut mode=modes.iter().position(|v|*v==p.mode).unwrap_or_default();
            theme::choice(ui,"Когда расшифровывать",&mut mode,&["По кнопке «В текст»","Автоматически","Никогда"]);
            p.mode=modes[mode];
            let mut compact=usize::from(p.compact);
            theme::choice(ui,"Показывать текст",&mut compact,&["Целиком","Две строки"]);
            p.compact=compact==1;
            let models=[Model::Auto,Model::Fast,Model::Accurate];
            let mut model=models.iter().position(|v|*v==p.model).unwrap_or_default();
            theme::choice(ui,"Модель",&mut model,&["Авто · Vosk и Whisper","Whisper base","Whisper small"]);
            p.model=models[model];
            ui.label(RichText::new("Автоматический режим использует только скачанные модели. Речь обрабатывается на устройстве.").size(13.).color(self.colors.muted));
        });
        if before != self.speech.prefs {
            self.check_models();
            self.speech.attempted.clear();
            if let Some(n) = &self.node
                && let Ok(v) = serde_json::to_vec(&self.speech.prefs)
                && let Err(e) = n.local_set("native-speech", &v)
            {
                self.error = true;
                self.notice = e.to_string();
            }
        }
        if self.speech.busy {
            if self.speech.current.is_none() {
                ui.label(&self.speech.status);
            } else {
                ui.label("Идёт расшифровка…");
            }
            return;
        }
        if self.speech.ready {
            ui.label("Модель на устройстве");
        } else {
            self.download_model(ui);
        }
        if self.speech.installed {
            if self.speech.confirm {
                ui.label(
                    "Удалить модели со всех профилей на этом устройстве? Текст останется в чатах.",
                );
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Удалить модели").clicked() {
                        self.speech.confirm = false;
                        self.speech_job(Job::Delete);
                    }
                    if ui.button("Отмена").clicked() {
                        self.speech.confirm = false;
                    }
                });
            } else if ui.button("Освободить место…").clicked() {
                self.speech.confirm = true;
            }
        }
        ui.weak("Речь распознаётся на устройстве. Модели загружаются отдельно.");
    }
    fn download_model(&mut self, ui: &mut Ui) {
        let model = self.speech.prefs.model;
        let size: u64 = recognizer::files(model.key()).iter().map(|f| f.3).sum();
        if ui
            .button(format!(
                "Скачать модель · до {} МБ",
                size.div_ceil(1_000_000)
            ))
            .clicked()
        {
            self.speech_job(Job::Download(model));
        }
    }
    pub(super) fn transcript(&mut self, ui: &mut Ui, m: &Message) {
        let p = self.speech.prefs;
        if let Some(text) = &m.transcript {
            if p.compact && text.chars().count() > 140 {
                let expanded = self.speech.expanded.contains(&m.id);
                if expanded {
                    ui.label(text);
                } else {
                    ui.label(format!("{}…", text.chars().take(140).collect::<String>()));
                }
                if ui
                    .small_button(if expanded {
                        "Свернуть"
                    } else {
                        "Показать полностью"
                    })
                    .clicked()
                    && !self.speech.expanded.remove(&m.id)
                {
                    self.speech.expanded.insert(m.id);
                }
            } else {
                ui.label(text);
            }
        } else if self.speech.current == Some(m.id) {
            ui.label(&self.speech.status);
        } else if p.mode != Mode::Off {
            if self.speech.busy {
                ui.add_enabled(false, Button::new("Расшифровать"));
            } else if !self.speech.ready {
                ui.collapsing("Расшифровать", |ui| self.download_model(ui));
            } else {
                let b = ui.button("Расшифровать");
                let manual = b.clicked();
                if manual
                    || (p.mode == Mode::Auto
                        && self.sound.live.is_none()
                        && ui.is_rect_visible(b.rect)
                        && !self.speech.attempted.contains(&m.id))
                {
                    self.speech.attempted.insert(m.id);
                    self.speech_job(Job::Note(m.id, p.model, !manual));
                }
            }
        }
    }
}
