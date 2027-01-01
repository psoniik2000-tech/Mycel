use super::*;
use account::{Command, Credentials, Directory, Method, Network, Response};

#[derive(Default)]
pub(super) struct Account {
    #[cfg(windows)]
    pub anchor: anchor::Config,
    pub credentials: Credentials,
    pub net: Network,
    new_relay: String,
    mailbox_edit: Option<String>,
    pub directory: Directory,
    pub avatar: String,
    pub color: u8,
    name: String,
    secret: Zeroizing<String>,
    repeat: Zeroizing<String>,
    old: Zeroizing<String>,
    enroll: Zeroizing<String>,
    confirm: Zeroizing<String>,
    recovery: Zeroizing<String>,
    saved: bool,
    pending: bool,
    results: Option<(String, Vec<(String, String)>)>,
    diagnostics: String,
}
pub(super) const TINTS: [Color32; 8] = [
    Color32::from_rgb(64, 122, 181),
    Color32::from_rgb(181, 64, 64),
    Color32::from_rgb(181, 113, 64),
    Color32::from_rgb(181, 152, 64),
    Color32::from_rgb(64, 181, 83),
    Color32::from_rgb(64, 181, 171),
    Color32::from_rgb(113, 64, 181),
    Color32::from_rgb(181, 64, 142),
];

