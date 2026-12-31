use super::*;
use account::Method;

#[derive(Default)]
pub(super) struct Auth {
    pub form: bool,
    pub join: bool,
    repeat: Zeroizing<String>,
    forgot: bool,
    remove: bool,
    confirmed: bool,
    accounts: bool,
}
fn choice(ui: &mut Ui, label: &str, colors: Palette, primary: bool) -> bool {
    let (fill, fg) = if primary {
        (
            colors.accent,
            if colors.accent == GOLD { RAIL } else { WHITE },
        )
    } else {
        (colors.field, colors.text)
    };
    ui.add_sized(
        [ui.available_width(), 43.],
        Button::new(RichText::new(label).size(15.).strong().color(fg))
            .corner_radius(12)
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, colors.line)),
    )
    .clicked()
}
fn option(ui: &mut Ui, label: &str, icon: &str, c: Palette) -> bool {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 43.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    let p = ui.painter();
    if response.hovered() || response.has_focus() {
        p.rect_filled(r, 10, c.field);
    }
    draw_icon(
        p,
        r.left_center() + vec2(15., 0.),
        icon,
        c.muted,
        c.panel,
        false,
    );
    let g = p.layout(
        label.into(),
        FontId::proportional(15.),
        c.text,
        r.width() - 57.,
    );
    p.galley(r.left_center() + vec2(36., -g.size().y * 0.5), g, c.text);
    let end = r.right_center() - vec2(12., 0.);
    p.add(Shape::line(
        vec![end - vec2(2., 4.), end + vec2(2., 0.), end + vec2(-2., 4.)],
        Stroke::new(1.6_f32, c.muted),
    ));
    response.clicked()
}

