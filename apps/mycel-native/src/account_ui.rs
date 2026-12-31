use super::*;
use account::{Command, Credentials, Directory, Method, Network, Response};

#[derive(Default)]
pub(super) struct Account {
    #[cfg(windows)]
    pub anchor: anchor::Config,
    pub credentials: Credentials,
    pub net: Network,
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
    Color32::from_rgb(77, 138, 197),
    Color32::from_rgb(196, 77, 77),
    Color32::from_rgb(197, 119, 76),
    Color32::from_rgb(195, 153, 49),
    Color32::from_rgb(59, 157, 86),
    Color32::from_rgb(41, 143, 134),
    Color32::from_rgb(129, 85, 200),
    Color32::from_rgb(188, 70, 153),
];

fn password(ui: &mut Ui, secret: &mut String, label: &str) {
    ui.add(
        TextEdit::singleline(secret)
            .password(true)
            .hint_text(label)
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(10, 9)),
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
                    .hint_text(label)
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
                ui.weak("Пароль аккаунта должен содержать не менее 12 символов.");
            }
        }
        if self.auth.join || v.method == Method::Device {
            self.scan_button(ui);
        }
        ui.collapsing("Сеть", |ui| network_fields(ui, &mut self.account.net));
    }
    pub(super) fn people_directory(&mut self, ui: &mut Ui) {
        let q = self.contact_search.trim().to_owned();
        if q.trim_start_matches('@').len() < 2 {
            return;
        }
        if self.account.pending {
            ui.spinner();
            return;
        }
        if ui.button("Найти по имени на сервере").clicked() {
            self.account_request(Command::Search(q.clone()));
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
        ui.label("Отображаемое имя");
        ui.add(
            TextEdit::singleline(&mut self.profile)
                .char_limit(64)
                .desired_width(f32::INFINITY),
        );
        ui.label("Аватар");
        ui.add(
            TextEdit::singleline(&mut self.account.avatar)
                .char_limit(2)
                .hint_text("Буква или эмодзи"),
        );
        ui.horizontal_wrapped(|ui| {
            for (i, color) in TINTS.iter().enumerate() {
                let (r, response) = ui.allocate_exact_size(Vec2::splat(27.), Sense::click());
                response.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, true, format!("Цвет {}", i + 1))
                });
                ui.painter().circle_filled(r.center(), 11., *color);
                if self.account.color == i as u8 {
                    ui.painter().circle_stroke(
                        r.center(),
                        13.,
                        Stroke::new(1.5_f32, self.colors.text),
                    );
                }
                if response.clicked() {
                    self.account.color = i as u8;
                }
            }
        });
        if btn(ui, "Сохранить профиль", self.colors.accent) {
            self.send(Action::Profile(
                self.profile.clone(),
                self.account.avatar.clone(),
                self.account.color,
            ));
        }
        ui.separator();
        ui.strong("Имя пользователя");
        ui.add(
            TextEdit::singleline(&mut self.account.name)
                .hint_text("@username")
                .char_limit(33),
        );
        ui.weak("От 5 до 32 латинских букв, цифр и знаков подчёркивания.");
        ui.add_enabled_ui(!self.account.pending, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Сохранить имя").clicked() {
                    self.account_request(Command::Register(self.account.name.clone()));
                }
                if ui.button("Найти моё имя").clicked() {
                    self.account_request(Command::Identify);
                }
            });
        });
        if self.account.pending {
            ui.spinner();
        }
        ui.weak(format!(
            "Сервер  {}",
            self.account
                .directory
                .server
                .split('#')
                .next()
                .unwrap_or_default()
        ));
    }
    pub(super) fn access_page(&mut self, ui: &mut Ui) {
        ui.strong("Пароль на этом устройстве");
        password(ui, &mut self.account.old, "Текущий пароль");
        password(ui, &mut self.account.secret, "Новый пароль");
        password(ui, &mut self.account.repeat, "Повторите пароль");
        let equal = !self.account.secret.is_empty() && self.account.secret == self.account.repeat;
        if ui
            .add_enabled(
                equal && !self.account.old.is_empty(),
                Button::new("Изменить пароль"),
            )
            .clicked()
        {
            let old = std::mem::take(&mut self.account.old);
            let new = std::mem::take(&mut self.account.secret);
            self.account.repeat = Zeroizing::default();
            self.send(Action::Password(old, new));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Запомнить пароль").clicked() {
                self.send(Action::Remember(true));
            }
            if ui.button("Забыть пароль").clicked() {
                self.send(Action::Remember(false));
            }
        });
        ui.separator();
        ui.strong("Вход на новом устройстве");
        let link = self
            .node
            .as_ref()
            .and_then(|n| n.account_link_state().ok().flatten());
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
        ui.separator();
        ui.strong("Трафик за сеанс");
        ui.label(&self.net);
        ui.weak("Счётчики этого профиля с момента установки версии со статистикой. Голос и видео входят в P2P. Почта учитывает полезные данные. Трафик отдельного сервера сюда не входит.");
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
        ui.separator();
        ui.strong("Сервер имён");
        ui.add(
            TextEdit::multiline(&mut self.account.directory.server)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        if ui.button("Сохранить адрес").clicked() {
            self.account_request(Command::SaveServer);
        }
        ui.separator();
        network_fields(ui, &mut self.account.net);
        ui.weak("Для всех профилей со следующего входа.");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Сохранить сеть").clicked() {
                self.send(Action::Network(self.account.net.clone(), false));
            }
            if ui.button("Применить и переподключиться").clicked() && self.can_switch()
            {
                self.send(Action::Network(self.account.net.clone(), true));
            }
            if ui.button("Проверить серверы").clicked() {
                self.account_request(Command::Check(self.account.net.clone()));
            }
        });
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
