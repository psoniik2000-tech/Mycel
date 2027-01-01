use super::*;
use archive::{Job, Outcome, PHRASE, Pick, Secret};

#[derive(Default)]
pub(super) struct Backup {
    pub restore: bool,
    selected: Option<archive::ImportFile>,
    pub busy: bool,
    server: String,
    remote: bool,
    phrase: bool,
    key: Secret,
    repeat: Secret,
    words: Secret,
    saved: bool,
    has_phrase: Option<bool>,
    text_only: bool,
    all: bool,
    chat: Option<Chat>,
}

fn password(ui: &mut Ui, v: &mut Secret, hint: &str) {
    theme::field(
        ui,
        TextEdit::singleline(&mut **v)
            .hint_text(RichText::new(hint).color(ui.visuals().weak_text_color()))
            .password(true),
    );
}

impl App {
    // At first launch there is no session to receive the Android picker callback.
    fn records_sender(&mut self, ctx: &Context) -> UnboundedSender<Action> {
        self.backup.busy = true;
        self.notice.clear();
        if self.node.is_some() {
            return self.tx.clone();
        }
        let (tx, mut actions) = mpsc::unbounded_channel();
        let (updates, rx) = mpsc::unbounded_channel();
        self.rx = rx;
        let p = Pipe {
            tx: updates,
            ctx: ctx.clone(),
        };
        let root = self.root.clone();
        self.task = Some(tokio::spawn(async move {
            if let Some(Action::Records(job)) = actions.recv().await {
                p.send(Update::Records(archive::run(job, &root, None).await));
            }
        }));
        tx
    }
    fn records(&mut self, ctx: &Context, job: Job) {
        if self.records_sender(ctx).send(Action::Records(job)).is_err() {
            self.records_result(Err(anyhow::anyhow!("Профиль закрыт")));
        }
    }
    fn pick_archive(&mut self, ctx: &Context, pick: Pick) {
        #[cfg(not(target_os = "android"))]
        {
            let dialog = rfd::FileDialog::new();
            if let Pick::Restore = pick {
                if let Some(path) = dialog
                    .add_filter("Копии Mycel", &["mycelbak", "mycel"])
                    .pick_file()
                {
                    self.backup.selected = Some(path);
                }
            } else if let Some(path) = dialog.set_file_name(pick.filename()).save_file() {
                match std::fs::File::create_new(path) {
                    Ok(file) => self.records(ctx, Job::Write(pick, file)),
                    Err(e) => self.records_result(Err(e.into())),
                }
            }
        }
        #[cfg(target_os = "android")]
        if let Err(e) = crate::android::archive(self.records_sender(ctx), pick) {
            self.records_result(Err(anyhow::anyhow!(e)));
        }
    }
    pub(super) fn records_result(&mut self, result: anyhow::Result<Outcome>) {
        self.backup.busy = false;
        self.error = false;
        match result {
            Ok(Outcome::Saved(info)) => {
                self.backup.key = Secret::default();
                self.backup.repeat = Secret::default();
                self.notice = info;
            }
            Ok(Outcome::Added(first)) => {
                self.backup = Default::default();
                self.reload();
                if self.node.is_none() {
                    self.id = Some(first);
                    self.password = Secret::default();
                    self.notice = "Архив добавлен. Введите пароль копии или её 24 слова.".into();
                } else {
                    self.groups.switcher = true;
                    self.notice =
                        "Архив добавлен отдельно. Откройте его с паролем копии или фразой.".into();
                }
            }
            #[cfg(target_os = "android")]
            Ok(Outcome::Selected(path)) => self.backup.selected = Some(path),
            #[cfg(target_os = "android")]
            Ok(Outcome::Cancelled) => {}
            Err(e) => {
                self.notice = format!("{e:#}");
                self.error = true;
            }
        }
    }
    pub(super) fn open_restore(&mut self) {
        self.backup = Backup {
            restore: true,
            server: self
                .account
                .directory
                .server
                .split_whitespace()
                .next()
                .unwrap_or(account::DEFAULT_SERVER)
                .to_owned(),
            ..Default::default()
        };
        self.notice.clear();
    }
    pub(super) fn restore_form(&mut self, ui: &mut Ui) {
        theme::section(ui, "Восстановить переписку", self.colors.muted);
        ui.weak("История откроется в отдельном архиве для чтения. Текущие переписки сохранятся.");
        if self.backup.busy {
            ui.spinner();
            ui.label("Открываем копию…");
            return;
        }
        theme::toggle(
            ui,
            "Восстановить текст с сервера",
            &mut self.backup.remote,
            self.colors,
        );
        if self.backup.remote {
            ui.label("Сервер копии");
            theme::field(ui, TextEdit::singleline(&mut self.backup.server));
        } else {
            if theme::wide_button(
                ui,
                if self.backup.selected.is_some() {
                    "Выбрать другой файл"
                } else {
                    "Выбрать файл .mycelbak"
                },
            ) {
                self.pick_archive(ui.ctx(), Pick::Restore);
            }
            if let Some(name) = self
                .backup
                .selected
                .as_ref()
                .and_then(|path| path.file_name())
            {
                ui.add(Label::new(name.to_string_lossy()).truncate());
            }
            theme::toggle(
                ui,
                "По фразе из 24 слов",
                &mut self.backup.phrase,
                self.colors,
            );
        }
        let words = self.backup.remote || self.backup.phrase;
        password(
            ui,
            &mut self.backup.key,
            if words {
                "Все 24 слова по порядку"
            } else {
                "Пароль копии"
            },
        );
        let ready =
            !self.backup.key.is_empty() && (self.backup.remote || self.backup.selected.is_some());
        if theme::primary(ui, "Восстановить", self.colors, ready) {
            let key = if words {
                match mycel_core::backup::phrase(&self.backup.key) {
                    Ok(v) => Secret::new(v),
                    Err(_) => {
                        self.error = true;
                        self.notice = "Проверьте 24 слова и их порядок".into();
                        return;
                    }
                }
            } else {
                self.backup.key.clone()
            };
            if self.backup.remote {
                self.records(ui.ctx(), Job::Download(self.backup.server.clone(), key));
            } else if let Some(file) = self.backup.selected.clone() {
                self.records(ui.ctx(), Job::Import(key, file));
            }
        }
        if theme::wide_button(ui, "Отмена") {
            self.backup = Default::default();
        }
    }

