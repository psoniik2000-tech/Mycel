//! Unlocking existing data, onboarding, switching accounts and handling invite links.
use super::*;

#[derive(Default)]
pub struct Auth {
    selected: String,
    previous: String,
    // Only an empty space created by this flow can be discarded automatically.
    draft: String,
    link: String,
    joining: bool,
    made: bool,
    registered: Option<(String, String)>,
    busy: bool,
    error: String,
    pending_link: String,
}

fn username(raw: &str) -> Result<String> {
    let name = raw.trim();
    let name = name.strip_prefix('@').unwrap_or(name).to_ascii_lowercase();
    if !(5..=32).contains(&name.len())
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Err("Для имени нужны 5–32 знака. Используйте латинские буквы, цифры и _".into());
    }
    Ok(name)
}

fn recovery_words(raw: &str) -> Result<String> {
    let words: Vec<_> = raw.split_whitespace().collect();
    if words.len() != 24 {
        return Err(format!(
            "Введите все 24 слова по порядку. Сейчас введено {}",
            words.len()
        ));
    }
    Ok(words.join(" ").to_lowercase())
}

fn pin_server(servers: &str, pin: &str) -> String {
    let base = pin.split('#').next().unwrap_or_default();
    servers
        .split_whitespace()
        .map(|s| if s == base { pin } else { s })
        .collect::<Vec<_>>()
        .join(" ")
}

fn remember(space: &str, name: &str, servers: &str, pin: &str) {
    save("server", Some(&pin_server(servers, pin)));
    save(&scoped("dir_user", space), Some(name));
}

pub async fn register(space: &str, name: &str) -> Result<String> {
    let name = username(name)?;
    let endpoint = server();
    let response = invoke("dir_register", json!({"username":name, "server":endpoint})).await?;
    let pin = response
        .as_str()
        .ok_or("Сервер не подтвердил регистрацию")?;
    if server() == endpoint {
        remember(space, &name, &endpoint, pin);
    }
    Ok(pin.into())
}

async fn keep_registered(space: &str) {
    let current = || read(|a| a.page == "main" && a.space == space && !a.archive());
    if space.is_empty() || !current() {
        return;
    }
    let mut name = storage(&scoped("dir_user", space));
    if name.is_none() {
        name = invoke("dir_name_of", json!({"server":server(), "id":""}))
            .await
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned));
    }
    if let Some(name) = name
        && current()
    {
        let _ = register(space, &name).await;
    }
    if !current() {
        return;
    }
    let existing = server();
    let Ok(data) = invoke("dir_cluster", json!({"server":existing})).await else {
        return;
    };
    if !current() || server() != existing {
        return;
    }
    let mut known = existing.clone();
    for candidate in data.list().iter().filter_map(Value::as_str) {
        let host = candidate.split('#').next().unwrap_or_default();
        if (host.starts_with("https://") || host.starts_with("http://"))
            && !candidate.contains(char::is_whitespace)
            && !urls(&known).contains(&host)
        {
            known.push(' ');
            known.push_str(candidate);
        }
    }
    if known != existing {
        save("server", Some(&known));
    }
}

fn space_row<'a>(status: &'a Value, id: &str) -> Option<&'a Value> {
    status["spaces"]
        .list()
        .iter()
        .find(|row| row.s("id") == id && !id.is_empty())
}

fn can_discard(id: &str, status: &Value) -> bool {
    !id.is_empty()
        && status.s("current") == id
        && status["in_space"] == false
        && space_row(status, id).is_some_and(|s| !s.b("archiveOnly"))
}

async fn status() -> Result<Value> {
    let s = invoke("status", json!({})).await?;
    update(|a| a.status = s.clone());
    Ok(s)
}

fn page(name: &str) {
    update(|a| a.page = name.to_owned());
    paint("stage");
}