impl App {
    pub(super) fn auth_back(&mut self, accounts: bool) {
        self.auth = Auth {
            accounts,
            ..Default::default()
        };
        self.password = Zeroizing::default();
        self.account.credentials.phrase = Zeroizing::default();
        self.invite.clear();
        self.notice.clear();
        self.id = None;
    }
    fn welcome(&mut self, ui: &mut Ui) {
        let c = self.colors;
        if self.auth.accounts && !self.list.spaces.is_empty() {
            ui.heading("Профили на устройстве");
            let mut select = None;
            for space in &self.list.spaces {
                if choice(ui, &space_label(&self.list, space), c, false) {
                    select = Some(space.id.clone());
                }
            }
            if let Some(id) = select {
                self.auth = Default::default();
                self.id = Some(id);
                self.password = Zeroizing::default();
            }
            if choice(ui, "+  Новый профиль", c, true) {
                self.auth_back(false);
            }
        } else {
            ui.label(RichText::new("Добро пожаловать").size(24.).strong());
            ui.add_space(4.);
            for (method, label, join, icon) in [
                (Method::Register, "Зарегистрироваться", false, ""),
                (Method::Password, "Войти в аккаунт", false, ""),
                (Method::Local, "Создать пространство", false, "hash"),
                (Method::Local, "Вступить по ссылке", true, "link"),
                (Method::Device, "Привязать устройство", true, "devices"),
                (Method::Phrase, "Восстановить по 24 словам", false, "lock"),
            ] {
                if method == Method::Local && !join {
                    ui.add_space(4.);
                    ui.separator();
                    ui.spacing_mut().item_spacing.y = 3.;
                }
                let clicked = if icon.is_empty() {
                    choice(ui, label, c, method == Method::Register)
                } else {
                    option(ui, label, icon, c)
                };
                if clicked {
                    self.account.credentials.space_name = "Моё пространство".into();
                    self.auth = Auth {
                        form: true,
                        join,
                        ..Default::default()
                    };
                    self.account.credentials.method = method;
                    self.invite.clear();
                    self.notice.clear();
                    self.password = Zeroizing::default();
                    self.remember = true;
                }
            }
            if !self.list.spaces.is_empty() && ui.link("К списку профилей").clicked()
            {
                self.auth_back(true);
            }
        }
        if option(ui, "Восстановить из копии", "archive", c) {
            self.open_restore();
        }
    }
    pub(super) fn confirm_profile_removal(&mut self, id: String) {
        self.auth_back(false);
        self.id = Some(id);
        self.auth.forgot = true;
        self.auth.remove = true;
    }
    fn forgot(&mut self, ui: &mut Ui, id: &str) {
        if self.auth.remove {
            let Some(s) = self.list.space(id) else {
                self.auth_back(true);
                return;
            };
            ui.heading(format!("Удалить «{}»?", space_label(&self.list, s)));
            ui.weak(if s.archive_only{"Импортированные сообщения и файлы исчезнут с этого устройства."}else{"Ключи устройства, история и файлы будут удалены с этого устройства. Без другого устройства или копии можно потерять доступ к аккаунту."});
            ui.checkbox(
                &mut self.auth.confirmed,
                "Я понимаю, что удаление необратимо",
            );
            if ui
                .add_enabled(
                    self.auth.confirmed,
                    Button::new(RichText::new("Удалить с устройства").color(WHITE))
                        .fill(RED)
                        .min_size(vec2(ui.available_width(), 40.)),
                )
                .clicked()
            {
                let result = remove_profile(&self.root, id);
                self.reload();
                self.auth_back(true);
                if let Err(e) = result {
                    self.error = true;
                    self.notice = format!("{e:#}");
                }
            }
            if ui.button("Отмена").clicked() {
                self.auth.remove = false;
                self.auth.confirmed = false;
            }
        } else {
            ui.heading("Забыли пароль?");
            ui.weak("Локальный пароль шифрует историю на устройстве. Восстановить сам пароль нельзя. Копию можно открыть отдельно.");
            if choice(ui, "Попробовать ещё раз", self.colors, true) {
                self.auth.forgot = false;
            }
            if choice(ui, "Восстановить из копии", self.colors, false) {
                self.open_restore();
            }
            if ui
                .button(RichText::new("Удалить с этого устройства").color(Color32::LIGHT_RED))
                .clicked()
            {
                self.auth.remove = true;
            }
        }
    }
    fn auth_fields(&mut self, ui: &mut Ui) {
        if self.backup.restore {
            self.restore_form(ui);
            return;
        }
        if self.busy {
            ui.spinner();
            ui.label("Открываем профиль…");
            return;
        }
        if self.id.is_none() && !self.auth.form {
            self.welcome(ui);
            return;
        }
        let existing = self.id.is_some();
        let method = self.account.credentials.method;
        let label = if let Some(id) = self.id.clone() {
            if self.auth.forgot {
                self.forgot(ui, &id);
                return;
            }
            if let Some(s) = self.list.space(&id) {
                ui.heading(space_label(&self.list, s));
            }
            "Открыть профиль"
        } else {
            let label = match method {
                Method::Local if self.auth.join => "Принять приглашение",
                Method::Local => "Создать пространство",
                Method::Password => "Войти в аккаунт",
                Method::Register => "Зарегистрироваться",
                Method::Phrase => "Восстановить аккаунт",
                Method::Device => "Привязать устройство",
            };
            ui.heading(label);
            self.account_fields(ui);
            label
        };
        let repeat = !existing && method != Method::Password;
        let field = |ui: &mut Ui, text: &mut Zeroizing<String>, hint: &str| {
            ui.add(
                TextEdit::singleline(&mut **text)
                    .password(true)
                    .hint_text(hint)
                    .margin(Margin::symmetric(12, 10))
                    .desired_width(f32::INFINITY),
            )
        };
        if repeat && method == Method::Local {
            ui.weak("Пароль защищает переписку на этом устройстве.");
        }
        let mut pass = field(
            ui,
            &mut self.password,
            if repeat && method != Method::Register {
                "Пароль на этом устройстве"
            } else {
                "Пароль"
            },
        );
        if repeat {
            pass = field(ui, &mut self.auth.repeat, "Повторите пароль");
        }
        ui.checkbox(&mut self.remember, "Запомнить на этом устройстве");
        if choice(ui, label, self.colors, true)
            || pass.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        {
            if repeat && self.auth.repeat != self.password {
                self.notice = "Пароли не совпадают".into();
                self.error = true;
            } else if !existing && self.auth.join && self.invite.trim().is_empty() {
                self.notice = "Вставьте приглашение или сканируйте QR-код".into();
                self.error = true;
            } else {
                self.auth.repeat = Zeroizing::default();
                self.login(ui.ctx());
            }
        }
        if existing && ui.link("Забыли пароль?").clicked() {
            self.auth.forgot = true;
            self.notice.clear();
        }
        if ui
            .link(if existing {
                "К списку профилей"
            } else {
                "Назад"
            })
            .clicked()
        {
            self.auth_back(existing);
        }
    }
    pub(super) fn login_screen(&mut self, ui: &mut Ui) {
        let narrow = ui.ctx().screen_rect().width() <= 460.;
        let w = if narrow {
            ui.available_width()
        } else {
            ui.available_width().min(420.)
        };
        let pad = if narrow { 10 } else { 32 };
        let h = if self.busy {
            170.
        } else if self.id.is_some() || self.backup.restore {
            380.
        } else if self.auth.form {
            597.
        } else {
            505.
        };
        ui.add_space(((ui.available_height() - h) * 0.48).max(0.));
        ui.vertical_centered(|ui| {
            let mut frame = boxy(self.colors.panel, pad);
            if !narrow {
                frame = frame
                    .corner_radius(22)
                    .stroke(Stroke::new(1.0_f32, self.colors.line));
            }
            frame.show(ui, |ui| {
                ui.set_width((w - 2. * pad as f32 - 2.).max(130.));
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 11.;
                    ui.horizontal(|ui| {
                        self.art.brand(ui, 42.);
                        ui.label(RichText::new("Mycel").strong().size(19.));
                    });
                    ui.add_space(10.);
                    self.auth_fields(ui);
                });
            });
        });
    }
}
