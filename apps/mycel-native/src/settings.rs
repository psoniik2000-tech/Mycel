use super::*;
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(super) enum Page {
    #[default]
    Profile,
    Look,
    Audio,
    Network,
    Devices,
    Privacy,
    Access,
    Backup,
    Program,
    Mode,
    Data,
}
const PAGES: &[(Page, &str, &str)] = &[
    (Page::Profile, "Профиль", "profile"),
    (Page::Look, "Оформление", "palette"),
    (Page::Audio, "Голос и видео", "mic"),
    (Page::Network, "Связь и расход трафика", "wifi"),
    (Page::Program, "Приложение и уведомления", "bell"),
    (Page::Devices, "Устройства", "smartphone"),
    (Page::Privacy, "Конфиденциальность", "shield-check"),
    (Page::Access, "Вход", "lock"),
    (Page::Backup, "Резервная копия", "archive"),
    (Page::Mode, "Режим пространств", "layers"),
    (Page::Data, "Данные на устройстве", "database"),
];
impl App {
    pub(super) fn archive_only(&self) -> bool {
        self.id
            .as_ref()
            .and_then(|id| self.list.space(id))
            .is_some_and(|s| s.archive_only)
    }
    pub(super) fn settings_header(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        ui.spacing_mut().item_spacing.y = 0.;
        let (r, _) = ui.allocate_exact_size(vec2(w, 48.), Sense::hover());
        let y = r.top() + 19.;
        let mut x = r.left() + 6.;
        let title = if let Some(page) = self.page {
            let arrow = Rect::from_center_size(pos2(x + 14., y), Vec2::splat(40.));
            let resp = ui.interact(arrow, ui.id().with("settings-back"), Sense::click());
            theme::glyph(
                ui.painter(),
                arrow.center(),
                "back",
                20.,
                if resp.hovered() {
                    self.colors.text
                } else {
                    self.colors.muted
                },
            );
            if resp.on_hover_text("Назад").clicked() {
                self.page = None;
                self.sound.test = None;
            }
            x += 46.;
            PAGES.iter().find(|p| p.0 == page).unwrap().1
        } else {
            "Настройки"
        };
        ui.painter().text(
            pos2(x, y),
            Align2::LEFT_CENTER,
            title,
            theme::bold(16.),
            self.colors.text,
        );
        ui.painter().hline(
            r.expand(10.).x_range(),
            r.bottom() - 0.5,
            Stroke::new(1.0_f32, self.colors.line),
        );
    }
    fn settings_index(&mut self, ui: &mut Ui) {
        let c = self.colors;
        let width = ui.available_width();
        if !self.archive_only() {
            let (r, resp) = ui.allocate_exact_size(vec2(width, 68.), Sense::click());
            if resp.hovered() {
                ui.painter()
                    .rect_filled(r, 12, c.panel.lerp_to_gamma(c.text, 0.08));
            }
            self.face(
                ui.painter(),
                r.left_center() + vec2(28., 0.),
                20.,
                &self.inbox.profile,
                Some(self.inbox.me),
                false,
            );
            theme::glyph(
                ui.painter(),
                r.right_center() - vec2(18., 0.),
                "next",
                17.,
                c.muted,
            );
            let name = &self.account.directory.username;
            let info = if name.is_empty() {
                "Имя и аватар".to_owned()
            } else {
                format!("@{name}")
            };
            for (label, y, font, ink) in [
                (&self.inbox.profile, -11., theme::bold(15.), c.text),
                (&info, 12., FontId::proportional(13.), c.muted),
            ] {
                let mut job = egui::text::LayoutJob::simple_singleline(label.clone(), font, ink);
                job.wrap = egui::text::TextWrapping::truncate_at_width((width - 95.).max(40.));
                let g = ui.painter().layout_job(job);
                ui.painter()
                    .galley(r.left_center() + vec2(57., y - g.size().y * 0.5), g, ink);
            }
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Профиль"));
            if resp.clicked() {
                self.page = Some(Page::Profile);
            }
        }
        if !self.groups.spaces_mode {
            theme::section(ui, "Аккаунты", c.muted);
            let mut switch = None;
            let mut remove = None;
            for (i, space) in self
                .list
                .spaces
                .iter()
                .filter(|s| s.name == "Личные чаты")
                .enumerate()
            {
                let active = self.id.as_ref() == Some(&space.id);
                let label = if space.archive_only {
                    "Копия переписки".into()
                } else {
                    self.account_names
                        .get(&space.id)
                        .cloned()
                        .unwrap_or_else(|| format!("Аккаунт {}", i + 1))
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 11.;
                    let (r, res) = ui.allocate_exact_size(vec2(width - 47., 44.), Sense::click());
                    let p = ui.painter();
                    let ink = if active { c.muted } else { c.text };
                    p.rect(
                        r,
                        12,
                        if res.hovered() && !active {
                            c.selected
                        } else if active {
                            c.panel.lerp_to_gamma(c.field, 0.5)
                        } else {
                            c.field
                        },
                        Stroke::new(1.0_f32, c.line),
                        StrokeKind::Inside,
                    );
                    theme::glyph(
                        p,
                        r.left_center() + vec2(25., 0.),
                        if active { "check" } else { "profile" },
                        17.,
                        ink,
                    );
                    let mut job =
                        egui::text::LayoutJob::simple_singleline(label, theme::medium(15.), ink);
                    job.wrap =
                        egui::text::TextWrapping::truncate_at_width((r.width() - 54.).max(1.));
                    let galley = p.layout_job(job);
                    p.galley(
                        r.left_center() + vec2(42., -galley.size().y * 0.5),
                        galley,
                        ink,
                    );
                    if !active && res.on_hover_text(space_label(&self.list, space)).clicked() {
                        switch = Some(space.id.clone());
                    }
                    let (bin, del) = ui.allocate_exact_size(vec2(36., 44.), Sense::click());
                    theme::glyph(
                        ui.painter(),
                        bin.center(),
                        "trash-2",
                        20.,
                        if del.hovered() {
                            Color32::LIGHT_RED
                        } else {
                            c.muted
                        },
                    );
                    if del.on_hover_text("Удалить с устройства").clicked() {
                        remove = Some(space.id.clone());
                    }
                });
            }
            if let Some(id) = switch {
                self.switch_to(
                    groups::Created {
                        id,
                        password: Zeroizing::default(),
                        warning: None,
                    },
                    false,
                );
            }
            if let Some(id) = remove
                && self.can_switch()
            {
                self.groups.removing = Some(id);
                self.send(Action::Lock);
            }
            if theme::wide_button(ui, "Добавить аккаунт") && self.can_switch() {
                self.groups.add_profile = true;
                self.send(Action::Lock);
            }
        }
        theme::section(ui, "Настройки", c.muted);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for &(page, title, icon) in PAGES {
                if page == Page::Profile
                    || self.archive_only()
                        && !matches!(
                            page,
                            Page::Look | Page::Backup | Page::Program | Page::Data | Page::Access
                        )
                {
                    continue;
                }
                let (r, resp) = ui.allocate_exact_size(vec2(width, 45.75), Sense::click());
                let hover = ui.ctx().animate_bool_with_time(
                    resp.id,
                    resp.hovered(),
                    ui.style().animation_time,
                );
                if hover > 0. {
                    ui.painter()
                        .rect_filled(r, 12, c.panel.lerp_to_gamma(c.text, hover * 0.08));
                }
                theme::glyph(
                    ui.painter(),
                    r.left_center() + vec2(19.5, 0.),
                    icon,
                    19.,
                    c.accent,
                );
                theme::glyph(
                    ui.painter(),
                    r.right_center() - vec2(18., 0.),
                    "next",
                    16.,
                    c.muted,
                );
                let text = ui.painter().layout(
                    title.to_owned(),
                    theme::medium(15.),
                    c.text,
                    (width - 77.).max(55.),
                );
                ui.painter().galley(
                    r.left_center() + vec2(40., -text.size().y * 0.5),
                    text,
                    c.text,
                );
                resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
                if resp.clicked() {
                    self.page = Some(page);
                }
            }
        });
        if theme::wide_button(ui, "Группы и профили") {
            self.groups.switcher = true;
        }
        if theme::wide_button(ui, "Закрыть профиль") && self.can_switch() {
            self.send(Action::Lock);
        }
    }
    pub(super) fn settings_panel(&mut self, ui: &mut Ui) {
        let page = self.page;
        let width = ui.available_width();
        ScrollArea::vertical()
            .id_salt(("settings", page))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 6,
                        right: 7,
                        top: 14,
                        bottom: 30,
                    })
                    .show(ui, |ui| {
                        ui.set_width((width - 13.).max(100.));
                        ui.spacing_mut().item_spacing.y = 12.;
                        ui.spacing_mut().text_edit_width = ui.available_width() - 12.;
                        ui.spacing_mut().slider_width = (ui.available_width() - 48.).max(80.);
                        ui.spacing_mut().combo_width = (ui.available_width() - 16.).min(200.);
                        let Some(page) = page else {
                            self.settings_index(ui);
                            return;
                        };
                        self.settings_content(ui, page);
                    });
            });
    }

    fn settings_content(&mut self, ui: &mut Ui, page: Page) {
        match page {
            Page::Profile => self.profile_page(ui),
            Page::Look => self.appearance_page(ui),
            Page::Audio => {
                if let Err(e) = self.sound.audio_page(ui, self.node.as_ref()) {
                    self.notice = e;
                    self.error = true;
                }
            }
            Page::Network => self.network_page(ui),

            Page::Devices => self.devices_ui(ui),
            Page::Privacy => self.privacy_page(ui),
            Page::Access => self.access_page(ui),
            Page::Backup => self.archive_page(ui),
            Page::Program => {
                self.notifications_page(ui);
                self.program_page(ui);
            }
            Page::Data => {
                ui.strong(&self.inbox.name);
                ui.weak("Зашифрованная база хранится здесь");
                if let Some(id) = self.id.clone() {
                    let path = crate::spaces::dir(&self.root, &id);
                    ui.add(Label::new(path.to_string_lossy()).wrap().selectable(true));
                    if ui.button("Сменить аккаунт или пространство").clicked()
                    {
                        self.groups.switcher = true;
                    }
                    if ui.button("Сделать резервную копию").clicked() {
                        self.page = Some(Page::Backup);
                    }
                    ui.separator();
                    if ui
                        .button(
                            RichText::new("Удалить с этого устройства").color(Color32::LIGHT_RED),
                        )
                        .clicked()
                        && self.can_switch()
                    {
                        self.groups.removing = Some(id);
                        self.send(Action::Lock);
                    }
                }
            }
            Page::Mode => {
                if theme::toggle(
                    ui,
                    "Режим пространств",
                    &mut self.groups.spaces_mode,
                    self.colors,
                ) && let Some(n) = &self.node
                    && let Err(e) =
                        n.local_set("native-spaces-mode", &[u8::from(self.groups.spaces_mode)])
                {
                    self.groups.spaces_mode = !self.groups.spaces_mode;
                    self.notice = e.to_string();
                    self.error = true;
                }
                ui.weak("Переключайтесь между сообществами и аккаунтами. История каждого пространства остаётся на устройстве.");
                #[cfg(windows)]
                        ui.weak("В режиме пространств в разделе «Связь и расход трафика» можно включить собственный якорь. Смена режима не останавливает запущенный якорь.");
                if ui.button("Группы и профили").clicked() {
                    self.groups.switcher = true;
                }
            }
        }
    }

    fn appearance_page(&mut self, ui: &mut Ui) {
        let before = self.appearance;
        self.appearance.choose(ui, &self.art);
        let light = self.appearance.palette(ui.ctx()).light;
        let i = light as usize;
        if theme::wide_button(
            ui,
            if self.art.photo[i].is_some() {
                "Заменить своё фото"
            } else {
                "Выбрать своё фото"
            },
        ) {
            #[cfg(not(target_os = "android"))]
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Фото", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
            {
                self.send(Action::Wallpaper(path, light));
            }
            #[cfg(target_os = "android")]
            if let Err(e) = crate::android::pick_photo(
                self.tx.clone(),
                crate::android::PhotoTarget::Wallpaper(light),
            ) {
                self.error = true;
                self.notice = e;
            }
        }
        if self.art.photo[i].is_some()
            && ui.button("Удалить фотообои").clicked()
            && let Some(n) = &self.node
        {
            match n.local_set(WALL_KEYS[i], &[]) {
                Ok(()) => {
                    self.art.photo[i] = None;
                    let w = self.appearance.wallpaper(light);
                    if *w == Wallpaper::Photo {
                        *w = Wallpaper::Mycel;
                    }
                }
                Err(e) => {
                    self.error = true;
                    self.notice = e.to_string();
                }
            }
        }
        if before != self.appearance {
            self.save_appearance();
            let look = self.appearance.look();
            if before.look() != look
                && !self.archive_only()
                && let Some(n) = &self.node
            {
                match n.set_setting("look", look.as_bytes().to_vec()) {
                    Ok(()) => self.tools.look = Some(look),
                    Err(e) => {
                        self.notice = e.to_string();
                        self.error = true;
                    }
                }
            }
        }
    }
    fn notifications_page(&mut self, ui: &mut Ui) {
        let prev = self.notifications;
        let c = self.colors;
        let prefs = &mut self.notifications;
        theme::toggle(ui, "Звук входящих сообщений", &mut prefs.sound, c);
        theme::toggle(ui, "Звук отправки", &mut prefs.sent, c);
        theme::toggle(ui, "Предпросмотр ссылок", &mut prefs.links, c);
        ui.label(
            RichText::new(
                "При отправке ссылки ваше устройство загрузит страницу для предпросмотра.",
            )
            .size(13.)
            .color(c.muted),
        );
        ui.collapsing("Дополнительные настройки", |ui| {
            theme::toggle(ui, "Уведомления о сообщениях", &mut prefs.enabled, c);
            theme::toggle(
                ui,
                "Показывать имя и текст сообщения",
                &mut prefs.preview,
                c,
            );
            if theme::toggle(
                ui,
                "Загружать видимые фото до 10 МБ",
                &mut prefs.auto_photos,
                c,
            ) {
                self.files.clear_auto();
            }
        });
        if prev != self.notifications
            && let Some(n) = &self.node
            && let Err(e) = self.notifications.save(n)
        {
            self.error = true;
            self.notice = e.to_string();
        }
        #[cfg(target_os = "android")]
        {
            if prev.sound != self.notifications.sound
                && let Some(id) = &self.id
            {
                crate::notices::push::message_sound(id, self.notifications.sound);
            }
            if ui.button("Системные настройки уведомлений").clicked() {
                crate::android::notification_settings();
            }
            let mut bg = crate::android::background(None);
            if theme::toggle(ui, "Постоянная связь в фоне", &mut bg, c) {
                crate::android::background(Some(bg));
            }
            ui.weak("Повышает расход батареи и трафика. После принудительной остановки откройте приложение снова.");
        }
    }
    fn privacy_page(&mut self, ui: &mut Ui) {
        if let Some(n) = &self.node {
            use mycel_core::Who;
            let mut privacy = n.privacy();
            let before = privacy;
            for (title, v, hint) in [
                (
                    "Кто видит, когда я в сети",
                    &mut privacy.last_seen,
                    "Если вы скрыли время захода от человека, его точное время вам тоже не видно.",
                ),
                (
                    "Кто может звонить",
                    &mut privacy.calls,
                    "Остальные звонки отклоняются без сигнала.",
                ),
            ] {
                let options = [Who::Everyone, Who::Contacts, Who::Nobody];
                let mut index = options.iter().position(|k| k == v).unwrap_or_default();
                theme::choice(ui, title, &mut index, &["Все", "Мои контакты", "Никто"]);
                *v = options[index];
                ui.label(RichText::new(hint).size(13.).color(self.colors.muted));
            }
            theme::toggle(
                ui,
                "Отчёты о прочтении и прослушивании",
                &mut privacy.read_receipts,
                self.colors,
            );
            ui.label(
                RichText::new("В личных чатах это действует для обоих собеседников.")
                    .size(13.)
                    .color(self.colors.muted),
            );
            theme::toggle(
                ui,
                "Находить меня по имени пользователя",
                &mut privacy.findable,
                self.colors,
            );
            ui.label(
                RichText::new("Если выключить поиск, вас можно добавить по приглашению.")
                    .size(13.)
                    .color(self.colors.muted),
            );
            if privacy != before
                && let Err(e) = n.set_privacy(privacy)
            {
                self.notice = e.to_string();
                self.error = true;
            }
        }
    }
}
