//! Settings for the current space. Device-only preferences retain their old storage keys.
use super::*;

#[derive(Default)]
pub struct Settings {
    pub page: String,
    privacy: Value,
    devices: Value,
    net: Value,
    checks: Value,
    anchor: Value,
    link: String,
    version: String,
    release: Value,
    progress: Option<u64>,
    models: u64,
    startup: bool,
    background: bool,
    hints: String,
    has_phrase: bool,
    password_backup: bool,
    restore_server: bool,
    restore_phrase: bool,
    path: String,
    generation: u64,
    busy: bool,
}

const SECTIONS: &[(&str, &str, &str)] = &[
    ("profile", "user-round", "Профиль"),
    ("look", "palette", "Оформление"),
    ("voice", "mic", "Голос и видео"),
    ("network", "wifi", "Связь и расход трафика"),
    ("app", "bell", "Приложение и уведомления"),
    ("devices", "smartphone", "Устройства"),
    ("privacy", "shield-check", "Конфиденциальность"),
    ("login", "lock", "Вход"),
    ("backup", "archive", "Резервная копия"),
    ("mode", "layers", "Режим пространств"),
    ("data", "database", "Данные на устройстве"),
];

fn option(key: &str, default: &str) -> String {
    storage(key).unwrap_or_else(|| default.to_owned())
}

fn toggle(key: &str, label: &str, on: bool) -> Markup {
    html! {label.setting-toggle {span {(label)} input type="checkbox" data-id=(key) data-change="settings-toggle" checked[on];}}
}

fn choice(key: &str, label: &str, current: &str, items: &[(&str, &str)]) -> Markup {
    html! {label {(label) select data-change="settings-choice" data-id=(key) {
        @for &(id,name) in items {option value=(id) selected[id==current] {(name)}}
    }}}
}

fn act(action: &str, title: &str) -> Markup {
    html! {button type="button" data-act=(action) {(title)}}
}

fn password(name: &str, title: &str) -> Markup {
    html! {input type="password" name=(name) placeholder=(title) aria-label=(title) autocomplete="off" required;}
}

fn index(a: &App) -> Markup {
    html! {
        @if !a.archive() {
            button.settings-profile type="button" data-act="settings-open" data-id="profile" {
                (icon("circle-user-round",36))
                span { b {(a.name(&a.me))} small {(username(&a.space).map(|u|format!("@{u}")).unwrap_or_else(||"Имя и аватар".into()))} }
                (icon("chevron-right",17))
            }
        }
        @if simple() {
            h3 {"Аккаунты"}
            @for (i,account) in a.status["spaces"].list().iter().filter(|v|v.s("name")==PERSONAL).enumerate() {
                @let id=account.s("id");
                div.settings-line {
                    button type="button" data-act="auth-enter" data-id=(id) disabled[id==a.space] {
                        (icon(if id==a.space {"check"} else {"user-round"},17))
                        (if account.b("archiveOnly") {"Копия переписки".into()} else {storage(&scoped("acct_name",id)).or_else(||username(id)).unwrap_or_else(||format!("Аккаунт {}",i+1))})
                    }
                    (button("auth-remove",id,"trash-2","Удалить с устройства"))
                }
            }
            (act("auth-new","Добавить аккаунт"))
        }
        h3 {"Настройки"}
        div.settings-items {
            @for &(id,glyph,title) in SECTIONS {
                @if id!="profile" && (!a.archive() || matches!(id,"look"|"app"|"login"|"backup"|"data")) {
                    button type="button" data-act=(if id=="voice" {"voice-open"} else {"settings-open"}) data-id=(id) {
                        (icon(glyph,19)) span {(title)} (icon("chevron-right",16))
                    }
                }
            }
        }
        (update_button(&a.settings))
    }
}

fn username(space: &str) -> Option<String> {
    storage(&scoped("dir_user", space)).filter(|u| !u.is_empty())
}

fn profile(a: &App) -> Markup {
    let me = a.member(&a.me);
    let user = username(&a.space).unwrap_or_default();
    html! {
        form #profile-form data-submit="settings-profile" {
            label {"Имя" input name="name" value=(me.s("name")) required maxlength="64";}
            label {"Аватар" input name="avatar" value=(me.s("avatar")) maxlength="2" placeholder="Буква или эмодзи";}
            div.settings-colors {
                @for (i,hue) in [210,0,25,45,130,175,265,320].iter().enumerate() {
                    input type="radio" name="color" value=(i) style=(format!("--swatch:hsl({hue} 52% 54%)")) checked[i as u64==me.n("color")] aria-label=(format!("Цвет {}",i+1));
                }
            }
            button.primary {"Сохранить профиль"}
        }
        h3 {"Имя пользователя"}
        form #username-form data-submit="settings-username" {
            input name="username" value=(user) required maxlength="33" placeholder="@username" aria-label="Имя пользователя";
            small {"От 5 до 32 латинских букв, цифр и знаков подчёркивания."}
            button {"Сохранить имя"}
        }
        @if a.settings.link=="pending" {
            p {"Синхронизация начнётся, когда исходное устройство выйдет в сеть."}
        } @else if !user.is_empty() {
            @let repair=a.settings.link=="required";
            h3 {(if repair {"Подключить синхронизацию"} else {"Вход на новом устройстве"})}
            form id=(if repair {"sync-form"} else {"enroll-form"}) data-submit="settings-enroll" {
                (password("password","Пароль аккаунта"))
                @if !repair {
                    (password("repeat","Повторите пароль"))
                    small {"От 12 символов. Настройте на устройстве, где создан аккаунт."}
                }
                button {(if repair {"Подключить"} else {"Включить вход по паролю"})}
            }
        }
        h3 {"Сервер имён"}
        form #server-form data-submit="settings-server" {
            textarea name="server" aria-label="Адрес сервера имён" rows="3" {(server())}
            button {"Сохранить адрес"}
        }
    }
}

