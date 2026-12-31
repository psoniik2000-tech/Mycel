use super::*;
use archive::{Job, Outcome, PHRASE, Pick, Secret};

#[derive(Default)]
pub(super) struct Backup {
    pub restore: bool,
    pub busy: bool,
    server: String,
    remote: bool,
    phrase: bool,
    key: Secret,
    repeat: Secret,
    words: Secret,
    saved: bool,
    text_only: bool,
    all: bool,
    chat: Option<Chat>,
}

fn password(ui: &mut Ui, v: &mut Secret, hint: &str) {
    ui.add(
        TextEdit::singleline(&mut **v)
            .hint_text(hint)
            .password(true)
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(10, 9)),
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
            if let Pick::Restore(key) = pick {
                if let Some(path) = dialog
                    .add_filter("Копии Mycel", &["mycelbak", "mycel"])
                    .pick_file()
                {
                    self.records(ctx, Job::Import(key, path));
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
        ui.strong("Восстановить переписку");
        ui.weak("История откроется в отдельном архиве для чтения. Текущие переписки сохранятся.");
        if self.backup.busy {
            ui.spinner();
            ui.label("Открываем копию…");
            return;
        }
        ui.checkbox(&mut self.backup.remote, "Восстановить текст с сервера");
        if self.backup.remote {
            ui.label("Сервер копии");
            ui.add(TextEdit::singleline(&mut self.backup.server).desired_width(f32::INFINITY));
        } else {
            ui.checkbox(&mut self.backup.phrase, "По фразе из 24 слов");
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
        let prompt = if self.backup.remote {
            "Получить копию"
        } else {
            "Выбрать файл копии"
        };
        if ui
            .add_enabled(
                !self.backup.key.is_empty(),
                Button::new(prompt).min_size(vec2(0., 38.)),
            )
            .clicked()
        {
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
            } else {
                self.pick_archive(ui.ctx(), Pick::Restore(key));
            }
        }
        if ui.button("Назад").clicked() {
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
        ui.weak("В копии сохранятся история и выбранные файлы. Ключи устройства в неё не входят.");
        if self.list.spaces.len() > 1 {
            ui.checkbox(
                &mut self.backup.all,
                "Включить другие профили с сохранённым паролем",
            );
        }
        ui.checkbox(
            &mut self.backup.text_only,
            "Только сообщения без скачанных файлов",
        );
        ui.checkbox(
            &mut self.backup.phrase,
            "Использовать сохранённую фразу восстановления",
        );
        if !self.backup.phrase {
            password(ui, &mut self.backup.key, "Пароль копии");
            password(ui, &mut self.backup.repeat, "Повторите пароль");
        }
        let valid = self.backup.phrase
            || (!self.backup.key.is_empty() && self.backup.key == self.backup.repeat);
        if ui
            .add_enabled(
                valid,
                Button::new("Сохранить копию").min_size(vec2(0., 38.)),
            )
            .clicked()
        {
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
        if ui.button("Восстановить из копии").clicked() {
            self.open_restore();
            return;
        }
        ui.separator();
        ui.strong("Фраза восстановления");
        ui.weak(
            "Запишите 24 слова в безопасном месте. Для старых копий понадобится прежняя фраза.",
        );
        if self.backup.words.is_empty() {
            if ui.button("Создать новую фразу").clicked() {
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
            ui.add(TextEdit::singleline(&mut self.backup.server).desired_width(f32::INFINITY));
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