fn forget(id: &str) {
    emit("forget", json!({"space":id}));
    for key in ["acct_name", "dir_user", "anchor", "relays", "n0"] {
        save(&scoped(key, id), None);
    }
}

async fn discard_empty() -> Result {
    let draft = read(|a| a.auth.draft.clone());
    if draft.is_empty() {
        return Ok(());
    }
    if can_discard(&draft, &status().await?) {
        invoke("remove_space", json!({"id":draft})).await?;
        forget(&draft);
        status().await?;
    }
    update(|a| a.auth.draft.clear());
    Ok(())
}

async fn finish() -> Result {
    enter_main().await?;
    update(|a| {
        let pending_link = std::mem::take(&mut a.auth.pending_link);
        a.auth = Auth {
            busy: true,
            pending_link,
            ..Auth::default()
        };
    });
    Ok(())
}

async fn unlock_existing(id: &str, password: Option<&str>, remember: bool) -> Result {
    let args = unlock_args(Some(id), "", password, remember);
    let ready = invoke("unlock", args).await.map_err(|e| {
        if e.starts_with("wrong password or corrupt database") {
            "Неверный пароль или повреждённая база данных".to_string()
        } else if e == "no saved password" {
            "Сохранённый пароль недоступен. Введите его ещё раз.".to_string()
        } else {
            e
        }
    })?;
    if ready == true {
        return finish().await;
    }
    status().await?;
    page("onboard");
    Ok(())
}

async fn enter(id: &str, s: &Value) -> Result {
    let row = space_row(s, id).ok_or("Аккаунт не найден на этом устройстве")?;
    update(|a| {
        a.auth.selected = id.to_owned();
        a.auth.joining = false;
        a.auth.link.clear();
    });
    if s.s("current") == id {
        if s.b("in_space") {
            return finish().await;
        }
        page("onboard");
    } else if row.b("remembered") {
        page("opening");
        if let Err(e) = unlock_existing(id, None, true).await {
            page("unlock");
            return Err(e);
        }
    } else {
        page("unlock");
    }
    Ok(())
}

fn choose_mode(mode: &str) {
    if !matches!(storage("mode").as_deref(), Some("spaces" | "simple")) {
        save("mode", Some(mode));
    }
}

fn account_list(s: &Value) {
    page(if s["spaces"].list().is_empty() {
        "welcome"
    } else {
        "accounts"
    });
}

async fn cancel() -> Result {
    discard_empty().await?;
    let previous = update(|a| {
        let old = std::mem::take(&mut a.auth);
        a.auth.busy = true;
        a.auth.pending_link = old.pending_link;
        old.previous
    });
    let s = status().await?;
    if space_row(&s, &previous).is_some() {
        return enter(&previous, &s).await;
    }
    if s["spaces"].list().is_empty() {
        save("mode", None);
    }
    account_list(&s);
    Ok(())
}

async fn prepare(name: &str, password: &str, remember: bool) -> Result<String> {
    if password.is_empty() {
        return Err("Введите пароль".into());
    }
    let before = status().await?;
    let draft = read(|a| a.auth.draft.clone());
    if !draft.is_empty() && before.s("current") == draft {
        return Ok(draft);
    }
    invoke("unlock", unlock_args(None, name, Some(password), remember)).await?;
    let s = status().await?;
    let id = s.s("current");
    if space_row(&before, id).is_some() || !can_discard(id, &s) {
        return Err("Не удалось открыть новый аккаунт".into());
    }
    update(|a| a.auth.draft = id.into());
    Ok(id.into())
}