const THEMES: &[(&str, &str)] = &[
    ("system", "Как в системе"),
    ("light", "Светлая"),
    ("dark", "Тёмная"),
    ("amoled", "Чёрная"),
];
const ACCENTS: &[(&str, &str)] = &[
    ("amber", "Янтарный"),
    ("blue", "Синий"),
    ("green", "Зелёный"),
    ("red", "Красный"),
    ("purple", "Фиолетовый"),
    ("pink", "Розовый"),
];
const WALLS: &[(&str, &str)] = &[
    ("", "Стандартные"),
    ("sage", "Шалфей"),
    ("sky", "Небо"),
    ("dawn", "Рассвет"),
    ("mint", "Мята"),
    ("lilac", "Сирень"),
    ("dots", "Точки"),
    ("mycel", "Грибница"),
];

fn wall_key() -> &'static str {
    if emit("dark", json!({})) == "1" {
        "wall_dark"
    } else {
        "wall_light"
    }
}

fn appearance() -> Markup {
    let key = wall_key();
    let wall = option(key, "");
    let n = option("msg_size", "16")
        .parse::<u8>()
        .unwrap_or(16)
        .clamp(12, 24);
    html! {
        (choice("theme","Тема",&option("theme","system"),THEMES))
        (choice("accent","Цвет акцента",&option("accent","amber"),ACCENTS))
        (toggle("mycel.animations","Анимации",option("mycel.animations","on")!="off"))
        h3 {"Размер текста"}
        div.settings-preview {span {"Как тебе новые обои?"} span {"Отлично, и читать удобно!"}}
        label {(format!("Размер сообщений · {n} px")) input type="range" min="12" max="24" step="1" value=(n) data-change="settings-choice" data-id="msg_size";}
        h3 {(if key=="wall_dark" {"Обои тёмной темы"} else {"Обои светлой темы"})}
        (choice(key,"Фон чата",&wall,WALLS))
        (act("settings-wall",if wall.starts_with("data:") {"Заменить своё фото"} else {"Выбрать своё фото"}))
        @if wall.starts_with("data:") {(act("settings-wall-reset","Сбросить обои"))}
    }
}

fn privacy(p: &Value) -> Markup {
    let who = &[
        ("everyone", "Все"),
        ("contacts", "Мои контакты"),
        ("nobody", "Никто"),
    ];
    html! {
        @if p.is_object() {
            (choice("last_seen","Кто видит, когда я в сети",p.s("last_seen"),who))
            small {"Если вы скрыли время захода от человека, его точное время вам тоже не видно."}
            (choice("calls","Кто может звонить",p.s("calls"),who))
            small {"Остальные звонки отклоняются без сигнала."}
            (toggle("read_receipts","Отчёты о прочтении и прослушивании",p.b("read_receipts")))
            small {"В личных чатах это действует для обоих собеседников."}
            (toggle("findable","Находить меня по имени пользователя",p.b("findable")))
            small {"Если выключить поиск, вас можно добавить по приглашению."}
        } @else {p {"Загрузка…"}}
    }
}

fn relays(space: &str) -> Vec<String> {
    pref("relays", space)
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_else(|| DEFAULT_RELAYS.map(String::from).to_vec())
}

fn traffic(net: &Value) -> Markup {
    html! {
        h3 {"Трафик за сеанс"}
        table.settings-traffic {
            thead {tr {th scope="col" {"Канал"} th scope="col" {"Получено"} th scope="col" {"Отправлено"}}}
            tbody {
                @for (label,prefix) in [("P2P",""),("Почта","mailbox_")] {
                    tr {th scope="row" {(label)} td {(size(net.n(&format!("{prefix}received_bytes"))))} td {(size(net.n(&format!("{prefix}sent_bytes"))))}}
                }
            }
        }
        small {"С открытия пространства. P2P включает звонки, сообщения и файлы напрямую и через relay. Почта учитывает загруженные страницы, файлы и принятые сервером отправления без HTTP-заголовков. Обновления и чужой трафик через ваш якорь сюда не входят."}
    }
}

