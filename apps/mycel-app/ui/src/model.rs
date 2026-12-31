use super::*;

pub const PERSONAL: &str = "Личные чаты";
pub const DEFAULT_SERVER: &str = "http://5.130.50.199:3340";
pub const DEFAULT_MAILBOX: &str = "https://mycel-box.psoniik2000.workers.dev";
pub const DEFAULT_RELAYS: [&str; 2] = [
    "https://euc1-1.staging-relay.n0.iroh.link",
    "https://use1-1.staging-relay.n0.iroh.link",
];

pub fn server() -> String {
    storage("server")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER.into())
}

pub fn scoped(key: &str, space: &str) -> String {
    if space.is_empty() {
        key.into()
    } else {
        format!("{key}:{space}")
    }
}

pub fn pref(key: &str, space: &str) -> Option<String> {
    storage(&scoped(key, space)).or_else(|| storage(key))
}

pub fn simple() -> bool {
    storage("mode").as_deref() != Some("spaces")
}

pub fn urls(server: &str) -> Vec<&str> {
    server
        .split_whitespace()
        .map(|s| s.split('#').next().unwrap_or_default())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn unlock_args(id: Option<&str>, name: &str, password: Option<&str>, remember: bool) -> Value {
    let space = id.unwrap_or_default();
    let mut relays: Vec<String> = pref("relays", space)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| DEFAULT_RELAYS.map(String::from).to_vec());
    let mailbox = storage("mailbox").unwrap_or_else(|| DEFAULT_MAILBOX.into());
    let mut boxes: Vec<_> = mailbox.split_whitespace().collect();
    let srv = server();
    for url in urls(&srv) {
        if !relays.iter().any(|r| r == url) {
            relays.push(url.into());
        }
        if !boxes.contains(&url) {
            boxes.push(url);
        }
    }
    let anchor = pref("anchor", space).filter(|s| !simple() && !s.is_empty());
    json!({"id":id, "name":name, "password":password, "remember":remember,
           "anchor":anchor, "n0":pref("n0",space).as_deref()!=Some("0"),
           "relays":relays, "mailbox":boxes.join(" ")})
}

#[derive(Default)]
pub struct App {
    pub status: Value,
    pub space: String,
    pub me: String,
    pub page: String, // "main" or an auth page
    pub tab: String,
    pub chat: Option<String>,
    pub members: Vec<Value>,
    pub chats: Vec<Value>,
    pub messages: Vec<Value>,
    pub calls: Vec<Value>,
    pub android: bool,
    pub windows: bool,
    pub visible: bool,
    pub focused: bool,
    pub idle: bool,
    pub epoch: u64,
    pub reload: bool,
    pub pending: Value,
    pub notice: Value,
    pub modal: String,
    pub detail: Value,
    pub auth: auth::Auth,
    pub settings: settings::Settings,
    pub media: media::Media,
    pub phone: call::Phone,
    pub inbox: inbox::Inbox,
    pub compose: chat::Compose,
}

impl App {
    pub fn account(&self) -> &Value {
        self.status["spaces"]
            .list()
            .iter()
            .find(|s| s.s("id") == self.space)
            .unwrap_or(&Value::Null)
    }
    pub fn archive(&self) -> bool {
        self.account().b("archiveOnly")
    }
    pub fn readonly(&self) -> bool {
        self.archive()
            || self.chat.as_ref().is_some_and(|id| {
                self.chats
                    .iter()
                    .any(|row| row.s("id") == id && row.b("readOnly"))
            })
    }
    pub fn member(&self, id: &str) -> &Value {
        self.members
            .iter()
            .find(|m| m.s("id") == id)
            .unwrap_or(&Value::Null)
    }
    pub fn message(&self, id: &str) -> &Value {
        self.messages
            .iter()
            .find(|m| m.s("id") == id)
            .unwrap_or(&Value::Null)
    }
    pub fn name(&self, id: &str) -> String {
        if id.is_empty() {
            return self.account().s("name").to_owned();
        }
        self.member(id)["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.chats
                    .iter()
                    .find(|c| c.s("id") == id)?
                    .get("name")?
                    .as_str()
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("Участник {id}"))
    }
}

thread_local! { static STATE: RefCell<App> = RefCell::default(); }
pub fn read<T>(f: impl FnOnce(&App) -> T) -> T {
    STATE.with_borrow(f)
}
pub fn update<T>(f: impl FnOnce(&mut App) -> T) -> T {
    STATE.with_borrow_mut(f)
}

pub fn toast(text: &str) {
    queue("toast", json!({"text": text}), 0);
}

pub async fn confirm(text: &str) -> bool {
    invoke("$confirm", json!({"text":text})).await == Ok(Value::Bool(true))
}

pub fn show_modal(kind: &str, detail: Value) {
    update(|a| {
        a.modal = kind.into();
        a.detail = detail;
    });
    paint("dialog");
}
pub fn close_modal() {
    show_modal("", Value::Null);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_are_not_relay_urls() {
        assert_eq!(
            urls("http://a:111#abcd https://b "),
            ["http://a:111", "https://b"]
        );
    }
}