    pub(super) fn archive_page(&mut self, ui: &mut Ui) {
        if self.backup.restore {
            self.restore_form(ui);
            return;
        }
        if self.backup.busy {
            ui.spinner();
            ui.label("Работа с копией…");
            return;
        }
        let c = self.colors;
        theme::hint(
            ui,
            "Копия содержит историю и скачанные файлы. Ключи устройства в неё не входят. Для продолжения общения понадобится приглашение или привязка устройства.",
            c,
        );
        if !self.backup.phrase {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 9.;
                password(ui, &mut self.backup.key, "Пароль копии");
                password(ui, &mut self.backup.repeat, "Повторите пароль");
            });
        }
        let mut media = !self.backup.text_only;
        if theme::toggle(ui, "Включить скачанные файлы", &mut media, c) {
            self.backup.text_only = !media;
        }
        if self.list.spaces.len() > 1 {
            theme::toggle(
                ui,
                "Включить другие профили с сохранённым паролем",
                &mut self.backup.all,
                c,
            );
        }
        if self.backup.phrase
            || !self.backup.words.is_empty()
            || *self
                .backup
                .has_phrase
                .get_or_insert_with(|| crate::vault::load(&self.root, PHRASE).is_some())
        {
            theme::toggle(
                ui,
                "Использовать сохранённую фразу восстановления",
                &mut self.backup.phrase,
                c,
            );
        }
        let valid = self.backup.phrase
            || (!self.backup.key.is_empty() && self.backup.key == self.backup.repeat);
        if theme::primary(ui, "Создать копию", c, valid) {
            let key = if self.backup.phrase {
                crate::vault::load(&self.root, PHRASE).map(Secret::new)
            } else {
                Some(self.backup.key.clone())
            };
            if let Some(key) = key {
                self.pick_archive(
                    ui.ctx(),
                    Pick::Save {
                        key,
                        media: !self.backup.text_only,
                        all: self.backup.all,
                    },
                );
            } else {
                self.error = true;
                self.notice = "Сначала сохраните фразу восстановления".into();
            }
        }
        if theme::wide_button(ui, "Восстановить из копии") {
            self.open_restore();
            return;
        }
        theme::section(ui, "Фраза восстановления", c.muted);
        ui.weak(
            "Запишите 24 слова в безопасном месте. Для старых копий понадобится прежняя фраза.",
        );
        if self.backup.words.is_empty() {
            if theme::wide_button(ui, "Создать фразу") {
                match mycel_core::backup::new_phrase() {
                    Ok(v) => self.backup.words = Secret::new(v),
                    Err(e) => self.records_result(Err(e)),
                }
            }
            if !self.account.directory.username.is_empty()
                && ui
                    .button("Включить восстановление аккаунта по сохранённой фразе")
                    .clicked()
            {
                if let Some(v) = crate::vault::load(&self.root, PHRASE) {
                    self.account_request(account::Command::Phrase(Secret::new(v)));
                } else {
                    self.error = true;
                    self.notice = "Сначала сохраните фразу восстановления".into();
                }
            }
        } else {
            ui.add(Label::new(self.backup.words.as_str()).wrap());
            ui.checkbox(&mut self.backup.saved, "Я записал все слова");
            if ui
                .add_enabled(
                    self.backup.saved,
                    Button::new("Сохранить в системном хранилище"),
                )
                .clicked()
            {
                match crate::vault::save(&self.root, PHRASE, &self.backup.words) {
                    Ok(()) => {
                        self.backup.words = Secret::default();
                        self.backup.saved = false;
                        self.backup.has_phrase = Some(true);
                        self.backup.phrase = true;
                        self.notice = "Фраза сохранена".into();
                        self.error = false;
                    }
                    Err(e) => {
                        self.notice = e;
                        self.error = true;
                    }
                }
            }
            if ui.button("Отмена").clicked() {
                self.backup.words = Secret::default();
                self.backup.saved = false;
            }
        }
        ui.collapsing("Сохранить текст на сервере",|ui|{
            ui.weak("Сохранится зашифрованная текстовая копия открытого аккаунта. Она заменит предыдущую копию на выбранном сервере для этой фразы.");
            if self.backup.server.is_empty(){self.backup.server=self.account.directory.server.split_whitespace().next().unwrap_or(account::DEFAULT_SERVER).to_owned();}
            theme::field(ui,TextEdit::singleline(&mut self.backup.server));
            if ui.button("Загрузить зашифрованный текст").clicked(){
                self.records(ui.ctx(),Job::Upload(self.backup.server.clone()));
            }
        });
        if !self.inbox.rows.is_empty() {
            ui.separator();
            ui.strong("Экспорт переписки");
            ui.weak("HTML-файл будет доступен без пароля и включит скачанные вложения.");
            let data = self.inbox.clone();
            let current = self.backup.chat.get_or_insert(data.rows[0].chat);
            egui::ComboBox::from_id_salt("export-chat")
                .selected_text(
                    data.rows
                        .iter()
                        .find(|r| r.chat == *current)
                        .map_or("Выберите чат", |r| &r.title),
                )
                .show_ui(ui, |ui| {
                    for r in &data.rows {
                        ui.selectable_value(current, r.chat, &r.title);
                    }
                });
            let c = *current;
            if ui.button("Экспортировать в HTML").clicked() {
                self.pick_archive(ui.ctx(), Pick::Html(c));
            }
        }
    }
}