fn network(a: &App) -> Markup {
    let s = &a.settings;
    let net = &s.net;
    let anchor = pref("anchor", &a.space).unwrap_or_default();
    let mailbox = option("mailbox", DEFAULT_MAILBOX);
    html! {
        @if net.is_object() {
            div.settings-panel {
                b {(if net.b("fallback") {"Резервная сеть n0"} else if !net.s("home").is_empty() {"Сервер подключён"} else if net.n("direct")>0 {"Прямое соединение"} else {"Нет активных соединений"})}
                @if !net.s("home").is_empty() {code {(net.s("home"))}}
                span {(format!("Напрямую {} · Через сервер {}",net.n("direct"),net.n("relayed")))}
                @if !net["public"].list().is_empty() {small {"Внешние адреса"} @for addr in net["public"].list() {code {(addr.as_str().unwrap_or_default())}}}
                @if let Some(err)=net["error"][1].as_str() {details {summary {"Последняя ошибка подключения"} p {(err)}}}
            }
            (traffic(net))
        }
        (act("settings-refresh-net","Обновить показатели"))
        (toggle("n0","Запасные публичные серверы n0",pref("n0",&a.space).as_deref()!=Some("0")))
        h3 {"Резервные серверы"}
        small {"Помогают установить соединение, если прямой путь недоступен. Адреса включаются в приглашения."}
        @for addr in relays(&a.space) {
            div.settings-line {code {(addr)} (button("settings-relay-remove",&addr,"trash-2","Удалить сервер"))}
        }
        form #relay-form data-submit="settings-relay-add" {
            input name="url" required placeholder="https://relay.example.com" aria-label="Новый сервер";
            button {"Добавить сервер"}
        }
        (act("settings-check-relays","Проверить серверы"))
        (act("settings-relay-default","Вернуть стандартный список"))
        h3 {"Почтовый ящик"}
        small {"Хранит зашифрованные сообщения до 30 дней. Пустое поле отключает дополнительный ящик."}
        form #mailbox-form data-submit="settings-mailbox" {
            input name="url" value=(mailbox) placeholder="https://example.workers.dev" aria-label="Почтовый ящик";
            button {"Сохранить ящик"}
        }
        @if !mailbox.is_empty() {(act("settings-check-box","Проверить ящик"))}
        @for check in s.checks.list() {
            div.settings-panel {code {(check[0].as_str().unwrap_or_default())}
                @if let Some(ms)=check[1].as_u64() {span {(format!("Доступен · {ms} мс"))}} @else {small {(check[2].as_str().unwrap_or("Не отвечает"))}}
            }
        }
        @if !simple() && !a.android {
            h3 {"Якорь пространства"}
            small {"Этот ПК принимает соединения и хранит файлы для других участников, пока Mycel запущен. Для доступа извне потребуется TCP-порт 3340. При включении Mycel попробует открыть его через UPnP. Режим повышает расход трафика."}
            @if !anchor.is_empty() {
                code {(anchor)}
                @if s.anchor.is_array() {
                    @for (i,name) in ["Доступ из интернета","Порт открыт автоматически","Сервер запущен"].iter().enumerate() {
                        div.settings-line {span {(*name)} b {(if s.anchor[i]==true {"Да"} else {"Не подтверждено"})}}
                    }
                }
                (act("settings-anchor-check","Проверить якорь"))
                (act("settings-anchor-off","Выключить якорь"))
            } @else {(act("settings-anchor-on","Сделать этот ПК якорем"))}
        }
    }
}

fn update_button(s: &Settings) -> Markup {
    html! {
        @if let Some(v)=s.release["version"].as_str() {
            button.primary type="button" disabled[s.progress.is_some()] data-act="settings-install" {
                (s.progress.map(|v|format!("Загрузка… {v}%")).unwrap_or_else(||format!("Обновить до {v}")))
            }
        }
    }
}

fn application(a: &App) -> Markup {
    let s = &a.settings;
    html! {
        @if a.windows {(toggle("incomingSound","Звук входящих сообщений",option("incomingSound","on")!="off"))}
        (toggle("messageSound","Звук отправки",option("messageSound","on")!="off"))
        (toggle("link_preview","Предпросмотр ссылок",option("link_preview","1")!="0"))
        small {"При отправке ссылки ваше устройство загрузит страницу для предпросмотра."}
        @if a.android {
            (act("settings-notify-setup","Настроить уведомления Android"))
            (toggle("background","Постоянная связь в фоне",s.background))
            small {"Этот режим увеличивает расход батареи и трафика. После принудительной остановки откройте Mycel снова."}
            p {(s.hints)}
        } @else if a.windows {
            (toggle("startup","Запускать вместе с Windows",s.startup))
            small {"Закрытие окна сворачивает Mycel в трей. Для полного выхода откройте меню значка у часов."}
        }
        h3 {"Расшифровка голосовых"}
        (choice("stt_mode","Когда расшифровывать",&option("stt_mode","button"),&[("button","По кнопке «В текст»"),("auto","Автоматически"),("off","Никогда")]))
        (choice("stt_view","Показывать текст",&option("stt_view","full"),&[("full","Целиком"),("short","Две строки")]))
        (choice("stt_kind","Модель",&option("stt_kind","auto"),&[("auto","Авто · Vosk и Whisper, 133 МБ"),("fast","Whisper base · 60 МБ"),("accurate","Whisper small · 190 МБ")]))
        small {"Автоматический режим использует только скачанные модели. Речь обрабатывается на устройстве."}
        @if s.models>0 {(act("settings-stt-delete",&format!("Удалить модели · {} МБ",s.models)))}
        h3 {"Mycel " (s.version)}
        (act("settings-check","Проверить обновления"))
        (update_button(s))
        small {"Twemoji © Twitter и участники jdecked/twemoji, CC BY 4.0. Fluent Emoji © Microsoft Corporation, MIT."}
    }
}

