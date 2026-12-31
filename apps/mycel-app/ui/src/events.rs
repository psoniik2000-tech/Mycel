use super::*;

pub fn paint(part: &str) {
    let part = if part == "all" { "stage" } else { part };
    let view = read(|a| match part {
        "stage" if a.page != "main" => auth::view(a),
        "stage" => html! {
          div class=(if a.chat.is_some(){"app chat-open"}else{"app"}){
           nav.rail #rail {(inbox::nav(a))}
           section.panel #side {(side(a))}
           section.chat #thread {(chat::view(a))}
          }
        },
        "side" => side(a),
        "rail" => inbox::nav(a),
        "thread" => chat::view(a),
        "phone" => call::view(a),
        "dialog" => match a.modal.as_str() {
            "" => html! {},
            "voice" | "invite-call" => call::dialog(a),
            x if x.starts_with("media-") => media::dialog(a),
            x if x.starts_with("settings-") => settings::dialog(a),
            x if x.starts_with("chat-") => chat::dialog(a),
            _ => inbox::dialog(a),
        },
        "toast" => html! {
         @if !a.notice.s("message").is_empty(){
          button.r-notice data-act="notification" data-space=(a.notice.s("space")) data-chat=(a.notice.s("chat")) data-message=(a.notice.s("message")){
            b {(a.notice.s("title"))} " " (a.notice.s("body"))
          }
         }@else if !a.notice.s("text").is_empty(){div.r-notice {(a.notice.s("text"))}}
        },
        _ => html! {},
    });
    patch(part, &view.into_string());
}
fn side(a: &App) -> Markup {
    if a.tab == "settings" {
        settings::view(a)
    } else {
        inbox::view(a)
    }
}

pub async fn enter_main() -> Result {
    let status = invoke("status", json!({})).await?;
    let id = status.s("current").to_string();
    if id.is_empty() {
        return Err("Аккаунт закрыт".into());
    }
    update(|a| {
        a.status = status;
        a.page = "main".into();
        a.tab = "chats".into();
        a.space = id.clone();
        a.chat = None;
        a.me.clear();
        a.chats.clear();
        a.messages.clear();
        a.members.clear();
        a.calls.clear();
        a.media = Default::default();
        a.compose = Default::default();
        a.inbox = Default::default();
        a.settings = Default::default();
        a.epoch += 1;
        a.modal.clear();
        a.detail = Value::Null;
    });
    paint("dialog");
    paint("stage");
    queue("sync-attention", json!({}), 0);
    queue("settings-sync-look", json!({}), 0);
    if read(|a| a.android) && storage("notify_setup").as_deref() != Some("1") {
        queue("settings-notify-setup", json!({}), 0)
    }
    queue("settings-check-auto", json!({}), 1500);
    queue("auth-registered", json!({"space":id}), 10);
    refresh().await?;
    if read(|a| a.pending.s("space") == id) {
        queue("notification", update(|a| a.pending.take()), 0)
    }
    Ok(())
}