fn password(ui: &mut Ui, secret: &mut String, label: &str) {
    theme::field(
        ui,
        TextEdit::singleline(secret)
            .password(true)
            .hint_text(RichText::new(label).color(ui.visuals().weak_text_color())),
    );
}
impl Account {
    pub fn init(&mut self, n: &Node, l: &crate::spaces::List) {
        *self = Self::default();
        self.directory = Directory::load(n);
        self.net = Network::from_list(l);
        self.name = self.directory.username.clone();
    }
}
impl App {
    pub(super) fn account_request(&mut self, c: Command) {
        if !self.account.pending {
            self.account.pending = true;
            self.send(Action::Account(self.account.directory.clone(), c));
        }
    }
    pub(super) fn account_result(&mut self, r: anyhow::Result<Response>) {
        self.account.pending = false;
        match r {
            Ok(Response::Results(q, names)) => self.account.results = Some((q, names)),
            Ok(Response::Diagnostics(report)) => self.account.diagnostics = report,
            Ok(Response::Registered(d, info)) => {
                self.account.name = d.username.clone();
                self.account.directory = d;
                self.account.recovery = Zeroizing::default();
                self.account.saved = false;
                self.error = false;
                self.notice = info;
            }
            Ok(Response::Added(peer)) => {
                self.account.results = None;
                self.contact_search.clear();
                self.adding_contact = false;
                self.search.clear();
                self.send(Action::Dm(peer));
            }
            Err(e) => {
                self.error = true;
                self.notice = format!("{e:#}");
            }
        }
    }
    pub(super) fn account_fields(&mut self, ui: &mut Ui) {
        let v = &mut self.account.credentials;
        let field = |ui: &mut Ui, t: &mut String, label: &str| {
            ui.add(
                TextEdit::singleline(t)
                    .hint_text(RichText::new(label).color(ui.visuals().weak_text_color()))
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(12, 10)),
            );
        };
        if v.method == Method::Local {
            ui.label("Название на этом устройстве");
            field(ui, &mut v.space_name, "Моё пространство");
        }
        if matches!(v.method, Method::Local | Method::Register) {
            ui.label("Ваше имя");
            field(ui, &mut self.name, "Имя для других участников");
        }
        match v.method {
            Method::Local if self.auth.join => field(ui, &mut self.invite, "Ссылка-приглашение"),
            Method::Local => {}
            Method::Device => field(ui, &mut self.invite, "Ссылка из раздела «Устройства»"),
            Method::Phrase => {
                ui.weak("Введите 24 слова, затем задайте пароль для этого устройства.");
                password(ui, &mut v.phrase, "Фраза восстановления");
            }
            Method::Password | Method::Register => {
                field(ui, &mut v.directory.username, "@имя_пользователя")
            }
        }
        if matches!(
            v.method,
            Method::Password | Method::Register | Method::Phrase
        ) {
            field(ui, &mut v.directory.server, "Сервер аккаунта");
            if v.method == Method::Register {
                ui.weak("Можно от 1 до 1024 символов. Короткий пароль легче угадать.");
            }
        }
        if self.auth.join || v.method == Method::Device {
            self.scan_button(ui);
        }
        ui.collapsing("Сеть", |ui| network_fields(ui, &mut self.account.net));
    }
    pub(super) fn people_directory(&mut self, ui: &mut Ui) {
        let q = self.contact_search.trim().to_owned();
        if theme::wide_button(ui, "Найти контакт")
            && !self.account.pending
            && q.trim_start_matches('@').len() >= 2
        {
            self.account_request(Command::Search(q.clone()));
        }
        if q.trim_start_matches('@').len() < 2 {
            return;
        }
        if self.account.pending {
            ui.spinner();
            return;
        }

        let mut add = None;
        if let Some((prev, list)) = &self.account.results
            && *prev == q
        {
            if list.is_empty() {
                ui.weak("Нет совпадений");
            }
            for (username, display) in list {
                if ui
                    .add(
                        Button::new(format!("{display}   @{username}"))
                            .truncate()
                            .min_size(vec2(ui.available_width(), 38.)),
                    )
                    .on_hover_text("Добавить контакт")
                    .clicked()
                {
                    add = Some(username.clone());
                }
            }
        }
        if mycel_core::dir::username(&q).is_some()
            && ui.button("Добавить по точному имени").clicked()
        {
            add = Some(q);
        }
        if let Some(username) = add {
            self.account_request(Command::Add(username));
        }
        ui.separator();
    }
    pub(super) fn profile_page(&mut self, ui: &mut Ui) {
        let c = self.colors;
        ui.spacing_mut().item_spacing.y = 9.;
        ui.label(RichText::new("Имя").size(14.));
        theme::field(ui, TextEdit::singleline(&mut self.profile).char_limit(64));
        let me = self.inbox.me;
        let has_photo = matches!(self.photos.get(&me), Some((_, Some(_))));
        ui.horizontal(|ui| {
            let (r, photo) = ui.allocate_exact_size(Vec2::splat(72.), Sense::click());
            self.face(
                ui.painter(),
                r.center(),
                36.,
                &self.profile,
                Some(me),
                false,
            );
            ui.add_space(6.);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.;
                if theme::wide_button(
                    ui,
                    if has_photo {
                        "Сменить фото"
                    } else {
                        "Поставить фото"
                    },
                ) || photo.clicked()
                {
                    #[cfg(not(target_os = "android"))]
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Фото", &["jpg", "jpeg", "png", "webp"])
                        .pick_file()
                    {
                        self.send(Action::Avatar(Some(path)));
                    }
                    #[cfg(target_os = "android")]
                    if let Err(e) = crate::android::pick_photo(
                        self.tx.clone(),
                        crate::android::PhotoTarget::Avatar,
                    ) {
                        self.error = true;
                        self.notice = e;
                    }
                }
                if has_photo && ui.link("Удалить фото").clicked() {
                    self.send(Action::Avatar(None));
                }
            });
        });
        ui.weak("До 8 МБ · JPG, PNG или WebP. Фото обновляется сразу.");
        ui.label(RichText::new("Аватар без фото").size(14.));
        theme::field(
            ui,
            TextEdit::singleline(&mut self.account.avatar)
                .char_limit(2)
                .hint_text(RichText::new("Буква или эмодзи").color(c.muted)),
        );
        ui.horizontal(|ui| {
            let w = ((ui.available_width() - 7. * 6.) / 8.).clamp(20., 32.);
            ui.spacing_mut().item_spacing.x = ((ui.available_width() - w * 8.) / 7.).max(0.);
            for (i, color) in TINTS.iter().enumerate() {
                let (r, response) = ui.allocate_exact_size(vec2(w, 27.), Sense::click());
                response.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, true, format!("Цвет {}", i + 1))
                });
                ui.painter().rect_filled(r, 14, *color);
                if self.account.color == i as u8 {
                    ui.painter().rect_stroke(
                        r.expand(3.),
                        17,
                        Stroke::new(2.0_f32, c.text),
                        StrokeKind::Middle,
                    );
                }
                if response.clicked() {
                    self.account.color = i as u8;
                }
            }
        });
        if theme::primary(ui, "Сохранить профиль", c, !self.profile.trim().is_empty())
        {
            self.send(Action::Profile(
                self.profile.clone(),
                self.account.avatar.clone(),
                self.account.color,
            ));
        }
        theme::section(ui, "Имя пользователя", c.muted);
        theme::field(
            ui,
            TextEdit::singleline(&mut self.account.name)
                .hint_text(RichText::new("@username").color(c.muted))
                .char_limit(33),
        );
        theme::hint(
            ui,
            "От 5 до 32 латинских букв, цифр и знаков подчёркивания.",
            c,
        );
        ui.add_enabled_ui(!self.account.pending, |ui| {
            if theme::wide_button(ui, "Сохранить имя") {
                self.account_request(Command::Register(self.account.name.clone()));
            }
        });
        theme::section(ui, "Сервер имён", c.muted);
        theme::field(
            ui,
            TextEdit::multiline(&mut self.account.directory.server).desired_rows(3),
        );
        if theme::wide_button(ui, "Сохранить адрес") {
            self.account_request(Command::SaveServer);
        }
        if !self.account.pending && theme::wide_button(ui, "Найти моё имя") {
            self.account_request(Command::Identify);
        }
        if self.account.pending {
            ui.spinner();
        }
    }
    pub(super) fn access_page(&mut self, ui: &mut Ui) {
        let mut ask = !self.remember;
        if theme::toggle(ui, "Запрашивать пароль при входе", &mut ask, self.colors)
        {
            self.send(Action::Remember(!ask));
        }
        theme::section(ui, "Сменить локальный пароль", self.colors.muted);
        ui.spacing_mut().item_spacing.y = 9.;
        password(ui, &mut self.account.old, "Текущий пароль");
        password(ui, &mut self.account.secret, "Новый пароль");
        password(ui, &mut self.account.repeat, "Повторите новый пароль");
        let equal = !self.account.secret.is_empty() && self.account.secret == self.account.repeat;
        if theme::primary(
            ui,
            "Сменить пароль",
            self.colors,
            equal && !self.account.old.is_empty(),
        ) {
            let old = std::mem::take(&mut self.account.old);
            let new = std::mem::take(&mut self.account.secret);
            self.account.repeat = Zeroizing::default();
            self.send(Action::Password(old, new));
        }

        let link = self
            .node
            .as_ref()
            .and_then(|n| n.account_link_state().ok().flatten());
        if link.is_none() && self.account.directory.username.is_empty() {
            return;
        }
        theme::section(ui, "Вход на новом устройстве", self.colors.muted);
        if link == Some("pending") {
            ui.label("Синхронизация начнётся, когда исходное устройство выйдет в сеть.");
        } else if self.account.directory.username.is_empty() {
            ui.weak("Задайте или найдите имя пользователя в разделе «Профиль».");
        } else {
            let repair = link == Some("required");
            ui.label(format!("@{}", self.account.directory.username));
            password(ui, &mut self.account.enroll, "Пароль аккаунта");
            if !repair {
                password(ui, &mut self.account.confirm, "Повторите пароль аккаунта");
            }
            let valid = !self.account.enroll.is_empty()
                && (repair || self.account.enroll == self.account.confirm);
            if ui
                .add_enabled(
                    !self.account.pending && valid,
                    Button::new(if repair {
                        "Подключить синхронизацию"
                    } else {
                        "Включить вход по паролю"
                    }),
                )
                .clicked()
            {
                let pass = std::mem::take(&mut self.account.enroll);
                self.account.confirm = Zeroizing::default();
                self.account_request(Command::Enroll(pass));
            }
            ui.separator();
            ui.strong("Фраза восстановления");
            ui.weak("Она даёт доступ к аккаунту. Запишите её и храните отдельно. Для восстановления всей истории сохраните резервную копию.");
            if self.account.recovery.is_empty() {
                if ui.button("Создать 24 слова").clicked() {
                    match mycel_core::backup::new_phrase() {
                        Ok(words) => self.account.recovery = Zeroizing::new(words),
                        Err(e) => {
                            self.error = true;
                            self.notice = e.to_string();
                        }
                    }
                }
            } else {
                ui.label(self.account.recovery.as_str());
                ui.checkbox(&mut self.account.saved, "Я сохранил фразу");
                if ui
                    .add_enabled(
                        self.account.saved && !self.account.pending,
                        Button::new("Включить восстановление"),
                    )
                    .clicked()
                {
                    self.account_request(Command::Phrase(self.account.recovery.clone()));
                }
                if ui.button("Скрыть").clicked() {
                    self.account.recovery = Zeroizing::default();
                    self.account.saved = false;
                }
            }
        }
        if self.account.pending {
            ui.spinner();
        }
    }
    pub(super) fn network_page(&mut self, ui: &mut Ui) {
        let c = self.colors;
        if let Some(n) = &self.node {
            let info = n.net_info();
            let fill = c.panel.lerp_to_gamma(c.text, 0.06);
            boxy(fill, 12).corner_radius(14).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(if info.direct + info.relayed == 0 {
                        "Нет активных соединений"
                    } else {
                        "Связь установлена"
                    })
                    .font(theme::bold(14.)),
                );
                ui.label(
                    RichText::new(format!(
                        "Напрямую {} · Через сервер {}",
                        info.direct, info.relayed
                    ))
                    .size(14.),
                );
            });
            theme::section(ui, "Трафик за сеанс", c.muted);
            boxy(fill, 12).corner_radius(14).show(ui, |ui| {
                let width = ui.available_width();
                ui.spacing_mut().item_spacing.y = 5.;
                for (i, (label, rx, tx)) in [
                    ("Канал", 0, 0),
                    ("P2P", info.received_bytes, info.sent_bytes),
                    (
                        "Почта",
                        info.mailbox_received_bytes,
                        info.mailbox_sent_bytes,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    let (r, _) = ui.allocate_exact_size(vec2(width, 21.), Sense::hover());
                    let font = if i == 0 {
                        theme::bold(13.)
                    } else {
                        FontId::proportional(13.)
                    };
                    ui.painter().text(
                        r.left_center(),
                        Align2::LEFT_CENTER,
                        label,
                        font.clone(),
                        c.text,
                    );
                    for (x, v, title) in [(0.56, rx, "Получено"), (1., tx, "Отправлено")]
                    {
                        ui.painter().text(
                            r.left_center() + vec2(width * x, 0.),
                            Align2::RIGHT_CENTER,
                            if i == 0 {
                                title.to_owned()
                            } else {
                                traffic::bytes(v)
                            },
                            font.clone(),
                            c.text,
                        );
                    }
                }
            });
            theme::hint(
                ui,
                "С открытия пространства. P2P включает звонки, сообщения и файлы напрямую и через relay. Почта учитывает полезные данные. Обновления и чужой трафик через ваш якорь сюда не входят.",
                c,
            );
            if theme::wide_button(ui, "Обновить показатели") {
                ui.ctx().request_repaint();
            }
        }
        let colors = self.colors;
        let mut save = theme::toggle(
            ui,
            "Запасные публичные серверы n0",
            &mut self.account.net.n0,
            colors,
        );
        theme::section(ui, "Резервные серверы", colors.muted);
        theme::hint(
            ui,
            "Помогают установить соединение, если прямой путь недоступен. Адреса включаются в приглашения.",
            colors,
        );
        let mut remove = None;
        for (i, address) in self.account.net.relays.split_whitespace().enumerate() {
            ui.horizontal(|ui| {
                ui.add_sized(
                    vec2((ui.available_width() - 50.).max(40.), 38.),
                    Label::new(RichText::new(address).monospace().size(12.)).truncate(),
                )
                .on_hover_text(address);
                if icon_button(ui, "trash-2", "Удалить сервер", false, colors.panel, 34.)
                {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.account.net.relays = self
                .account
                .net
                .relays
                .split_whitespace()
                .enumerate()
                .filter_map(|(j, s)| (j != i).then_some(s))
                .collect::<Vec<_>>()
                .join("\n");
            save = true;
        }
        theme::field(
            ui,
            TextEdit::singleline(&mut self.account.new_relay)
                .hint_text(RichText::new("https://relay.example.com").color(colors.muted)),
        );
        if theme::wide_button(ui, "Добавить сервер") {
            match account::addresses(&self.account.new_relay, false) {
                Ok(urls) if urls.len() == 1 => {
                    if !self
                        .account
                        .net
                        .relays
                        .split_whitespace()
                        .any(|a| a == urls[0])
                    {
                        self.account.net.relays.push('\n');
                        self.account.net.relays.push_str(&urls[0]);
                        save = true;
                    }
                    self.account.new_relay.clear();
                }
                _ => {
                    self.error = true;
                    self.notice = "Проверьте адрес сервера".into();
                }
            }
        }
        if theme::wide_button(ui, "Проверить серверы") {
            let mut net = self.account.net.clone();
            net.mailbox.clear();
            self.account_request(Command::Check(net));
        }
        if theme::wide_button(ui, "Вернуть стандартный список") {
            self.account.net.relays = Network::default().relays;
            save = true;
        }
        theme::section(ui, "Почтовый ящик", colors.muted);
        theme::hint(
            ui,
            "Хранит зашифрованные сообщения до 30 дней. Пустое поле отключает дополнительный ящик.",
            colors,
        );
        let mailbox = self
            .account
            .mailbox_edit
            .get_or_insert_with(|| self.account.net.mailbox.clone());
        theme::field(
            ui,
            TextEdit::multiline(mailbox)
                .desired_rows(1)
                .hint_text(RichText::new("https://example.workers.dev").color(colors.muted)),
        );
        let save_box = theme::wide_button(ui, "Сохранить ящик");
        let check_box = !mailbox.trim().is_empty() && theme::wide_button(ui, "Проверить ящик");
        theme::hint(ui, "Для всех профилей со следующего входа.", colors);
        let reconnect = theme::wide_button(ui, "Применить и переподключиться");
        if save_box || reconnect {
            match account::addresses(mailbox, false) {
                Ok(items) => {
                    self.account.net.mailbox = items.join("\n");
                    save = true;
                }
                Err(e) => {
                    self.notice = e.to_string();
                    self.error = true;
                    return;
                }
            }
        }
        if check_box {
            let mut net = self.account.net.clone();
            net.mailbox = mailbox.clone();
            net.relays.clear();
            self.account_request(Command::Check(net));
        }
        if save && (!reconnect || self.can_switch()) {
            self.send(Action::Network(self.account.net.clone(), reconnect));
        }
        ui.collapsing("Сегодня и за 30 дней", |ui| {
            ui.label(&self.net);
        });
        ui.collapsing("Экономия трафика",|ui|{
        let before = self.notifications;
        if ui
            .checkbox(&mut self.notifications.data_saver, "Экономия трафика")
            .changed()
            && let Some(n) = self.node.as_ref()
        {
            if let Err(e) = self.notifications.save(n) {
                self.notifications = before;
                self.notice = e.to_string();
                self.error = true;
            } else {
                n.set_data_saver(self.notifications.data_saver);
                self.files.clear_auto();
            }
        }
        ui.weak("Фото по нажатию, голос до 24 кбит/с, камера и экран с меньшим битрейтом при следующем включении. Файлы загружаются до первого успешного ответа почты. Если этот сервер отключится, файлы могут быть доступны только у участников.");
        });
        ui.collapsing("Состояние соединения", |ui| {
            if let Some(n) = &self.node {
                let net = n.net_info();
                ui.label(format!(
                    "Реле · {}",
                    net.home.as_deref().unwrap_or("нет подключения")
                ));
                if net.fallback {
                    ui.weak("Основное реле недоступно, используется резервное n0.");
                }
                if !net.public.is_empty() {
                    ui.label(format!("Внешние адреса · {}", net.public.join(", ")));
                }
                if let Some((_, err)) = net.error {
                    ui.label(format!("Последняя ошибка подключения · {err}"));
                }
            }
        });
        if ui.button("Синхронизировать").clicked() {
            self.send(Action::Sync);
        }
        if self.account.pending {
            ui.spinner();
        }
        ui.label(&self.account.diagnostics);
        #[cfg(windows)]
        if self.groups.spaces_mode || self.account.anchor.enabled {
            ui.collapsing("Сделать этот ПК якорем",|ui|{
            ui.weak("Для открытого профиля. Якорь принимает подключения других участников, обслуживает реле и почту, хранит их вложения. Это может заметно увеличить расход трафика и диска. При уже работающем отдельном сервере оставьте выключенным.");
            let conf=&mut self.account.anchor;
            ui.checkbox(&mut conf.enabled,"Запускать якорь вместе с этим профилем");
            if conf.enabled{
                ui.label("Публичный адрес реле");
                ui.add(TextEdit::singleline(&mut conf.url).hint_text("http://адрес:3340").desired_width(f32::INFINITY));
                if ui.button("Подставить внешний адрес").clicked() && let Some(n)=&self.node{
                    if let Some(ip)=n.net_info().public.iter().find_map(|s|s.parse::<std::net::SocketAddrV4>().ok().map(|a|*a.ip()).or_else(||s.parse::<std::net::Ipv4Addr>().ok())){
                        conf.url=format!("http://{ip}:3340");
                    }else{self.notice="Внешний IPv4 пока не определён".into();self.error=true;}
                }
                ui.checkbox(&mut conf.upnp,"Запросить открытие порта на маршрутизаторе (UPnP)");
                ui.checkbox(&mut conf.tls,"Также слушать HTTPS на порту 443");
                ui.weak("Для внешних подключений разрешите входящий TCP на выбранном порту. Mycel не меняет правила брандмауэра.");
                if ui.button("Проверить адрес якоря").clicked(){
                    let net=Network{n0:false,relays:conf.url.clone(),mailbox:conf.url.clone()};
                    self.account_request(Command::Check(net));
                }
            }
            if ui.button("Сохранить режим и переподключиться").clicked()&&self.can_switch(){
                self.send(Action::Anchor(self.account.anchor.clone()));
            }
        });
        }
    }
}
fn network_fields(ui: &mut Ui, net: &mut Network) {
    ui.checkbox(&mut net.n0, "Использовать публичные реле n0");
    ui.label("Дополнительные реле");
    ui.add(
        TextEdit::multiline(&mut net.relays)
            .desired_rows(3)
            .desired_width(f32::INFINITY),
    );
    ui.label("Почтовые ящики");
    ui.add(
        TextEdit::multiline(&mut net.mailbox)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    if ui.button("Вернуть стандартные адреса").clicked() {
        *net = Network::default();
    }
}