fn devices(s: &Settings) -> Markup {
    let root = s.devices.list().iter().any(|d| d.b("root") && d.b("me"));
    html! {
        @for d in s.devices.list() {
            div.settings-line {
                span {(if d.b("me") {"Это устройство".to_string()} else {format!("Устройство {}",d.s("id").chars().take(8).collect::<String>())}) @if d.b("root") {" · основное"}}
                @if root && !d.b("me") {(button("settings-unlink",d.s("id"),"trash-2","Отвязать устройство"))}
            }
        }
        @if root {(act("settings-invite","Добавить устройство"))} @else if s.devices.is_array() {small {"Создать QR-код и отвязать устройство можно на основном устройстве."}}
    }
}

fn backup(a: &App) -> Markup {
    let s = &a.settings;
    let phrase = s.has_phrase && !s.password_backup;
    html! {
        small {"Копия содержит историю и скачанные файлы. Ключи устройства в неё не входят. Для продолжения общения понадобится приглашение или привязка устройства."}
        form #backup-form data-submit="settings-backup" {
            @if s.has_phrase {(toggle("phrase","Зашифровать фразой восстановления",phrase))}
            @if !phrase {(password("password","Пароль копии")) (password("repeat","Повторите пароль"))}
            label.setting-toggle {"Включить скачанные файлы" input type="checkbox" name="media" checked;}
            button.primary {"Создать копию"}
        }
        (act("settings-restore-open","Восстановить из копии"))
        h3 {"Фраза восстановления"}
        small {"Эти 24 слова открывают копию. Сохраните их в надёжном месте."}
        (act("settings-phrase-new",if s.has_phrase {"Создать новую фразу"} else {"Создать фразу"}))
        @if s.has_phrase {
            (act("settings-enable-phrase","Включить восстановление аккаунта"))
            (act("settings-save-server","Сохранить текст на сервере"))
        }
        @if !a.chats.is_empty() {
            h3 {"Экспорт переписки"}
            form #export-form data-submit="settings-export" {
                select name="chat" aria-label="Выберите чат" {
                    @for chat in &a.chats {option value=(chat.s("id")) {(a.name(chat.s("id")))}}
                }
                button {"Экспортировать в HTML"}
            }
        }
    }
}

fn restore_form(a: &App) -> Markup {
    let s = &a.settings;
    html! {
        form #restore-settings data-submit="settings-restore" {
            h3 {"Восстановить переписку"}
            (toggle("restore-server","Восстановить текст с сервера",s.restore_server))
            @if s.restore_server {
                label {"Сервер копии" input name="server" value=(server().split_whitespace().next().unwrap_or_default()) required;}
            } @else {
                (act("settings-pick",if s.path.is_empty() {"Выбрать файл .mycelbak"} else {"Выбрать другой файл"}))
                @if !s.path.is_empty() {code {(s.path.rsplit(['/', '\\']).next().unwrap_or_default())}}
                (toggle("restore-phrase","По фразе из 24 слов",s.restore_phrase))
            }
            @if s.restore_server || s.restore_phrase {
                label {"Введите 24 слова по порядку" textarea rows="5" name="words" autocapitalize="off" spellcheck="false" autocomplete="off" required {}}
            } @else {(password("password","Пароль копии"))}
            button.primary disabled[s.busy] {"Восстановить"}
            (act(if a.page=="restore" {"auth-accounts"} else {"close"},"Отмена"))
        }
    }
}

pub fn restore_view(a: &App) -> Markup {
    html! {div.center {div.card.settings {(restore_form(a))}}}
}

pub fn dialog(a: &App) -> Markup {
    html! {
        div.modal {div.card.settings {
            @match a.modal.as_str() {
                "settings-restore" => {(restore_form(a))}
                "settings-phrase" => {
                    h3 {"Фраза восстановления"}
                    p {"Запишите слова по порядку. Повторно посмотреть их нельзя. Не передавайте фразу другим людям."}
                    ol.settings-words {@for word in a.detail.s("phrase").split_whitespace() {li {(word)}}}
                    (act("settings-phrase-save","Я записал(а)"))
                    (act("close","Отмена"))
                }
                "settings-device" => {
                    h3 {"Добавить устройство"}
                    div.settings-qr {(Markup::from_already_escaped(a.detail.s("svg").to_owned()))}
                    p {"На новом устройстве выберите вход по QR или ссылке. Не передавайте этот одноразовый код другим людям."}
                    code {(a.detail.s("link"))}
                    (act("settings-copy","Скопировать ссылку"))
                    (act("close","Закрыть"))
                }
                "settings-notify" => {
                    h3 {"Уведомления Android"}
                    p {"Разрешите уведомления. Если они приходят с задержкой, включите автозапуск и снимите ограничения батареи для Mycel."}
                    @for (id,title) in [("system","Звук и баннеры"),("autostart","Разрешить автозапуск"),("battery","Батарея без ограничений"),("floating","Плашка поверх приложений"),("test","Проверить уведомления")] {
                        button type="button" data-act="settings-notify" data-id=(id) {(title)}
                    }
                    p role="status" {(a.settings.hints)}
                    (act("settings-notify-done","Готово"))
                }
                _ => {(act("close","Закрыть"))}
            }
        }}
    }
}

