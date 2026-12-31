use super::*;
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(super) enum Page {
    #[default]
    Profile,
    Look,
    Audio,
    Speech,
    Network,
    Devices,
    Notifications,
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
    (Page::Speech, "Расшифровка голосовых", "mic"),
    (Page::Network, "Связь и расход трафика", "wifi"),
    (Page::Notifications, "Уведомления", "bell"),
    (Page::Devices, "Устройства", "devices"),
    (Page::Privacy, "Конфиденциальность", "shield"),
    (Page::Access, "Вход", "lock"),
    (Page::Backup, "Резервная копия", "archive"),
    (Page::Program, "Приложение", "gear"),
    (Page::Mode, "Режим пространств", "groups"),
    (Page::Data, "Данные на устройстве", "folder"),
];
impl App {
    pub(super) fn archive_only(&self) -> bool {
        self.id
            .as_ref()
            .and_then(|id| self.list.space(id))
            .is_some_and(|s| s.archive_only)
    }
    fn selected_page(&self) -> Page {
        self.page.unwrap_or_else(|| {
            if self.archive_only() {
                Page::Look
            } else {
                Page::Profile
            }
        })
    }
    pub(super) fn settings_index(&mut self, ui: &mut Ui) {
        ScrollArea::vertical()
            .id_salt("setting-menu")
            .show(ui, |ui| {
                let profile = ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(48.), Sense::hover());
                    self.face(
                        ui.painter(),
                        r.center(),
                        21.,
                        &self.inbox.profile,
                        Some(self.inbox.me),
                        false,
                    );
                    ui.vertical(|ui| {
                        ui.add(
                            Label::new(RichText::new(&self.inbox.profile).strong().size(17.))
                                .truncate(),
                        );
                        ui.add(
                            Label::new(RichText::new(&self.inbox.name).color(self.colors.muted))
                                .truncate(),
                        );
                    });
                });
                if profile.response.interact(Sense::click()).clicked() {
                    self.page = Some(Page::Profile);
                }
                if !self.groups.spaces_mode {
                    ui.label(RichText::new("Аккаунты").font(theme::bold(15.)));
                    let mut switch = None;
                    for space in &self.list.spaces {
                        if space.name == "Личные чаты"
                            && self.id.as_ref() != Some(&space.id)
                            && ui
                                .add_sized(
                                    [ui.available_width(), 34.],
                                    Button::new(space_label(&self.list, space)).truncate(),
                                )
                                .clicked()
                        {
                            switch = Some(space.id.clone());
                        }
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
                    if ui.button("+  Добавить аккаунт").clicked() && self.can_switch()
                    {
                        self.groups.add_profile = true;
                        self.send(Action::Lock);
                    }
                    ui.separator();
                }
                ui.label(RichText::new("Настройки").font(theme::bold(15.)));
                for &(page, title, icon) in PAGES {
                    if page == Page::Profile {
                        continue;
                    }
                    if self.archive_only()
                        && !matches!(
                            page,
                            Page::Look | Page::Backup | Page::Program | Page::Data | Page::Access
                        )
                    {
                        continue;
                    }
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::click());
                    if resp.hovered() || self.page == Some(page) {
                        ui.painter().rect_filled(rect, 12, self.colors.selected);
                    }
                    theme::glyph(
                        ui.painter(),
                        rect.left_center() + vec2(20., 0.),
                        icon,
                        19.,
                        self.colors.accent,
                    );
                    theme::glyph(
                        ui.painter(),
                        rect.right_center() - vec2(16., 0.),
                        "next",
                        16.,
                        self.colors.muted,
                    );
                    let text = ui.painter().layout(
                        title.to_owned(),
                        FontId::proportional(14.),
                        self.colors.text,
                        (rect.width() - 72.).max(50.),
                    );
                    ui.painter().galley(
                        rect.left_center() + vec2(40., -text.size().y * 0.5),
                        text,
                        self.colors.text,
                    );
                    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
                    if resp.clicked() {
                        self.page = Some(page);
                    }
                }
                ui.separator();
                if ui.button("Группы и профили").clicked() {
                    self.groups.switcher = true;
                }
                if ui.button("Закрыть профиль").clicked() && self.can_switch() {
                    self.send(Action::Lock);
                }
                ui.weak(concat!("Mycel  ", env!("CARGO_PKG_VERSION"), " · Rust"));
            });
    }
    pub(super) fn settings_body(&mut self, ui: &mut Ui, mobile: bool) {
        let page = self.selected_page();
        let title = PAGES.iter().find(|p| p.0 == page).unwrap().1;
        ui.horizontal(|ui| {
            if mobile && icon_button(ui, "back", "Назад", false, self.colors.panel, 34.) {
                self.page = None;
            }
            ui.heading(title);
        });
        ui.separator();
        ScrollArea::vertical()
            .id_salt(("settings", page))
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(660.));
                ui.spacing_mut().item_spacing.y = 11.;
                ui.style_mut().spacing.text_edit_width = ui.available_width() - 16.;
                match page {
                    Page::Profile => self.profile_page(ui),
                    Page::Look => self.appearance_page(ui),
                    Page::Audio => {
                        if let Err(e) = self.sound.audio_page(ui, self.node.as_ref()) {
                            self.notice = e;
                            self.error = true;
                        }
                    }
                    Page::Speech => self.speech_settings(ui),
                    Page::Network => self.network_page(ui),
                    Page::Notifications => self.notifications_page(ui),
                    Page::Devices => self.devices_ui(ui),
                    Page::Privacy => self.privacy_page(ui),
                    Page::Access => self.access_page(ui),
                    Page::Backup => self.archive_page(ui),
                    Page::Program => self.program_page(ui),
                    Page::Data => {
                        ui.strong(&self.inbox.name);
                        ui.weak("Зашифрованная база хранится здесь");
                        if let Some(id) = self.id.clone() {
                            let path = crate::spaces::dir(&self.root, &id);
                            ui.add(Label::new(path.to_string_lossy()).wrap().selectable(true));
                            if ui.button("Сменить аккаунт или пространство").clicked() {
                                self.groups.switcher = true;
                            }
                            if ui.button("Сделать резервную копию").clicked() { self.page = Some(Page::Backup); }
                            ui.separator();
                            if ui.button(RichText::new("Удалить с этого устройства").color(Color32::LIGHT_RED)).clicked()
                                && self.can_switch() {
                                self.groups.removing=Some(id);
                                self.send(Action::Lock);
                            }
                        }
                    }
                    Page::Mode => {
                        if ui.checkbox(&mut self.groups.spaces_mode,"Режим пространств").changed()
                            && let Some(n)=&self.node
                            && let Err(e)=n.local_set("native-spaces-mode",&[u8::from(self.groups.spaces_mode)]) {
                            self.groups.spaces_mode=!self.groups.spaces_mode;
                            self.notice=e.to_string();
                            self.error=true;
                        }
                        ui.weak("Переключайтесь между сообществами и аккаунтами. История каждого пространства остаётся на устройстве.");
                        #[cfg(windows)]
                        ui.weak("В режиме пространств в разделе «Связь и расход трафика» можно включить собственный якорь. Смена режима не останавливает запущенный якорь.");
                        if ui.button("Группы и профили").clicked() { self.groups.switcher=true; }
                    }
                }
            });
    }
    fn appearance_page(&mut self, ui: &mut Ui) {
        let before = self.appearance;
        self.appearance.choose(ui, &self.art);
        let light = self.appearance.palette(ui.ctx()).light;
        let i = light as usize;
        if ui
            .button(if self.art.photo[i].is_some() {
                "Заменить своё фото"
            } else {
                "Выбрать своё фото"
            })
            .clicked()
        {
            #[cfg(not(target_os = "android"))]
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Фото", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
            {
                self.send(Action::Wallpaper(path, light));
            }
            #[cfg(target_os = "android")]
            if let Err(e) = crate::android::wallpaper(self.tx.clone(), light) {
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
        ui.checkbox(&mut self.notifications.enabled, "Уведомления о сообщениях");
        ui.checkbox(
            &mut self.notifications.preview,
            "Показывать имя и текст сообщения",
        );
        ui.checkbox(&mut self.notifications.sound, "Звук входящих сообщений");
        ui.checkbox(&mut self.notifications.sent, "Звук отправки сообщения");
        ui.checkbox(
            &mut self.notifications.links,
            "Предпросмотр отправляемых ссылок",
        )
        .on_hover_text("При отправке Mycel обращается к сайту за заголовком и картинкой");
        if ui
            .checkbox(
                &mut self.notifications.auto_photos,
                "Загружать видимые фото до 10 МБ",
            )
            .changed()
        {
            self.files.clear_auto();
        }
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
            if ui.checkbox(&mut bg, "Постоянная связь в фоне").changed() {
                crate::android::background(Some(bg));
            }
            ui.weak("Повышает расход батареи и трафика. После принудительной остановки откройте приложение снова.");
        }
        ui.weak("Отдельный чат можно отключить в его меню. Упоминания остаются включёнными.");
    }
    fn privacy_page(&mut self, ui: &mut Ui) {
        if let Some(n) = &self.node {
            use mycel_core::Who;
            let mut privacy = n.privacy();
            let before = privacy;
            ui.strong("Конфиденциальность");
            for (title, v) in [
                ("Статус в сети", &mut privacy.last_seen),
                ("Входящие звонки", &mut privacy.calls),
            ] {
                ui.label(title);
                ui.horizontal_wrapped(|ui| {
                    for (label, k) in [
                        ("Все", Who::Everyone),
                        ("Контакты", Who::Contacts),
                        ("Никто", Who::Nobody),
                    ] {
                        ui.selectable_value(v, k, label);
                    }
                });
            }
            ui.checkbox(&mut privacy.read_receipts, "Отчёты о прочтении");
            ui.checkbox(&mut privacy.findable, "Поиск по имени");
            if privacy != before
                && let Err(e) = n.set_privacy(privacy)
            {
                self.notice = e.to_string();
                self.error = true;
            }
        }
    }
}
