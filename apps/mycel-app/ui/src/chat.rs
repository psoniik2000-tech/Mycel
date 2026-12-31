use super::*;
#[derive(Default)]
pub struct Compose {
    pub text: String,
    last_typing: u64,
    reply: String,
    edit: String,
    busy: bool,
    typing: Value,
    scheduled: Value,
    limit: usize,
    mentions: Vec<String>,
}
fn text(m: &Value) -> Markup {
    html! {@for word in m.s("text").split_inclusive(char::is_whitespace){
      @if word.starts_with("https://")||word.starts_with("http://"){button.link data-act="chat-url" data-url=(word.trim_end()){(word.trim_end())}(&word[word.trim_end().len()..])}
      @else if word.starts_with("mycel://join/")||word.starts_with("mycel://contact/"){button.link data-act="auth-link" data-link=(word.trim_end()){(word)}}
      @else{(word)}
    }}
}
fn message(a: &App, items: &[&Value]) -> Markup {
    let m = items[0];
    let id = m.s("id");
    let c = &m["call"];
    let poll = &m["poll"];
    if m.b("service") {
        return html! {div.day{span{(m.s("text"))}}};
    }
    html! {
    div.msg.tail.mine[m.b("mine")] id=(format!("m-{id}")) data-msg=(id) data-context="chat-menu" data-id=(id){
     div.bubble{
      @if !m.b("mine")&&a.chat.as_deref()==Some(""){b.small{(a.name(m.s("author")))}}
      @if !m.s("fwd").is_empty(){div.small.muted{"Переслано от " (m.s("fwd"))}}
      @if !m["reply"].is_null(){button.r-reply data-act="chat-jump" data-id=(m["reply"].s("id")){(m["reply"].s("text"))}}
      @if !c.is_null(){
       div.r-call-line{(icon(if c.b("video"){"video"}else{"phone"},19))
        @if c.b("active"){"Идёт звонок"}@else if c.b("missed"){"Пропущенный вызов"}@else{"Звонок " (clock(c.n("duration_ms")))}
        @if !a.readonly(){
         @if c.b("active"){button.primary data-act="call-accept" data-id=(c.s("id")) data-chat=(c.s("chat")) data-video=(c.b("video")){"Войти"}}
         @else{button.link data-act="call-start" data-chat=(c.s("chat")) data-video=(c.b("video")){"Перезвонить"}}
        }
       }
      }@else{
       @if items.len()>1{(media::album(a,items))}@else if !m["media"].is_null(){(media::view(a,m))}
       @if !m.s("text").is_empty(){div.r-text.sticker-r[!m.s("sticker").is_empty()]{(text(m))}}
       @if !m["link"].is_null(){button.r-reply data-act="chat-url" data-url=(m["link"].s("url")){b{(m["link"].s("title"))} (m["link"].s("desc"))}}
       @if !poll.is_null(){
         form.r-poll data-submit="chat-vote" data-id=(id){
          @for (i,opt) in poll["options"].list().iter().enumerate(){
           label{input type=(if poll.b("multi"){"checkbox"}else{"radio"}) name=(if poll.b("multi"){i.to_string()}else{"choice".into()}) value=(i) disabled[poll.b("closed")||a.readonly()] checked[poll["mine"].list().contains(&json!(i))];(opt.as_str().unwrap_or_default())" · "(poll["counts"][i].as_u64().unwrap_or_default())}
          }
          @if !poll.b("closed")&&!a.readonly(){button{"Голосовать"} @if m.b("mine"){button type="button" data-act="chat-poll-close" data-id=(id){"Завершить"}}}
         }
       }
       @for r in m["reactions"].list(){button.r-reaction data-act="chat-react" data-id=(id) data-emoji=(r[0].as_str().unwrap_or_default()){(r[0].as_str().unwrap_or_default()) " "(r[1].list().len())}}
      }
      div.meta{
       @if m.b("pinned"){(icon("pin",13))} @if m.b("edited"){"изм. "}
       @if m.n("ttl")>0{(icon("timer",13))}
       (emit("time",json!({"ts":m.n("ts")})))
       @if m.b("mine")&&c.is_null(){
        @if m.n("status")==0&&time().saturating_sub(m.n("ts"))>120000{button.link data-act="chat-sync"{"Повторить"}}
        @else{(icon(match m.n("status"){0=>"clock",1=>"check",_=>"check-check"},15))}
       }
       button.r-more title="Действия" data-act="chat-menu" data-id=(id){(icon("ellipsis",14))}
      }
     }
    }
    }
}
pub fn view(a: &App) -> Markup {
    let Some(id) = a.chat.as_deref() else {
        return html! {div.r-empty{img src="/app-icon.svg" alt="" width="62";h2{"Mycel"}p.muted{"Выберите чат, чтобы начать общение"}}};
    };
    let p = &a.compose;
    let start = a.messages.len().saturating_sub(p.limit.max(120));
    html! {
     header.bar{
       (button("back","","arrow-left","Назад"))
       (inbox::avatar(a,id))
       div.grow data-act="profile" data-id=(id){b.ellipsis{(a.name(id))} div.small.muted #presence{
         @if !p.typing.is_null(){@if p.typing.b("voice"){"записывает голосовое…"}@else{"печатает…"}}
         @else if id.is_empty(){(a.members.len()) " участников"}@else{(inbox::seen(a.member(id)))}
       }}
       @if !a.readonly(){
         @for (video,glyph,label) in [(false,"phone","Позвонить"),(true,"video","Видеозвонок")]{
           button.icon data-act="call-start" data-chat=(id) data-video=(video) title=(label) aria-label=(label){(icon(glyph,20))}
         }
         (button("chat-tools","","ellipsis-vertical","Настройки чата"))
       }
     }
     @if let Some(m)=a.messages.iter().rev().find(|m|m.b("pinned")){button.r-reply data-act="chat-jump" data-id=(m.s("id")){"Закреплено · " (m.s("text"))}}
     div.msgs-wrap{
      div.msgs #messages{
       @if start>0{button data-act="chat-more"{"Показать предыдущие сообщения"}}
       @if a.messages.is_empty(){p.empty{"Здесь пока нет сообщений"}}
       @for items in media::albums(&a.messages[start..]){(message(a,&items))}
      }
     }
     @if !a.readonly(){
      @if !p.reply.is_empty()||!p.edit.is_empty(){div.replybar{div.ellipsis.grow{@if !p.edit.is_empty(){"Редактирование"}@else{"Ответ · " (a.message(&p.reply).s("text"))}}(button("chat-cancel","","x","Отменить"))}}
      form.composer #composer data-submit="chat-send"{
       (media::composer(a))
       (button("chat-emoji","","smile","Эмодзи и стикеры"))
       textarea id="draft" name="text" rows="1" data-input="chat-draft" placeholder="Сообщение" {(p.text)}
       button.send.icon #send type="submit" title="Отправить" {(icon("send-horizontal",22))}
      }
     }@else{div.pad.muted{"Только для чтения"}}
    }
}
pub fn dialog(a: &App) -> Markup {
    let d = &a.detail;
    let id = d.s("id");
    let m = a.message(id);
    html! {div.modal{div.card.r-form{
    (button("close","","x","Закрыть"))
    @match a.modal.as_str(){
    "chat-menu"=>{
      @if !a.readonly(){
       div.r-reactions{@for emoji in ["👍","❤️","😂","🔥","😢","👏"]{button data-act="chat-react" data-emoji=(emoji) data-id=(id){(emoji)}}}
       button data-act="chat-reply" data-id=(id){"Ответить"}
       @if m.b("mine")&&!m.s("text").is_empty(){button data-act="chat-edit" data-id=(id){"Изменить"}}
       button data-act="chat-pin" data-id=(id){@if m.b("pinned"){"Открепить"}@else{"Закрепить"}}
       button data-act="chat-forward" data-id=(id){"Переслать"}
      }
      button data-act="chat-copy" data-id=(id){"Скопировать"}
      button.del data-act="chat-delete" data-id=(id){"Удалить у меня"}
      @if m.b("mine")&&!a.readonly(){button.del data-act="chat-delete-all" data-id=(id){"Удалить у всех"}}
    },
    "chat-forward"=>{@for c in a.chats.iter().filter(|c|!c.b("readOnly")){button data-act="chat-forward-to" data-id=(id) data-to=(c.s("id")){(a.name(c.s("id")))}} },
    "chat-tools"=>{
     button data-act="chat-poll"{"Создать опрос"}
     button data-act="chat-mentions"{"Упомянуть участника"}
     form data-submit="chat-timer"{label{"Автоудаление" select name="secs"{@for (s,label) in [(0,"Выкл."),(60,"1 минута"),(3600,"1 час"),(86400,"1 день"),(604800,"7 дней"),(2592000,"30 дней")]{option value=(s) selected[d.n("ttl")==s]{(label)}}}}button{"Применить"}}
     form data-submit="chat-schedule"{label{"Отложить текущий текст" input name="at" type="datetime-local" required;}button{"Запланировать"}}
     @for l in a.compose.scheduled.list(){div{(l.s("text"))" "(emit("date",json!({"ts":l.n("at")}))) " "(emit("time",json!({"ts":l.n("at")}))) button data-act="chat-now" data-id=(l.n("id")){"Сейчас"}button data-act="chat-unschedule" data-id=(l.n("id")){"Отменить"}}}
    },
    "chat-mentions"=>{@for p in a.members.iter().filter(|p|!p.b("me")){button data-act="chat-mention" data-id=(p.s("id")){(p.s("name"))}}},
    "chat-poll"=>{form data-submit="chat-create-poll"{input name="question" required placeholder="Вопрос";textarea name="options" required rows="5" placeholder="Каждый вариант с новой строки"{}label{input type="checkbox" name="multi";"Несколько ответов"}label{input type="checkbox" name="anonymous";"Анонимно"}button.primary{"Создать опрос"}}},
    "chat-emoji"=>{
      button data-act="chat-emoji" data-stickers=(if d.b("stickers"){"no"}else{"yes"}){@if d.b("stickers"){"Эмодзи"}@else{"Стикеры"}}
      @for group in d["list"].list(){b{(group[0].as_str().unwrap_or_default())} div.r-reactions{
        @for e in group[1].as_str().unwrap_or_default().split_whitespace(){button data-act=(if d.b("stickers"){"chat-sticker"}else{"chat-insert"}) data-emoji=(e){(e)}}
      }}
    },
    _=>{}
    }
    }}}
}
fn key(a: &App) -> String {
    format!(
        "draft:{}:{}",
        a.space,
        a.chat.as_deref().unwrap_or_default()
    )
}
fn draft(text: String) {
    update(|a| {
        if a.compose.edit.is_empty() {
            save(&key(a), (!text.is_empty()).then_some(text.as_str()))
        }
        a.compose.text = text.clone()
    });
    emit("draft", json!({"text":text}));
}
async fn send(action: &str, d: &Value, chat: &str) -> Result {
    let (space, mut args, edit) = read(|a| {
        let p = &a.compose;
        (
            a.space.clone(),
            json!({"chat":chat,"text":p.text.trim(),"mentions":p.mentions,"replyTo":(!p.reply.is_empty()).then_some(&p.reply),"preview":storage("link_preview").as_deref()!=Some("0")}),
            p.edit.clone(),
        )
    });
    let sticker = action == "chat-sticker";
    if sticker {
        args["text"] = d["emoji"].clone();
        args["sticker"] = json!(format!(
            "f3d/{}",
            d.s("emoji")
                .chars()
                .filter(|c| *c != '\u{fe0f}')
                .map(|c| format!("{:x}", c as u32))
                .collect::<Vec<_>>()
                .join("-")
        ));
    }
    if args.s("text").is_empty() {
        return Err("Введите сообщение".into());
    }
    let cmd = if action == "chat-schedule" {
        args["at"] = d["at"].clone();
        "schedule_send"
    } else if !edit.is_empty() && !sticker {
        args["id"] = json!(edit);
        "edit"
    } else {
        "send"
    };
    if update(|a| std::mem::replace(&mut a.compose.busy, true)) {
        return Ok(());
    }
    let res = invoke(cmd, args.clone()).await;
    if !read(|a| a.space == space && a.chat.as_deref() == Some(chat)) {
        return res.map(|_| ());
    }
    update(|a| a.compose.busy = false);
    res?;
    let clear = !sticker && read(|a| a.compose.text.trim() == args.s("text"));
    update(|a| {
        a.compose.reply.clear();
        a.compose.edit.clear();
        a.compose.mentions.clear()
    });
    if clear {
        draft(String::new())
    }
    if action != "chat-send" {
        close_modal()
    }
    emit("sound", json!({}));
    refresh().await?;
    emit("bottom", json!({}));
    Ok(())
}
pub async fn handle(action: &str, d: &Value) -> Result {
    let Some(chat) = read(|a| a.chat.clone()) else {
        return Ok(());
    };
    let id = d.s("id");
    let m = read(|a| a.message(id).clone());
    match action {
        "typing" => {
            if d.s("chat") == chat {
                let t = time();
                update(|a| {
                    a.compose.typing = d.clone();
                    a.compose.typing["time"] = json!(t);
                    if d.b("done") {
                        a.compose.typing = Value::Null
                    }
                });
                paint("thread");
                queue("chat-idle", json!({"time":t}), 5000);
            }
        }
        "chat-idle" => {
            if read(|a| a.compose.typing.n("time") <= d.n("time")) {
                update(|a| a.compose.typing = Value::Null);
                paint("thread")
            }
        }
        "chat-draft" => {
            let t = d.s("value");
            update(|a| {
                a.compose.text = t.into();
                if a.compose.edit.is_empty() {
                    save(&key(a), (!t.is_empty()).then_some(t))
                }
            });
            if !t.is_empty()
                && update(|a| {
                    if time().saturating_sub(a.compose.last_typing) < 3000 {
                        return false;
                    }
                    a.compose.last_typing = time();
                    true
                })
            {
                let _ = invoke("typing", json!({"chat":chat,"voice":false})).await;
            }
        }
        "chat-scheduled" | "scheduled-changed" => {
            let v = invoke("scheduled", json!({"chat":chat})).await?;
            if read(|a| a.chat.as_deref() == Some(&chat)) {
                update(|a| a.compose.scheduled = v);
                if read(|a| a.modal == "chat-tools") {
                    paint("dialog")
                }
            }
        }
        "chat-send" | "chat-sticker" | "chat-schedule" => return send(action, d, &chat).await,
        "chat-tools" => {
            let ttl = invoke("timer", json!({"chat":chat})).await?;
            show_modal(action, json!({"ttl":ttl}))
        }
        "chat-menu" | "chat-forward" | "chat-poll" | "chat-mentions" => {
            show_modal(action, d.clone())
        }
        "chat-emoji" => {
            let stickers = d.s("stickers") == "yes";
            let list: Value = serde_json::from_str(&emit("emoji", json!({"stickers":stickers})))
                .unwrap_or_default();
            show_modal(action, json!({"list":list,"stickers":stickers}))
        }
        "chat-mention" | "chat-insert" => {
            let t = update(|a| {
                if action == "chat-mention" {
                    a.compose.mentions.push(id.into());
                    format!("{}@{} ", a.compose.text, a.name(id))
                } else {
                    format!("{}{}", a.compose.text, d.s("emoji"))
                }
            });
            close_modal();
            draft(t)
        }
        "chat-reply" | "chat-edit" | "chat-cancel" => {
            let t = update(|a| {
                let p = &mut a.compose;
                let old = !p.edit.is_empty();
                p.edit.clear();
                p.reply.clear();
                if action == "chat-edit" {
                    p.edit = id.into();
                    return m.s("text").to_owned();
                }
                if action == "chat-reply" {
                    p.reply = id.into()
                }
                if old {
                    storage(&key(a)).unwrap_or_default()
                } else {
                    p.text.clone()
                }
            });
            close_modal();
            draft(t);
            paint("thread")
        }
        "chat-jump" | "chat-more" => {
            update(|a| {
                a.compose.limit = if action == "chat-more" {
                    a.compose.limit.max(120) + 120
                } else {
                    a.messages.len()
                }
            });
            paint("thread");
            if !id.is_empty() {
                emit("jump", json!({"id":id}));
            }
        }
        "chat-url" => {
            invoke("open_link", json!({"url":d.s("url")})).await?;
        }
        "chat-copy" => {
            invoke("$copy", json!({"text":m.s("text")})).await?;
            close_modal()
        }
        _ => {
            let (cmd, args) = match action {
                "chat-sync" => ("sync_now", json!({})),
                "chat-forward-to" => ("forward", json!({"ids":[id],"to":d.s("to")})),
                "chat-react" => ("react", json!({"id":id,"emoji":d.s("emoji")})),
                "chat-pin" => ("pin", json!({"id":id,"pinned":!m.b("pinned")})),
                "chat-delete" | "chat-delete-all" => {
                    if !confirm("Удалить сообщение?").await {
                        return Ok(());
                    }
                    (
                        "delete",
                        json!({"ids":[id],"all":action=="chat-delete-all"}),
                    )
                }
                "chat-timer" => (
                    "set_timer",
                    json!({"chat":chat,"secs":d.s("secs").parse::<u64>().map_err(|_|"Неверное время")?}),
                ),
                "chat-now" | "chat-unschedule" => (
                    if action == "chat-now" {
                        "send_scheduled_now"
                    } else {
                        "cancel_scheduled"
                    },
                    json!({"id":id.parse::<u64>().map_err(|_|"Неверный номер")?}),
                ),
                "chat-poll-close" => ("close_poll", json!({"id":id})),
                "chat-vote" => {
                    let choices: Vec<_> = (0..m["poll"]["options"].list().len())
                        .filter(|i| d.b(&i.to_string()) || d.s("choice") == i.to_string())
                        .collect();
                    ("vote", json!({"id":id,"choices":choices}))
                }
                "chat-create-poll" => (
                    "send_poll",
                    json!({"chat":chat,"question":d.s("question"),"options":d.s("options").lines().map(str::trim).filter(|x|!x.is_empty()).collect::<Vec<_>>(),"multi":d.b("multi"),"anonymous":d.b("anonymous")}),
                ),
                _ => return Ok(()),
            };
            invoke(cmd, args).await?;
            close_modal();
            refresh().await?;
        }
    }
    Ok(())
}