async fn signup(d: &Value) -> Result {
    let password = d.s("password");
    if password.chars().count() < 12 {
        return Err("Пароль должен содержать не менее 12 символов".into());
    }
    let registered = read(|a| a.auth.registered.clone());
    let name = match &registered {
        Some((name, _)) => name.clone(),
        None => username(d.s("username"))?,
    };
    let space = prepare(PERSONAL, password, d.b("remember")).await?;
    if !read(|a| a.auth.made) {
        if let Err(e) = invoke("create_space", json!({})).await {
            discard_empty().await?;
            return Err(e);
        }
        update(|a| a.auth.made = true);
    }
    let pin = if let Some((_, pin)) = registered {
        pin
    } else {
        invoke(
            "set_profile",
            json!({"name":name,"avatar":"","color":time()%8}),
        )
        .await?;
        let pin = register(&space, &name).await?;
        update(|a| a.auth.registered = Some((name.clone(), pin.clone())));
        pin
    };
    invoke(
        "dir_enroll_password",
        json!({"server":pin,"username":name,"password":password}),
    )
    .await?;
    finish().await
}

fn invite_kind(link: &str) -> Result<&str> {
    let Some(rest) = link.strip_prefix("mycel://") else {
        return Err("Нужна ссылка Mycel".into());
    };
    match rest.split_once('/') {
        Some((kind @ ("device" | "contact" | "join"), id))
            if !id.is_empty() && !id.contains(char::is_whitespace) =>
        {
            Ok(kind)
        }
        _ => Err("Скопируйте ссылку Mycel целиком".into()),
    }
}

async fn login(method: &str, d: &Value) -> Result {
    let endpoint = d.s("server").trim();
    let link = d.s("link").trim();
    let password = d.s("password");
    let phrase;
    let (cmd, args, secret) = match method {
        "device" => {
            if invite_kind(link)? != "device" {
                return Err("Вставьте ссылку из раздела «Устройства»".into());
            }
            ("join", json!({"link":link}), password)
        }
        "phrase" => {
            phrase = recovery_words(d.s("words"))?;
            (
                "dir_phrase_login",
                json!({"server":endpoint, "phrase":phrase}),
                phrase.as_str(),
            )
        }
        _ => (
            "dir_password_login",
            json!({"server":endpoint, "username":username(d.s("username"))?, "password":password}),
            password,
        ),
    };
    if method != "device" && endpoint.is_empty() {
        return Err("Укажите сервер аккаунта".into());
    }
    let space = prepare(PERSONAL, secret, d.b("remember")).await?;
    let response = match invoke(cmd, args).await {
        Ok(v) => v,
        Err(e) => {
            discard_empty().await?;
            return Err(e);
        }
    };
    match method {
        "phrase" => {
            if let (Some(name), Some(pin)) = (response[0].as_str(), response[1].as_str()) {
                remember(&space, name, endpoint, pin);
            }
        }
        "device" => {}
        _ => {
            if let Some(pin) = response.as_str() {
                remember(&space, &username(d.s("username"))?, endpoint, pin);
            }
        }
    }
    finish().await
}

async fn onboard(d: &Value) -> Result {
    let name = d.s("name").trim();
    if name.is_empty() {
        return Err("Укажите своё имя".into());
    }
    let joining = read(|a| a.auth.joining);
    if joining {
        let link = d.s("link").trim();
        if invite_kind(link)? == "device" {
            return Err("Для привязки устройства выберите вход по QR или ссылке".into());
        }
        invoke("join", json!({"link":link})).await?;
    } else {
        invoke("create_space", json!({})).await?;
    }
    if let Err(e) = invoke(
        "set_profile",
        json!({"name":name, "avatar":"", "color":time()%8}),
    )
    .await
    {
        toast(&format!("Не удалось сохранить имя. {e}"));
    }
    finish().await
}

