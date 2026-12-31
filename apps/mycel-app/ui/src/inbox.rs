use super::*;
#[derive(Default)]
pub struct Inbox {
    pub skipped: u64,
    pub failure: String,
    pub loaded: bool,
    query: String,
    hits: Value,
    folder: String,
}
pub fn avatar(a: &App, id: &str) -> Markup {
    let m = a.member(id);
    let name = a.name(id);
    let color = m["color"]
        .as_u64()
        .map(|n| [210, 0, 25, 45, 130, 175, 265, 320][n as usize % 8])
        .unwrap_or_else(|| u16::from_str_radix(id.get(..4).unwrap_or(""), 16).unwrap_or(210) % 360);
    let letters = name
        .split_whitespace()
        .take(2)
        .filter_map(|s| s.chars().next())
        .collect::<String>()
        .to_uppercase();
    html! {div.avatar style=(format!("background:hsl({color} 48% 48%);color:white")){
     @if id.is_empty(){(icon("users",22))}@else if m.s("avatar").is_empty(){(letters)}@else{(m.s("avatar"))}
     @if m.b("online")&&!m.b("hidden")&&!m.b("me"){i.online-r {}}
    }}
}
pub fn seen(m: &Value) -> String {
    if m.b("hidden") || m.is_null() {
        return String::new();
    }
    if m.b("online") {
        return "в сети".into();
    }
    let t = m.n("seen");
    if t == 0 {
        return "не в сети".into();
    }
    match time().saturating_sub(t) / 60000 {
        0 => "был(а) только что".into(),
        n @ 1..=59 => format!("был(а) {n} мин назад"),
        n @ 60..=1439 => format!("был(а) {} ч назад", n / 60),
        _ => format!("был(а) {}", emit("date", json!({"ts":t}))),
    }
}
const TABS: [(&str, &str, &str); 5] = [
    ("chats", "Чаты", "message-circle"),
    ("people", "Контакты", "users"),
    ("groups", "Группы", "messages-square"),
    ("calls", "Звонки", "phone"),
    ("settings", "Настройки", "settings"),
];
pub fn nav(a: &App) -> Markup {
    let count: u64 = a
        .chats
        .iter()
        .filter(|c| !c.b("archived"))
        .map(|c| c.n("unread"))
        .sum();
    html! {img.rail-logo src="/app-icon.svg" alt="Mycel";
    @for (id,title,glyph) in TABS{
     button.nav.active[a.tab==id] data-act="tab" data-id=(id){(icon(glyph,22))(title) @if id=="chats"&&count>0{span.badge{(count)}}}
    }}
}
fn folders(a: &App) -> Vec<Value> {
    storage(&scoped("folders", &a.space))
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}
fn preview(m: &Value) -> &str {
    if !m.s("text").is_empty() {
        return m.s("text");
    }
    if !m["call"].is_null() {
        return "Звонок";
    }
    match m["media"].s("kind") {
        "voice" => "Голосовое сообщение",
        "photo" => "Фото",
        "video" => "Видео",
        "file" => "Файл",
        "videonote" => "Видеосообщение",
        _ => "",
    }
}
pub fn view(a: &App) -> Markup {
    let q = a.inbox.query.to_lowercase();
    let folder = &a.inbox.folder;
    let list = folders(a);
    let mut rows: Vec<_> = a
        .chats
        .iter()
        .filter(|c| {
            let id = c.s("id");
            if id.is_empty() && a.account().s("name") == PERSONAL {
                return false;
            }
            if !q.is_empty() {
                return a.name(id).to_lowercase().contains(&q);
            }
            match folder.as_str() {
                "" => !c.b("archived"),
                "archive" => c.b("archived"),
                "unread" => c.n("unread") > 0,
                _ => list
                    .iter()
                    .any(|f| f["id"] == *folder && f["chats"].list().contains(&c["id"])),
            }
        })
        .collect();
    rows.sort_by_key(|r| {
        (
            r["pin"].as_u64().unwrap_or(u64::MAX),
            std::cmp::Reverse(r["last"].n("ts")),
        )
    });
    html! {
       header.bar{
        b.grow {(TABS.iter().find(|t|t.0==a.tab).map(|t|t.1).unwrap_or("Mycel"))}
        @if a.tab=="chats"{(button("folders","","folder","Папки и архив"))}
        @if !a.archive(){(button(if a.tab=="groups"{"group"}else{"contact"},"","plus","Добавить"))}
        (button("auth-accounts","","circle-user","Аккаунты"))
       }
       @if a.tab=="chats"{
        div.r-search{input #search placeholder="Поиск по чатам и сообщениям" type="search" data-input="search" value=(a.inbox.query);}
        @if !folder.is_empty(){button data-act="folder" data-id=""{"Все чаты · " @if folder=="archive"{"Архив"}@else if folder=="unread"{"Непрочитанные"}@else if let Some(f)=list.iter().find(|f|f["id"]==*folder){(f.s("name"))} " ×"}}
       }
       @if !a.inbox.failure.is_empty(){
      button.pad data-act="reload"{"Не удалось загрузить переписки. " (a.inbox.failure) " · Повторить"}
    } @else if a.inbox.skipped>0{
      div.pad.small role="status"{"Не удалось прочитать часть записей (" (a.inbox.skipped) "). Они сохранены в базе."}
    }
    div.scroll{
        @match a.tab.as_str(){
         "people"=>@for m in a.members.iter().filter(|m|!m.b("me")&&!m.b("removed")){
           button.row.chat-row data-act="profile" data-id=(m.s("id")){(avatar(a,m.s("id"))) div.grow{b{(a.name(m.s("id")))} div.muted.small{(seen(m))}}}
         },
         "groups"=>{ @for s in a.status["spaces"].list(){
           button.row.chat-row data-act="account" data-id=(s.s("id")){(icon("users",20))(s.s("name"))}
         } },
         "calls"=>{ @if a.calls.is_empty(){p.pad.muted{"Звонков пока нет"}}
           @for c in &a.calls{
            div.row{(avatar(a,c.s("chat"))) button.grow data-act="open" data-id=(c.s("chat")){
             b{(a.name(c.s("chat")))} div.muted.small{@if c.b("missed"){"Пропущенный"}@else if c.b("mine"){"Исходящий"}@else{"Входящий"} " · " (emit("date",json!({"ts":c.n("ts")})))}
            }
            @if !a.archive(){button.icon data-act="call-start" data-chat=(c.s("chat")) data-video=(c.b("video")){(icon(if c.b("video"){"video"}else{"phone"},19))}}
            }
           }
         },
         _=>{
          @if rows.is_empty(){p.pad.muted{@if !a.inbox.failure.is_empty(){}@else if !a.inbox.loaded{"Загрузка чатов…"}@else if a.inbox.skipped>0{"Нет доступных чатов"}@else if q.is_empty(){"Здесь пока нет чатов"}@else{"Нет совпадений"}}}
          @for c in rows{
            @let id=c.s("id");@let m=&c["last"];
            div.row.chat-row.active[a.chat.as_deref()==Some(id)] data-act="open" data-context="row-menu" data-id=(id) {
             (avatar(a,id))
             div.grow {
              div.row-top{b.ellipsis{(a.name(id))} @if !c["pin"].is_null(){(icon("pin",13))} @if c.b("muted"){(icon("bell-off",14))} @if !m.is_null(){span.muted.small{(emit(if time().saturating_sub(m.n("ts"))>86400000{"date"}else{"time"},json!({"ts":m.n("ts")})))}}}
              div.row-bottom{span.muted.ellipsis{(preview(m))} @if c.n("unread")>0{span.badge{(c.n("unread"))}}}
             }
             (button("row-menu",id,"ellipsis","Меню чата"))
            }
          }
          @for h in a.inbox.hits.list(){
            button.row.chat-row data-act="open" data-id=(h.s("chat")) data-msg=(h.s("id")){div.grow{b{(a.name(h.s("chat")))} div.ellipsis{(h.s("text"))}}}
          }
         }
        }
       }
       }
}
pub fn dialog(a: &App) -> Markup {
    let d = &a.detail;
    let id = d.s("id");
    let m = a.member(id);
    html! {div.modal{div.card.r-form{
     (button("close","","x","Закрыть"))
     @match a.modal.as_str(){
      "row-menu"=>{
       h3{(a.name(id))}
       @for (cmd,on,label) in [("set_pinned",d["pin"].is_null(),if d["pin"].is_null(){"Закрепить"}else{"Открепить"}),("set_muted",!d.b("muted"),if d.b("muted"){"Включить уведомления"}else{"Без уведомлений"}),("set_archived",!d.b("archived"),if d.b("archived"){"Из архива"}else{"В архив"}),("mark_read",true,"Отметить прочитанным")]{
        button data-act="row-action" data-id=(id) data-cmd=(cmd) data-on=(on){(label)}
       }
       button data-act="folder-edit" data-chat=(id){"Добавить в папку"}
       button.del data-act="row-delete" data-id=(id){"Удалить чат"}
      },
      "folders"|"folder-edit"=>{
       h3{"Папки"}
       @if a.modal=="folders"{button data-act="folder" data-id=""{"Все чаты"}button data-act="folder" data-id="archive"{"Архив"}button data-act="folder" data-id="unread"{"Непрочитанные"}}
       @for f in folders(a){
         div.row{button.grow data-act=(if a.modal=="folders"{"folder"}else{"folder-toggle"}) data-id=(f.s("id")){(f.s("name")) @if f["chats"].list().contains(&d["chat"]){" ✓"}}(button("folder-delete",f.s("id"),"trash-2","Удалить папку"))}
       }
       form data-submit="folder-create"{input name="name" required placeholder="Новая папка";button{"Создать"}}
      },
      "profile"=>{
       (avatar(a,id)) h3{(a.name(id))} small{(seen(m))}
       button.primary data-act="open" data-id=(id){"Написать"}
       button data-act="call-start" data-chat=(id){"Позвонить"}
       button data-act="safety" data-id=(id){"Код безопасности"}
       @if a.member(&a.me).b("owner"){button data-act="admin" data-id=(id) {@if m.b("admin"){"Снять администратора"}@else{"Назначить администратором"}}}
      },
      "group"|"contact"|"members"=>{
       @if a.modal=="group"{
        form data-submit="group-create"{input name="name" required placeholder="Название группы";
          @for p in a.members.iter().filter(|p|!p.b("me")&&!p.b("removed")){label{input type="checkbox" name=(p.s("id")); (a.name(p.s("id")))}}
          button.primary{"Создать группу"}
        }
       }@else if a.modal=="members"{
        @for p in &a.members{button data-act="profile" data-id=(p.s("id")){(a.name(p.s("id")))}}
       }@else{
        form data-submit="dir-search"{input required name="q" placeholder="@имя";button{"Найти контакт"}}
        @for p in d["results"].list(){button data-act="dir-add" data-id=(p[0].as_str().unwrap_or_default()){(p[0].as_str().unwrap_or_default())}}
        button data-act="group"{"Создать группу"}
       }
       button data-act="invite"{"Пригласить по ссылке"}
       form data-submit="join-link"{input name="link" required placeholder="mycel://…";button{"Присоединиться"}}
       @if a.android{button data-act="scan"{"Сканировать QR"}}
      },
      "code"=>{
       @if d.s("svg").starts_with("<svg") {div.qr{(Markup::from_already_escaped(d.s("svg").to_owned()))}}
       textarea readonly {(d.s("link"))}
       button data-act="copy-code"{"Скопировать"}
       @if d.b("safety")&&a.android{button data-act="verify"{"Сверить QR"}}
      },
      _=>{}
     }
    }}}
}
pub async fn handle(action: &str, d: &Value) -> Result {
    let id = d.s("id");
    match action {
        "tab" => {
            update(|a| {
                a.tab = id.into();
                a.inbox.query.clear();
                a.inbox.hits = Value::Null
            });
            paint("stage");
            if id == "calls" {
                refresh().await?;
            }
            if id == "settings" {
                settings::handle("settings-open", &json!({"id":""})).await?
            }
        }
        "open" => {
            open_chat(id).await?;
            if !d.s("msg").is_empty() {
                emit("jump", json!({"id":d.s("msg")}));
            }
        }
        "account" => {
            if read(|a| a.space == id) {
                if read(|a| a.account().s("name") != PERSONAL) {
                    open_chat("").await?
                } else {
                    update(|a| a.tab = "chats".into());
                    paint("stage")
                }
            } else {
                auth::handle("auth-enter", d).await?
            }
        }
        "search" => {
            update(|a| {
                a.inbox.query = d.s("value").into();
                a.inbox.hits = Value::Null
            });
            paint("side");
            queue("search-results", d.clone(), 300)
        }
        "search-results" => {
            let q = d.s("value");
            if !q.trim().is_empty() && read(|a| a.inbox.query == q) {
                let h = invoke("search_all", json!({"q":q})).await?;
                if read(|a| a.inbox.query == q) {
                    update(|a| a.inbox.hits = h);
                    paint("side")
                }
            }
        }
        "row-menu" => show_modal(
            action,
            read(|a| {
                a.chats
                    .iter()
                    .find(|c| c.s("id") == id)
                    .cloned()
                    .unwrap_or_default()
            }),
        ),
        "row-action" => {
            invoke(d.s("cmd"), json!({"chat":id,"on":d.s("on")=="true"})).await?;
            close_modal();
            refresh().await?
        }
        "row-delete" => {
            if confirm("Удалить историю чата на этом устройстве?").await
            {
                invoke("delete_chat", json!({"chat":id,"contact":false})).await?;
                close_modal();
                update(|a| {
                    if a.chat.as_deref() == Some(id) {
                        a.chat = None
                    }
                });
                paint("stage");
                refresh().await?
            }
        }
        "profile" if id.is_empty() => show_modal("members", d.clone()),
        "profile" | "contact" | "group" | "folders" | "folder-edit" => {
            show_modal(action, d.clone())
        }
        "folder" => {
            update(|a| a.inbox.folder = id.into());
            close_modal();
            paint("side")
        }
        "folder-create" | "folder-toggle" | "folder-delete" => {
            let mut fs = read(folders);
            let chat = read(|a| a.detail["chat"].clone());
            if action == "folder-create" {
                let chats: Vec<_> = chat.as_str().into_iter().collect();
                fs.push(json!({"name":d.s("name"),"id":time().to_string(),"chats":chats}))
            } else if action == "folder-delete" {
                if !confirm("Удалить папку? Чаты сохранятся.").await {
                    return Ok(());
                }
                fs.retain(|f| f.s("id") != id)
            } else if let Some(f) = fs.iter_mut().find(|f| f.s("id") == id)
                && let Some(xs) = f["chats"].as_array_mut()
            {
                if xs.contains(&chat) {
                    xs.retain(|x| *x != chat)
                } else {
                    xs.push(chat)
                }
            }
            save(
                &scoped("folders", &read(|a| a.space.clone())),
                Some(&json!(fs).to_string()),
            );
            paint("dialog");
            paint("side")
        }
        "dir-search" => {
            let results = invoke(
                "dir_search",
                json!({"server":server(),"prefix":d.s("q").trim().trim_start_matches('@')}),
            )
            .await?;
            show_modal("contact", json!({"results":results}))
        }
        "dir-add" => {
            let peer = invoke("dir_add", json!({"server":server(),"username":id})).await?;
            open_chat(peer.as_str().ok_or("Контакт не найден")?).await?
        }
        "group-create" => {
            let ids = read(|a| {
                a.members
                    .iter()
                    .filter(|m| d.b(m.s("id")))
                    .map(|m| m["id"].clone())
                    .collect::<Vec<_>>()
            });
            let group = invoke("create_group", json!({"name":d.s("name"),"members":ids})).await?;
            close_modal();
            auth::handle("auth-enter", &json!({"id":group})).await?;
        }
        "join-link" | "scan" => {
            let link = if action == "scan" {
                invoke("$scan", json!({})).await?
            } else {
                d["link"].clone()
            };
            close_modal();
            auth::handle("auth-link", &json!({"link":link})).await?
        }
        "invite" | "safety" => {
            let mut code = invoke(
                if action == "safety" {
                    "safety_code"
                } else if read(|a| a.modal == "members") {
                    "invite"
                } else {
                    "contact_invite"
                },
                json!({"id":id}),
            )
            .await?;
            code["safety"] = json!(action == "safety");
            show_modal("code", code)
        }
        "copy-code" => {
            invoke("$copy", json!({"text":read(|a|a.detail["link"].clone())})).await?;
            toast("Скопировано")
        }
        "verify" => {
            let scan = invoke("$scan", json!({})).await?;
            toast(if read(|a| a.detail["link"] == scan) {
                "Коды совпадают"
            } else {
                "Коды не совпадают"
            })
        }
        "admin" => {
            invoke(
                "set_admin",
                json!({"id":id,"on":read(|a|!a.member(id).b("admin"))}),
            )
            .await?;
            close_modal();
            queue("members", json!({}), 0)
        }
        _ => {}
    }
    Ok(())
}
