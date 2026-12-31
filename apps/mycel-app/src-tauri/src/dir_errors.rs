use mycel_core::dir;

/// Readable Russian text for directory errors.
pub(crate) fn dir_err(e: anyhow::Error) -> String {
    let t = format!("{e:#}");
    if t.contains(dir::DIR_TAKEN) {
        "Это имя пользователя уже занято".into()
    } else if t.contains(dir::DIR_RELEASED) {
        "Администратор освободил это имя. Выберите другое имя пользователя".into()
    } else if t.contains("wrong username or account password") {
        "Неверное имя или пароль, либо вход по паролю ещё не включён для этого аккаунта".into()
    } else if t.contains("account signing key unavailable on this device") {
        "Настроить восстановление можно на устройстве, на котором создан аккаунт".into()
    } else if t.contains("no text archive for this phrase") {
        "На этом сервере нет аккаунта, для которого включено восстановление по этой фразе".into()
    } else if t.contains(mycel_core::backup::BAD_PHRASE) {
        "Проверьте все 24 слова и их порядок".into()
    } else if t.contains("account password is already set") {
        "Вход по паролю уже включён".into()
    } else if t.contains("password belongs to a different account") {
        "Укажите имя и пароль текущего аккаунта".into()
    } else if t.contains("contact mailbox unavailable") {
        "Сервер не принял приглашение. Попробуйте добавить контакт ещё раз".into()
    } else if t.contains("offline contact key unavailable") {
        "В каталоге нет доступного ключа для офлайн-приглашения. Собеседнику нужно один раз открыть обновлённый Mycel с общим сервером".into()
    } else if t.contains("main server unreachable") || t.contains("not a Mycel main server") {
        format!("Сервер имён недоступен ({t})")
    } else if t.contains(dir::DIR_DENIED) {
        "Сервер закрытый: попросите владельца добавить вас".into()
    } else if t.contains(dir::DIR_BUSY) {
        "Слишком много запросов, попробуйте через минуту".into()
    } else if t.contains("no such username") {
        "Нет такого имени пользователя".into()
    } else if t.starts_with(mycel_core::JOIN_UNREACHABLE) {
        "Не удалось связаться с устройством пользователя. Попросите его открыть Mycel и повторите попытку".into()
    } else if t.starts_with(mycel_core::JOIN_USED) {
        "Контактная ссылка устарела. Попросите пользователя заново открыть Mycel и повторите попытку".into()
    } else if t.starts_with("username:") {
        "Имя пользователя: 5–32 знака, латиница, цифры и _".into()
    } else {
        t
    }
}