async fn follow_link(raw: &str) -> Result {
    let link = raw.trim();
    let kind = invite_kind(link)?;
    let main = read(|a| a.page == "main" && !a.archive());
    if main && kind == "contact" {
        if !confirm("Добавить контакт по этой ссылке?").await {
            return Ok(());
        }
        let previous = read(|a| {
            a.chats
                .iter()
                .map(|c| c.s("id").to_owned())
                .collect::<Vec<_>>()
        });
        let result = invoke("join", json!({"link":link})).await?;
        refresh().await?;
        let id = result.as_str().map(str::to_owned).or_else(|| {
            read(|a| {
                let mut ids =
                    a.chats.iter().map(|c| c.s("id")).filter(|id| {
                        !id.is_empty() && !previous.iter().any(|old| old.as_str() == *id)
                    });
                let first = ids.next()?;
                ids.next().is_none().then(|| first.to_owned())
            })
        });
        if let Some(id) = id {
            open_chat(&id).await?;
        }
        return Ok(());
    }
    if main && kind == "join" && simple() {
        if !confirm("Вступить в группу по этой ссылке?").await {
            return Ok(());
        }
        let id = invoke("join_group", json!({"link":link, "name":""})).await?;
        return enter(id.as_str().ok_or("Группа недоступна")?, &status().await?).await;
    }
    if read(|a| a.auth.made || !a.auth.draft.is_empty() && a.page != "onboard") {
        return Err("Сначала завершите начатый вход".into());
    }
    if kind == "device" && read(|a| a.page == "onboard") {
        return Err(
            "Для привязки устройства отмените создание пространства и выберите вход по QR".into(),
        );
    }
    let onboard = read(|a| a.page == "onboard");
    update(|a| {
        a.auth.selected.clear();
        a.auth.link = link.into();
        a.auth.joining = true;
    });
    if kind == "device" {
        choose_mode("simple");
        page("device");
    } else {
        choose_mode(if kind == "contact" {
            "simple"
        } else {
            "spaces"
        });
        page(if onboard { "onboard" } else { "unlock" });
    }
    Ok(())
}

async fn remove(id: &str) -> Result {
    let s = status().await?;
    let row = space_row(&s, id).ok_or("Аккаунт уже удалён")?;
    let warning = if row.b("archiveOnly") {
        "На этом устройстве будут удалены импортированная переписка и файлы."
    } else {
        "На этом устройстве будут удалены ключи, переписка и файлы. Если это основное устройство, вы можете потерять доступ к аккаунту."
    };
    if !confirm(&format!(
        "Удалить «{}» с этого устройства?\n\n{warning}",
        row.s("name")
    ))
    .await
    {
        return Ok(());
    }
    invoke("remove_space", json!({"id":id})).await?;
    forget(id);
    update(|a| {
        if a.auth.previous == id {
            a.auth.previous.clear();
        }
        a.auth.selected.clear();
    });
    account_list(&status().await?);
    Ok(())
}