pub fn view(a: &App) -> Markup {
    let page = a.settings.page.as_str();
    let title = SECTIONS
        .iter()
        .find(|r| r.0 == page)
        .map_or("Настройки", |r| r.2);
    html! {
        header.bar {
            @if !page.is_empty() {(button("settings-open","","arrow-left","Назад"))}
            b {(title)}
        }
        div.scroll.pad.settings {
            @if a.settings.busy {small role="status" {"Выполняется…"}}
            @match page {
                "profile" => {(profile(a))}
                "look" => {(appearance())}
                "privacy" => {(privacy(&a.settings.privacy))}
                "devices" => {(devices(&a.settings))}
                "app" => {(application(a))}
                "network" => {(network(a))}
                "backup" => {(backup(a))}
                "mode" => {
                    (toggle("mode","Режим пространств",!simple()))
                    p {"Пространства позволяют управлять сообществами и запустить собственный якорь. Переписка сохранится при смене режима."}
                }
                "login" => {
                    (toggle("login","Запрашивать пароль при входе",!a.account().b("remembered")))
                    h3 {"Сменить локальный пароль"}
                    form #settings-password data-submit="settings-password" {
                        (password("old","Текущий пароль"))
                        (password("password","Новый пароль"))
                        (password("repeat","Повторите новый пароль"))
                        button.primary {"Сменить пароль"}
                    }
                }
                "data" => {
                    h3 {(a.account().s("name"))} small {"Зашифрованная база хранится здесь"} code {(a.status.s("dir"))}
                    (act("auth-accounts","Сменить аккаунт или пространство"))
                    button.danger type="button" data-act="auth-remove" data-id=(a.space) {"Удалить с этого устройства"}
                }
                _ => {(index(a))}
            }
        }
    }
}

fn redraw() {
    let part = read(|a| {
        if a.page == "restore" {
            "all"
        } else if a.modal.starts_with("settings-") {
            "dialog"
        } else {
            "side"
        }
    });
    paint(part);
}

async fn open(page: &str, space: &str) -> Result {
    let generation = update(|a| {
        a.tab = "settings".into();
        a.settings.page = page.into();
        a.settings.generation += 1;
        a.settings.generation
    });
    paint("side");
    match page {
        "profile" => {
            let link = invoke("dir_account_link_state", json!({}))
                .await
                .unwrap_or_default();
            if username(space).is_none() {
                if let Ok(Value::String(u)) =
                    invoke("dir_name_of", json!({"server":server(),"id":""})).await
                {
                    save(&scoped("dir_user", space), Some(&u));
                }
            }
            update(|a| a.settings.link = link.as_str().unwrap_or_default().into());
        }
        "devices" | "privacy" | "backup" => {
            let result = invoke(
                if page == "backup" { "has_phrase" } else { page },
                json!({}),
            )
            .await?;
            update(|a| {
                if a.space == space {
                    match page {
                        "devices" => a.settings.devices = result,
                        "privacy" => a.settings.privacy = result,
                        _ => a.settings.has_phrase = result == true,
                    }
                }
            });
        }
        "network" => {
            let net = invoke("net_info", json!({})).await?;
            update(|a| a.settings.net = net);
            queue("settings-net-tick", json!({"generation":generation}), 5000);
            if !simple() && pref("anchor", space).is_some_and(|s| !s.is_empty()) {
                let v = invoke("anchor_check", json!({})).await?;
                update(|a| a.settings.anchor = v);
            }
        }
        "app" => {
            let version = invoke("$version", json!({})).await.unwrap_or_default();
            let mut models = 0;
            for (model, mb) in [("fast", 60), ("accurate", 190), ("auto", 73)] {
                if invoke("stt_model", json!({"model":model})).await == Ok(json!(true)) {
                    models += mb;
                }
            }
            if read(|a| a.android) {
                let mut hints = vec![];
                for id in ["backgroundStatus", "vendorStatus"] {
                    if let Ok(Value::String(v)) =
                        invoke("android_notification_settings", json!({"action":id})).await
                    {
                        hints.push(v);
                    }
                }
                let bg = invoke("android_background_mode", json!({"enabled":null}))
                    .await
                    .unwrap_or_default();
                update(|a| {
                    a.settings.background = bg == true;
                    a.settings.hints = hints.join(" ");
                });
            } else if read(|a| a.windows) {
                let on = invoke("autostart", json!({"on":null}))
                    .await
                    .unwrap_or_default();
                update(|a| a.settings.startup = on == true);
            }
            update(|a| {
                a.settings.models = models;
                a.settings.version = version.as_str().unwrap_or_default().into();
            });
        }
        _ => {}
    }
    Ok(())
}

fn url(input: &str) -> Result<String> {
    let v = input.trim().trim_end_matches('/');
    if v.is_empty() || v.contains(char::is_whitespace) || v.contains(['#', '?']) {
        return Err("Проверьте адрес сервера".into());
    }
    if v.starts_with("https://") || v.starts_with("http://") {
        Ok(v.into())
    } else if v.contains("://") {
        Err("Укажите адрес HTTP или HTTPS".into())
    } else {
        Ok(format!("https://{v}"))
    }
}

async fn reconnect(space: &str, key: &str, value: &str) -> Result {
    if invoke("call_session", json!({})).await?.is_object() {
        return Err("Сначала завершите звонок".into());
    }
    let old = storage(key);
    save(key, Some(value));
    if let Err(e) = invoke("unlock", unlock_args(Some(space), "", None, true)).await {
        save(key, old.as_deref());
        return Err(e);
    }
    update(|a| a.settings.checks = Value::Null);
    refresh().await?;
    open("network", space).await?;
    toast("Настройки связи сохранены");
    Ok(())
}