async fn members(space: &str) -> Result {
    if read(App::archive) {
        return Ok(());
    }
    let people = invoke("members", json!({})).await?;
    if update(|a| {
        if a.space != space || a.members == people.list() {
            return false;
        }
        a.members = people.list().to_vec();
        a.me = a
            .members
            .iter()
            .find(|m| m.b("me"))
            .map(|m| m.s("id").to_owned())
            .unwrap_or_default();
        true
    }) {
        paint("side");
        paint("thread")
    }
    Ok(())
}
pub async fn refresh() -> Result {
    let (space, chat, rev) = update(|a| {
        a.epoch += 1;
        (a.space.clone(), a.chat.clone(), a.epoch)
    });
    if space.is_empty() || read(|a| a.page != "main") {
        return Ok(());
    }
    let current = || read(|a| a.epoch == rev && a.space == space && a.page == "main");
    if read(|a| a.members.is_empty()) {
        if let Err(e) = members(&space).await {
            toast(&format!("Не удалось загрузить контакты. {e}"))
        }
    }
    if !current() {
        return Ok(());
    }
    let history = if let Some(id) = &chat {
        invoke("history", json!({"chat":id})).await?
    } else {
        Value::Null
    };
    if !current() {
        return Ok(());
    }
    if let Some(id) = &chat
        && read(|a| a.visible && a.focused && !a.archive())
    {
        let _ = invoke("mark_read", json!({"chat":id,"automatic":true})).await;
    }
    if !current() {
        return Ok(());
    }
    let rows = match invoke("chats", json!({})).await {
        Ok(rows) if rows[0].is_array() => rows,
        other => {
            if current() {
                update(|a| {
                    a.inbox.failure = other
                        .err()
                        .unwrap_or_else(|| "Неизвестный формат списка".into())
                });
                paint("side");
            }
            return Ok(());
        }
    };
    let calls = if read(|a| a.tab == "calls") {
        Some(invoke("calls_list", json!({})).await?)
    } else {
        None
    };
    if current() {
        update(|a| {
            a.inbox.loaded = true;
            a.inbox.failure.clear();
            a.inbox.skipped = rows[1].as_u64().unwrap_or_default();
            a.chats = rows[0].list().to_vec();
            a.messages = history.list().to_vec();
            if let Some(calls) = calls {
                a.calls = calls.list().to_vec()
            }
        });
        paint("side");
        paint("rail");
        paint("thread");
    }
    Ok(())
}
pub async fn open_chat(id: &str) -> Result {
    let (space, open) = read(|a| {
        (
            a.space.clone(),
            !id.is_empty()
                && !a.archive()
                && !a.chats.iter().any(|c| c.s("id") == id && c.b("readOnly")),
        )
    });
    if open {
        invoke("open_dm", json!({"peer":id})).await?;
    }
    if read(|a| a.space != space) {
        return Ok(());
    }
    close_modal();
    update(|a| {
        a.chat = Some(id.into());
        a.messages.clear();
        a.media = Default::default();
        a.compose = Default::default();
        a.tab = "chats".into();
        a.compose.text = storage(&format!("draft:{space}:{id}")).unwrap_or_default();
    });
    paint("stage");
    queue("sync-attention", json!({}), 0);
    refresh().await?;
    emit("bottom", json!({}));
    queue("chat-scheduled", json!({}), 0);
    Ok(())
}
fn reload() {
    if update(|a| !std::mem::replace(&mut a.reload, true)) {
        queue("reload", json!({}), 100)
    }
}
async fn attention() -> Result {
    let (visible, present, chat, android) = read(|a| {
        let on = a.visible && a.focused && a.page == "main";
        (
            a.visible,
            on && !a.idle,
            a.chat
                .as_ref()
                .filter(|_| on)
                .map(|id| format!("{}/{id}", a.space))
                .unwrap_or_default(),
            a.android,
        )
    });
    if !android {
        invoke("set_visible", json!({"v":visible})).await?;
    }
    invoke("set_present", json!({"v":present})).await?;
    invoke("set_open_chat", json!({"chat":chat})).await?;
    Ok(())
}
async fn handle(action: &str, d: &Value) -> Result {
    match action {
        "boot" | "attention" => {
            let resumed = update(|a| {
                let prev = a.visible && a.focused;
                a.visible = d.b("visible");
                a.focused = d.b("focused");
                a.android = d.b("android");
                a.windows = d.b("windows");
                a.idle = d.b("idle");
                !prev && a.visible && a.focused
            });
            if action == "boot" {
                queue("presence", json!({}), 5000);
                if d.b("windows") {
                    let _ = invoke(
                        "set_notification_sound",
                        json!({"enabled":storage("incomingSound").as_deref()!=Some("off")}),
                    )
                    .await;
                }
                return auth::handle("auth-start", d).await;
            }
            attention().await?;
            if resumed && read(|a| a.page == "main") {
                queue("settings-sync-look", json!({}), 0);
                reload();
                let _ = invoke("sync_now", json!({})).await;
            }
        }
        "sync-attention" => attention().await?,
        "presence" => {
            if let Some(id) = read(|a| (a.page == "main" && a.visible).then(|| a.space.clone())) {
                let _ = members(&id).await;
            }
            queue("presence", json!({}), 6500);
        }
        "message" | "changed" | "history-changed" => {
            reload();
            if action != "message" {
                queue("members", json!({}), 80)
            }
        }
        "members" => {
            if read(|a| a.page == "main") {
                members(&read(|a| a.space.clone())).await?
            }
        }
        "status" => {
            let changed = update(|a| {
                let mut changed = false;
                for status in d.list() {
                    if let Some(m) = a.messages.iter_mut().rev().find(|m| m["id"] == status[0])
                        && m["status"] != status[1]
                    {
                        m["status"] = status[1].clone();
                        changed = true
                    }
                }
                changed
            });
            if changed {
                paint("thread")
            }
        }
        "reload" => {
            update(|a| a.reload = false);
            refresh().await?
        }
        "back" | "close" => {
            let (modal, chat, tab) = read(|a| (a.modal.clone(), a.chat.is_some(), a.tab.clone()));
            if modal.starts_with("media-") {
                return media::handle("media-close", d).await;
            }
            if !modal.is_empty() {
                close_modal()
            } else if read(|a| a.phone.expanded()) {
                return call::handle("call-mini", d).await;
            } else if chat {
                update(|a| {
                    a.chat = None;
                    a.epoch += 1;
                    a.messages.clear()
                });
                paint("stage");
                attention().await?
            } else if tab != "chats" && read(|a| a.page == "main") {
                update(|a| a.tab = "chats".into());
                paint("stage")
            }
        }
        "notification" => {
            let id = d.s("space");
            if !read(|a| {
                a.status["spaces"]
                    .list()
                    .iter()
                    .any(|s| s.s("id") == id && !s.b("archiveOnly"))
            }) {
                return Ok(());
            }
            update(|a| a.notice = Value::Null);
            paint("toast");
            if read(|a| a.space != id || a.page != "main") {
                update(|a| a.pending = d.clone());
                return auth::handle("auth-enter", &json!({"id":id})).await;
            }
            open_chat(d.s("chat")).await?;
            emit("jump", json!({"id":d.s("message")}));
        }
        "toast" | "message-alert" => {
            if action == "message-alert" && !read(|a| a.visible && a.page == "main") {
                return Ok(());
            }
            update(|a| a.notice = d.clone());
            paint("toast");
            queue("clear-toast", d.clone(), 5000);
        }
        "dismiss-alert" | "clear-toast" => {
            if read(|a| a.notice == *d || a.notice["message"] == d[1] && d.is_array()) {
                update(|a| a.notice = Value::Null);
                paint("toast")
            }
        }
        "call" => {
            reload();
            return call::handle("call", d).await;
        }
        "typing" | "scheduled-changed" => return chat::handle(action, d).await,
        "update-progress" => return settings::handle("settings-progress", d).await,
        _ if action.starts_with("auth-") => return auth::handle(action, d).await,
        _ if action.starts_with("settings-") => return settings::handle(action, d).await,
        _ if action.starts_with("media-") => return media::handle(action, d).await,
        _ if action.starts_with("call-") || action.starts_with("voice-") => {
            return call::handle(action, d).await;
        }
        _ if action.starts_with("chat-") => return chat::handle(action, d).await,
        _ => return inbox::handle(action, d).await,
    }
    Ok(())
}
#[wasm_bindgen]
pub async fn dispatch(action: String, data: String) {
    let v = serde_json::from_str(&data).unwrap_or_default();
    if let Err(e) = handle(&action, &v).await {
        toast(&e)
    }
}