async fn run(action: &str, d: &Value) -> Result {
    let id = d.s("id");
    match action {
        "auth-start" => {
            page("opening");
            let s = status().await?;
            let id = s["current"].as_str().unwrap_or(s.s("last"));
            if space_row(&s, id).is_some() {
                enter(id, &s).await?;
            } else {
                account_list(&s);
            }
        }
        "auth-enter" => enter(id, &status().await?).await?,
        "auth-accounts" => account_list(&status().await?),
        "auth-new" => page("welcome"),
        "auth-back" => cancel().await?,
        "auth-remove" => remove(id).await?,
        "auth-restore" => page("restore"),
        "auth-link" => follow_link(d.s("link")).await?,
        "auth-scan" => {
            let data = invoke("$scan", json!({})).await?;
            let value = data.as_str().unwrap_or_default().trim();
            if (invite_kind(value)? == "device") != read(|a| a.page == "device") {
                return Err("Этот QR-код предназначен для другого способа входа".into());
            }
            update(|a| a.auth.link = value.into());
            emit("auth-link", json!({"link":value}));
        }
        "auth-form" if matches!(id, "register" | "password" | "device" | "phrase") => {
            choose_mode("simple");
            update(|a| a.auth.link.clear());
            page(id);
        }
        "auth-form" if matches!(id, "create" | "join") => {
            choose_mode("spaces");
            update(|a| {
                a.auth.selected.clear();
                a.auth.joining = id == "join";
                a.auth.link.clear();
            });
            page("unlock");
        }
        "auth-unlock" => {
            let pw = d.s("password");
            let (id, joining, contact) = read(|a| {
                (
                    a.auth.selected.clone(),
                    a.auth.joining,
                    a.auth.link.starts_with("mycel://contact/"),
                )
            });
            if pw.is_empty() {
                return Err("Введите пароль".into());
            }
            if id.is_empty() {
                if pw != d.s("repeat") {
                    return Err("Пароли не совпадают".into());
                }
                let name = d.s("title").trim();
                let name = if name.is_empty() && joining {
                    if contact { PERSONAL } else { "Группа" }
                } else {
                    name
                };
                if name.is_empty() {
                    return Err("Введите название пространства".into());
                }
                prepare(name, pw, d.b("remember")).await?;
                page("onboard");
            } else {
                unlock_existing(&id, Some(pw), d.b("remember")).await?;
            }
        }
        "auth-register" => signup(d).await?,
        "auth-login" => login(&read(|a| a.page.clone()), d).await?,
        "auth-continue" if read(|a| a.auth.made) => finish().await?,
        "auth-onboard" => onboard(d).await?,
        "auth-switch" => update(|a| a.auth.joining = !a.auth.joining),
        "auth-forgot" => page("forgot"),
        "auth-retry" => page("unlock"),
        _ => return Err("Действие недоступно".into()),
    }
    Ok(())
}

pub async fn handle(action: &str, d: &Value) -> Result {
    if action == "auth-registered" {
        let space = read(|a| d["space"].as_str().unwrap_or(&a.space).to_owned());
        keep_registered(&space).await;
        return Ok(());
    }
    let start = update(|a| {
        if a.auth.busy {
            if action == "auth-link" {
                a.auth.pending_link = d.s("link").into();
            }
            return false;
        }
        if a.page == "main" {
            a.auth.previous = a.space.clone();
        }
        a.auth.busy = true;
        a.auth.error.clear();
        true
    });
    if !start {
        return Ok(());
    }
    if !read(|a| a.page == "main") {
        paint("stage");
    }
    let result = run(action, d).await;
    let pending = update(|a| {
        a.auth.busy = false;
        if let Err(e) = &result
            && e != "cancelled"
        {
            a.auth.error.clone_from(e);
            if a.page == "opening" {
                a.page = "accounts".into();
            }
        }
        std::mem::take(&mut a.auth.pending_link)
    });
    if !pending.is_empty() {
        queue("auth-link", json!({"link":pending}), 0);
    }
    if read(|a| a.page == "main") {
        return result;
    }
    paint("stage");
    Ok(())
}

fn choice(id: &str, glyph: &str, label: &str) -> Markup {
    html! {
        button type="button" class="auth-choice" data-act="auth-form" data-id=(id) {
            (icon(glyph, 19)) span { (label) } (icon("chevron-right", 16))
        }
    }
}

fn remember_box() -> Markup {
    html! { label.check { input type="checkbox" name="remember" checked; "Запомнить на этом устройстве" } }
}

fn link_input(a: &App, device: bool) -> Markup {
    html! {
        label { "Ссылка-приглашение"
            textarea id="auth-link" name="link" rows="3" required autocomplete="off" spellcheck="false"
                placeholder=(if device { "mycel://device/…" } else { "mycel://join/…" }) { (&a.auth.link) }
        }
        @if a.android {
            button type="button" data-act="auth-scan" { (icon("scan-line", 19)) "Сканировать QR" }
        }
    }
}