fn checked_password(d: &Value) -> Result<&str> {
    let pw = d.s("password");
    if pw.is_empty() {
        return Err("Введите пароль".into());
    }
    if pw != d.s("repeat") {
        return Err("Пароли не совпадают".into());
    }
    Ok(pw)
}

async fn backup_file(action: &str, d: &Value) -> Result {
    let export = action == "settings-export";
    if export && !confirm("Файл HTML не зашифрован. Любой, у кого он окажется, сможет прочесть переписку. Продолжить?").await {return Ok(());}
    let phrase = read(|a| a.settings.has_phrase && !a.settings.password_backup);
    let pw = if export || phrase {
        ""
    } else {
        checked_password(d)?
    };
    let ext = if export { "html" } else { "mycelbak" };
    let to = if read(|a| a.android) {
        Value::Null
    } else {
        let path=invoke("$save",json!({"defaultPath":if export {"chat.html"} else {"mycel.mycelbak"},"filters":[{"name":ext,"extensions":[ext]}]})).await?;
        if !path.is_string() {
            return Ok(());
        }
        path
    };
    if export {
        let file = invoke("export_chat", json!({"chat":d.s("chat"),"to":to})).await?;
        toast(&format!(
            "Переписка сохранена в {}",
            file.as_str().unwrap_or_default()
        ));
    } else {
        let r = invoke(
            "backup",
            json!({"to":to,"password":pw,"media":d.b("media"),"phrase":phrase}),
        )
        .await?;
        let mut msg = format!("Копия сохранена в {}", r[0].as_str().unwrap_or_default());
        let left = r[1]
            .list()
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if !left.is_empty() {
            msg.push_str(&format!(
                ". Без сохранённого пароля пропущены {}",
                left.join(", ")
            ));
        }
        invoke("$alert", json!({"text":msg})).await?;
    }
    Ok(())
}

async fn restore(d: &Value) -> Result {
    let (remote, phrase, path) = read(|a| {
        (
            a.settings.restore_server,
            a.settings.restore_phrase,
            a.settings.path.clone(),
        )
    });
    let words = d
        .s("words")
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if (remote || phrase) && words.len() != 24 {
        return Err("Введите все 24 слова".into());
    }
    let words = words.join(" ");
    if remote {
        invoke(
            "restore_server_history",
            json!({"server":d.s("server").trim(),"phrase":words}),
        )
        .await?;
    } else {
        if path.is_empty() {
            return Err("Выберите файл копии".into());
        }
        invoke("restore_backup",json!({"path":path,"password":if phrase {&words} else {d.s("password")},"phrase":phrase})).await?;
    }
    invoke("close_space", json!({})).await?;
    emit("reload", json!({}));
    Ok(())
}

async fn setting(d: &Value, space: &str) -> Result {
    let key = d.s("id");
    let on = d.b("checked");
    let val = d.s("value");
    match key {
        "calls" | "last_seen" | "findable" | "read_receipts" => {
            let mut p = read(|a| a.settings.privacy.clone());
            if !p.is_object() {
                return Err("Дождитесь загрузки настроек".into());
            }
            p[key] = if matches!(key, "calls" | "last_seen") {
                json!(val)
            } else {
                json!(on)
            };
            invoke("set_privacy", json!({"privacy":p})).await?;
            update(|a| a.settings.privacy = p);
            if key == "findable" {
                let user = match username(space) {
                    Some(u) => Some(u),
                    None => invoke("dir_name_of", json!({"id":"","server":server()}))
                        .await?
                        .as_str()
                        .map(String::from),
                };
                if let Some(user) = user {
                    auth::register(space, &user).await?;
                }
            }
        }
        "login" => {
            invoke("set_remember", json!({"on":!on})).await?;
            let st = invoke("status", json!({})).await?;
            update(|a| a.status = st);
        }
        "startup" => {
            let v = invoke("autostart", json!({"on":on})).await?;
            update(|a| a.settings.startup = v == true);
        }
        "background" => {
            let v = invoke("android_background_mode", json!({"enabled":on})).await?;
            update(|a| a.settings.background = v == true);
        }
        "phrase" => update(|a| a.settings.password_backup = !on),
        "restore-server" => update(|a| a.settings.restore_server = on),
        "restore-phrase" => update(|a| a.settings.restore_phrase = on),
        "n0" => reconnect(space, &scoped("n0", space), if on { "1" } else { "0" }).await?,
        "mode" => {
            if !confirm("Сменить режим и перезапустить интерфейс? Переписка сохранится.").await
            {
                return Ok(());
            }
            if invoke("call_session", json!({})).await?.is_object() {
                return Err("Сначала завершите звонок".into());
            }
            save("mode", Some(if on { "spaces" } else { "simple" }));
            invoke("close_space", json!({})).await?;
            emit("reload", json!({}));
        }
        "link_preview" => save(key, Some(if on { "1" } else { "0" })),
        "messageSound" | "incomingSound" | "mycel.animations" => {
            if key == "incomingSound" {
                invoke("set_notification_sound", json!({"enabled":on})).await?;
            }
            save(key, Some(if on { "on" } else { "off" }));
            if key == "mycel.animations" {
                emit("appearance", json!({}));
            }
        }
        "theme" | "accent" | "msg_size" | "wall_light" | "wall_dark" => {
            save(key, Some(val));
            emit("appearance", json!({}));
            if matches!(key, "theme" | "accent") {
                let look = format!(
                    "{} {}",
                    option("theme", "system"),
                    option("accent", "amber")
                );
                invoke("set_look", json!({"v":look})).await?;
            }
        }
        "stt_mode" | "stt_kind" | "stt_view" => save(key, Some(val)),
        _ => {}
    }
    Ok(())
}