fn login_view(a: &App) -> Markup {
    let signup = a.page == "register";
    let device = a.page == "device";
    let phrase = a.page == "phrase";
    let auth = &a.auth;
    html! {
        h1 { (match a.page.as_str() {
            "register" => "Регистрация",
            "device" => "Вход по QR или ссылке",
            "phrase" => "Восстановление аккаунта",
            _ => "Вход в аккаунт",
        }) }
        form id=(format!("auth-{}", a.page)) data-submit=(if signup { "auth-register" } else { "auth-login" }) {
            @if device {
                p { "На основном устройстве откройте «Настройки» → «Устройства» → «Добавить устройство»." }
                (link_input(a, true))
            } @else if phrase {
                label { "24 слова восстановления по порядку"
                    textarea rows="4" name="words" autocomplete="off" autocapitalize="off" spellcheck="false" required {}
                }
            } @else {
                label { "Имя пользователя"
                    input name="username" autocomplete="username" autocapitalize="off" spellcheck="false" required
                        placeholder="@username" maxlength="33" readonly[auth.registered.is_some()]
                        value=(auth.registered.as_ref().map_or("", |(name, _)| name.as_str()));
                }
                @if signup { small { "От 5 до 32 знаков. Латинские буквы, цифры и _" } }
            }
            @if !phrase {
                label { (if device { "Пароль на этом устройстве" } else { "Пароль аккаунта" })
                    input type="password" name="password" required readonly[auth.made]
                        autocomplete=(if signup || device { "new-password" } else { "current-password" });
                }
                @if signup { small { "От 12 символов. С этим паролем можно войти на другом устройстве." } }
            }
            @if !signup && !device {
                details {
                    summary { "Сервер аккаунта" }
                    input name="server" aria-label="Адрес сервера аккаунта" value=(server()) autocomplete="off" required;
                }
            }
            (remember_box())
            button.primary type="submit" {
                (if signup { "Зарегистрироваться" } else if phrase { "Восстановить доступ" } else { "Войти" })
            }
        }
        @if auth.made {
            button type="button" data-act="auth-continue" {
                (if auth.registered.is_some() { "Настроить вход позже" } else { "Продолжить без имени пользователя" })
            }
        } @else {
            @if a.page != "password" { (choice("password", "key-round", "Войти по паролю")) }
            @if !device { (choice("device", "qr-code", "Войти по QR или ссылке")) }
            @if a.page == "password" { (choice("phrase", "lock-keyhole", "Восстановить по 24 словам")) }
        }
    }
}

pub fn view(a: &App) -> Markup {
    if a.page == "restore" {
        return settings::restore_view(a);
    }
    let auth = &a.auth;
    let spaces = a.status["spaces"].list();
    let selected = space_row(&a.status, &auth.selected);
    let new = auth.selected.is_empty();
    let joining = auth.joining;
    let back = match a.page.as_str() {
        "opening" | "" | "forgot" => false,
        "accounts" => !auth.previous.is_empty(),
        "welcome" => !spaces.is_empty(),
        _ => !auth.made,
    };
    html! {
        main.auth-page {
            section.auth-box aria-busy=(auth.busy.to_string()) {
                div.auth-brand { img src="/app-icon.svg" alt="" width="42" height="42"; "Mycel" }
                fieldset disabled[auth.busy] {
                    @match a.page.as_str() {
                        "" | "opening" => { p role="status" { "Открываем аккаунт…" } }
                        "welcome" => {
                            h1 { "Добро пожаловать" }
                            button.primary type="button" data-act="auth-form" data-id="register" { "Зарегистрироваться" }
                            button type="button" data-act="auth-form" data-id="password" { "Войти в аккаунт" }
                            div.auth-options {
                                (choice("create", "hash", "Создать пространство"))
                                (choice("join", "link", "Вступить по ссылке"))
                                button.auth-choice type="button" data-act="auth-restore" {
                                    (icon("archive-restore", 19)) span { "Восстановить из копии" } (icon("chevron-right", 16))
                                }
                            }
                        }
                        "accounts" => {
                            h1 { "Аккаунты и группы" }
                            @for (i, row) in spaces.iter().enumerate() {
                                @let id = row.s("id");
                                @let name = if row.s("name") == PERSONAL {
                                    storage(&scoped("acct_name", id)).or_else(|| storage(&scoped("dir_user", id)).map(|s| format!("@{s}")))
                                        .unwrap_or_else(|| format!("Аккаунт {}", i + 1))
                                } else { row.s("name").to_owned() };
                                div.auth-row {
                                    button.auth-choice type="button" data-act="auth-enter" data-id=(id) {
                                        (icon(if row.b("archiveOnly") { "archive" } else if row.s("name") == PERSONAL { "circle-user" } else { "users" }, 19))
                                        span.ellipsis { (name) @if row.b("archiveOnly") { " · копия" } }
                                        @if id == a.status.s("current") { (icon("check", 18)) }
                                    }
                                    (button("auth-remove", id, "trash-2", "Удалить с этого устройства"))
                                }
                            }
                            button.primary type="button" data-act="auth-new" { (icon("plus", 18)) "Добавить аккаунт или группу" }
                            button.link type="button" data-act="auth-restore" { "Восстановить из копии" }
                        }
                        "unlock" => {
                            h1 { (selected.map(|s| s.s("name")).unwrap_or(if joining { "Вступить по ссылке" } else { "Новое пространство" })) }
                            p { (if new { "Придумайте пароль для шифрования переписки на этом устройстве." } else { "Введите пароль для доступа к переписке." }) }
                            form id=(format!("auth-unlock-{}-{joining}", auth.selected)) data-submit="auth-unlock" {
                                @if new && !joining {
                                    label { "Название на этом устройстве"
                                        input name="title" maxlength="64" required
                                            value=(if spaces.is_empty() { "Моё пространство".into() } else { format!("Пространство {}", spaces.len()+1) });
                                    }
                                }
                                label { "Пароль"
                                    input type="password" name="password" required autocomplete=(if new { "new-password" } else { "current-password" });
                                }
                                @if new { label { "Повторите пароль" input type="password" name="repeat" autocomplete="new-password" required; } }
                                (remember_box())
                                button.primary type="submit" { (if new { "Продолжить" } else { "Открыть" }) }
                            }
                            @if !new { button.link type="button" data-act="auth-forgot" { "Забыли пароль?" } }
                        }
                        "forgot" => {
                            h1 { "Забыли пароль?" }
                            p { "Локальный пароль шифрует переписку на этом устройстве. Восстановить сам пароль нельзя. Если есть резервная копия, откройте её отдельно." }
                            button.primary type="button" data-act="auth-retry" { "Попробовать ещё раз" }
                            button type="button" data-act="auth-restore" { "Восстановить из копии" }
                            button.danger type="button" data-act="auth-remove" data-id=(&auth.selected) { "Удалить с этого устройства" }
                        }
                        "onboard" => {
                            h1 { (if joining { "Принять приглашение" } else { "Создать пространство" }) }
                            form id=(format!("auth-onboard-{joining}")) data-submit="auth-onboard" {
                                label { "Ваше имя" input name="name" autocomplete="nickname" maxlength="64" required; }
                                small { "Это имя увидят другие участники." }
                                @if joining { (link_input(a, false)) }
                                button.primary type="submit" { (if joining { "Принять приглашение" } else { "Создать" }) }
                            }
                            button.link type="button" data-act="auth-switch" { (if joining { "Создать своё пространство" } else { "Вступить по ссылке" }) }
                        }
                        _ => { (login_view(a)) }
                    }
                    @if !auth.error.is_empty() { div.error role="alert" { (&auth.error) } }
                    @if auth.busy && a.page != "opening" { small role="status" { (if a.page == "onboard" && joining { "Ищем пригласившего. Его Mycel должен быть в сети." } else { "Подождите…" }) } }
                    @if back { button.link type="button" data-act="auth-back" { (icon("arrow-left", 16)) "Назад" } }
                }
            }
        }
    }
}