async fn run(action: &str, d: &Value, space: &str) -> Result {
    let id = d.s("id");
    match action {
        "settings-open"=>open(id,space).await?,
        "settings-toggle"|"settings-choice"=>setting(d,space).await?,
        "settings-sync-look"=>{
            if let Ok(Value::String(v))=invoke("get_look",json!({})).await
                && let Some((theme,accent))=v.split_once(' ')
                && THEMES.iter().any(|r|r.0==theme) && ACCENTS.iter().any(|r|r.0==accent)
                && read(|a| a.space==space)
            {
                save("theme",Some(theme));save("accent",Some(accent));emit("appearance",json!({}));
            }
        }
        "settings-wall"|"settings-wall-reset"=>{
            let key=wall_key();
            if action=="settings-wall-reset" {save(key,None);}
            else if let Value::String(photo)=invoke("$wallpaper",json!({})).await? {
                if !photo.starts_with("data:image/"){return Err("Не удалось открыть фото".into());}
                save(key,Some(&photo));
                if storage(key).as_deref()!=Some(&photo){return Err("Недостаточно места для этого фото".into());}
            }
            emit("appearance",json!({}));
        }
        "settings-profile"=>{
            let name=d.s("name").trim();
            if name.is_empty(){return Err("Введите имя".into());}
            invoke("set_profile",json!({"name":name,"avatar":d.s("avatar").trim(),"color":d.s("color").parse::<u8>().unwrap_or_default().min(7)})).await?;
            save(&scoped("acct_name",space),Some(name));
            refresh().await?;
            toast("Профиль сохранён");
        }
        "settings-username"=>{
            let name=d.s("username").trim().trim_start_matches('@').to_ascii_lowercase();
            if !(5..=32).contains(&name.len()) || !name.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'_') {return Err("Допустимы 5–32 латинские буквы, цифры или подчёркивания".into());}
            auth::register(space,&name).await?;
            toast("Имя пользователя сохранено");
        }
        "settings-server"=>{
            let addr=d.s("server").trim();
            if !addr.is_empty() && urls(addr).iter().any(|v|url(v).is_err()) {return Err("Проверьте адрес сервера".into());}
            save("server",if addr.is_empty()||addr==DEFAULT_SERVER {None} else {Some(addr)});
            toast("Адрес сохранён");
        }
        "settings-enroll"=>{
            let user=username(space).ok_or("Сначала задайте имя пользователя")?;
            if read(|a|a.settings.link=="required") {
                let pin=invoke("dir_resume_account_link",json!({"server":server(),"username":user,"password":d.s("password")})).await?;
                if let Some(pin)=pin.as_str() {
                    let old=server();
                    let next=old.split_whitespace().map(|u|if Some(u)==pin.split('#').next(){pin}else{u}).collect::<Vec<_>>().join(" ");
                    save("server",Some(&next));
                }
                update(|a|a.settings.link="pending".into());
            } else {
                let pw=checked_password(d)?;
                if pw.chars().count()<12 {return Err("Нужно не менее 12 символов".into());}
                let pinned=auth::register(space,&user).await?;
                invoke("dir_enroll_password",json!({"server":pinned,"username":user,"password":pw})).await?;
                toast("Вход по имени и паролю включён");
            }
        }
        "settings-password"=>{
            invoke("change_password",json!({"old":d.s("old"),"new":checked_password(d)?})).await?;
            toast("Пароль изменён");
        }
        "settings-invite"=>{
            let invite=invoke("device_invite",json!({})).await?;
            show_modal("settings-device",invite);
        }
        "settings-copy"=>{
            let text=read(|a|a.detail.s("link").to_owned());
            invoke("$copy",json!({"text":text})).await?;
            toast("Ссылка скопирована");
        }
        "settings-unlink"=>{
            if confirm("Отвязать устройство? Оно перестанет получать ваши чаты.").await {
                invoke("unlink_device",json!({"id":id})).await?;
                open("devices",space).await?;
            }
        }
        "settings-refresh-net"|"settings-net-tick"=>{
            let live=||read(|a|a.page=="main"&&a.tab=="settings"&&a.settings.page=="network"&&a.settings.generation==d.n("generation"));
            let tick=action=="settings-net-tick";
            if tick && !live(){return Ok(());}
            if tick {queue(action,d.clone(),5000);}
            if !tick || read(|a|a.visible) {
                let net=invoke("net_info",json!({})).await?;
                if !tick||live(){update(|a|a.settings.net=net);}
            }
        }
        "settings-relay-add"|"settings-relay-remove"|"settings-relay-default"=>{
            let mut list=relays(space);
            match action {
                "settings-relay-add"=>{
                    let addr=url(d.s("url"))?;
                    if list.contains(&addr){return Err("Такой сервер уже есть".into());}
                    list.push(addr);
                }
                "settings-relay-remove"=>list.retain(|v|v!=id),
                _=>list=DEFAULT_RELAYS.map(String::from).to_vec(),
            }
            reconnect(space,&scoped("relays",space),&json!(list).to_string()).await?;
        }
        "settings-mailbox"=>{
            let v=d.s("url").trim();
            let addr=if v.is_empty(){String::new()}else{url(v)?};
            reconnect(space,"mailbox",&addr).await?;
        }
        "settings-check-box"|"settings-check-relays"=>{
            let mailbox=action=="settings-check-box";
            let mut list=if mailbox {vec![option("mailbox",DEFAULT_MAILBOX)]} else {relays(space)};
            if !mailbox && !simple() && let Some(v)=pref("anchor",space) && !v.is_empty() && !list.contains(&v) {list.push(v);}
            let result=invoke("check_servers",json!({"urls":list,"mailbox":mailbox})).await?;
            update(|a|a.settings.checks=result);
        }
        "settings-anchor-on"|"settings-anchor-off"=>{
            let addr=if action=="settings-anchor-on" {
                invoke("anchor_port_free",json!({"port":3340})).await?;
                let ip=invoke("public_ip",json!({})).await?;
                format!("http://{}:3340",ip.as_str().ok_or("Не удалось определить внешний адрес")?)
            } else {String::new()};
            reconnect(space,&scoped("anchor",space),&addr).await?;
        }
        "settings-anchor-check"=>{
            let v=invoke("anchor_check",json!({})).await?;
            update(|a|a.settings.anchor=v);
        }
        "settings-stt-delete"=>{
            if confirm("Удалить загруженные модели? Для следующей расшифровки их придётся скачать снова.").await {
                invoke("stt_delete",json!({})).await?;
                update(|a|a.settings.models=0);
            }
        }
        "settings-check"|"settings-check-auto"=>{
            let result=invoke("update_check",json!({})).await;
            if result.is_err() && action=="settings-check-auto"{return Ok(());}
            let result=result?;
            if result.is_null() && action=="settings-check" {toast("Установлена последняя версия");}
            update(|a|a.settings.release=result);
        }
        "settings-install"=>{
            let release=read(|a|a.settings.release.clone());
            update(|a|a.settings.progress=Some(0));
            redraw();
            let result=invoke("update_install",json!({"version":release.s("version"),"url":release.s("url")})).await;
            update(|a|a.settings.progress=None);
            result?;
        }
        "settings-progress"=>update(|a|if a.settings.progress.is_some() {
            a.settings.progress=Some(d.n("done").saturating_mul(100).checked_div(d.n("total")).unwrap_or_default().min(100));
        }),
        "settings-notify-setup"=>show_modal("settings-notify",Value::Null),
        "settings-notify"=>{
            let hint=invoke("android_notification_settings",json!({"action":id})).await?;
            update(|a|a.settings.hints=hint.as_str().unwrap_or_default().into());
        }
        "settings-notify-done"=>{save("notify_setup",Some("1"));close_modal();}
        "settings-phrase-new"=>{
            if !read(|a|a.settings.has_phrase)||confirm("Для старых копий понадобится старая фраза. Создать новую?").await {
                let phrase=invoke("new_phrase",json!({})).await?;
                show_modal("settings-phrase",json!({"phrase":phrase}));
            }
        }
        "settings-phrase-save"=>{
            let phrase=read(|a|a.detail.s("phrase").to_owned());
            invoke("set_phrase",json!({"phrase":phrase})).await?;
            update(|a|{a.settings.has_phrase=true;a.settings.password_backup=false;});
            close_modal();
        }
        "settings-enable-phrase"=>{
            invoke("enable_account_phrase",json!({"server":server()})).await?;
            toast("Восстановление по 24 словам включено");
        }
        "settings-save-server"=>{
            if confirm("Сохранить зашифрованный текст переписки на сервере? Копия заменит предыдущую для этой фразы.").await {
                invoke("save_server_history",json!({"server":server()})).await?;
                toast("Текстовая копия сохранена");
            }
        }
        "settings-backup"|"settings-export"=>backup_file(action,d).await?,
        "settings-restore-open"=>show_modal("settings-restore",Value::Null),
        "settings-pick"=>{
            let file=if read(|a|a.android) {invoke("$backupFile",json!({})).await?}
            else {invoke("$open",json!({"filters":[{"name":"Mycel","extensions":["mycelbak"]}]})).await?};
            if let Value::String(path)=file {update(|a|a.settings.path=path);}
        }
        "settings-restore"=>restore(d).await?,
        _=>{}
    }
    Ok(())
}

pub async fn handle(action: &str, d: &Value) -> Result {
    let space = read(|a| a.space.clone());
    let background = matches!(
        action,
        "settings-progress"
            | "settings-net-tick"
            | "settings-check-auto"
            | "settings-sync-look"
            | "settings-notify-setup"
    );
    if !background && update(|a| std::mem::replace(&mut a.settings.busy, true)) {
        return Ok(());
    }
    let result = run(action, d, &space).await;
    if !background {
        update(|a| a.settings.busy = false);
    }
    if !background || read(|a| a.tab == "settings" || a.modal == "settings-notify") {
        redraw();
    }
    result
}
