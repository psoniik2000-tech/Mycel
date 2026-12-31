use super::*;
const LIMIT: u64 = 180000;
#[derive(Default)]
pub struct Phone {
    active: Value,
    incoming: Value,
    peers: Vec<String>,
    snapshot: Value,
    busy: bool,
    mini: bool,
    since: u64,
    started: u64,
    missing: u64,
    waiting: Option<u64>,
    ring: String,
    recent: Vec<(String, u64)>,
    tick: bool,
}
impl Phone {
    pub fn expanded(&self) -> bool {
        !self.active.is_null() && !self.mini
    }
    fn id(&self) -> &str {
        self.active.s("id")
    }
    fn links(&self) -> &[Value] {
        self.snapshot["peers"].list()
    }
    fn connected(&self) -> bool {
        self.links().iter().any(|v| !v["net"].is_null())
    }
    fn status(&self) -> (&'static str, &'static str) {
        if self.busy {
            return ("loader", "Подключение…");
        }
        if self.connected() {
            if self.snapshot.b("weak") {
                return ("wifi-low", "Нестабильная связь");
            }
            return ("signal", "Голосовая связь");
        }
        if self.peers.is_empty() {
            return if self.started == 0 && self.active.b("outgoing") {
                ("phone-outgoing", "Вызываем…")
            } else {
                ("clock", "Ожидание участников")
            };
        }
        if time().saturating_sub(self.missing) >= 8000 {
            ("wifi-off", "Нет голосовой связи · повторяем попытку")
        } else {
            ("radio", "Подключаем голос…")
        }
    }
}
fn repaint() {
    let (kind, again) = update(|a| {
        let p = &mut a.phone;
        let kind = if !p.incoming.is_null() {
            "in"
        } else if p.active.b("outgoing")
            && !p.id().is_empty()
            && p.peers.is_empty()
            && p.started == 0
            && !p.connected()
        {
            "out"
        } else {
            ""
        };
        let changed = kind != p.ring;
        p.ring = kind.into();
        let again = !p.tick && (!p.active.is_null() || !p.incoming.is_null());
        if again {
            p.tick = true
        }
        (changed.then_some(kind), again)
    });
    if let Some(kind) = kind {
        emit("ring", json!({"kind":kind}));
    }
    if again {
        queue("call-tick", json!({}), 1000)
    }
    paint("phone");
}
fn reset() {
    emit("stop", json!({}));
    update(|a| {
        let p = &mut a.phone;
        p.active = Value::Null;
        p.peers.clear();
        p.snapshot = Value::Null;
        p.busy = false;
        p.mini = false;
        p.started = 0;
        p.waiting = None;
    });
    repaint();
}
async fn end() -> Result {
    let id = read(|a| a.phone.id().to_owned());
    reset();
    if !id.is_empty() {
        invoke("call_end", json!({"id":id})).await?;
        queue("reload", json!({}), 0)
    }
    Ok(())
}
fn sample() {
    let data = emit("snapshot", json!({}));
    update(|a| {
        let p = &mut a.phone;
        p.snapshot = serde_json::from_str(&data).unwrap_or_default();
        if p.connected() {
            if p.started == 0 {
                p.started = time()
            }
            p.missing = time()
        }
    });
}
fn participants() {
    emit("present", json!({"on":read(|a|!a.phone.peers.is_empty())}));
}
async fn connect(d: &Value, out: bool) -> Result {
    if read(|a| a.phone.busy) {
        return Ok(());
    }
    let mut c = d.clone();
    if !out && c.s("id").is_empty() {
        c = read(|a| a.phone.incoming.clone())
    }
    let space = read(|a| a.space.clone());
    if !out && (c.s("id").is_empty() || (!c.s("space").is_empty() && c.s("space") != space)) {
        return Err("Вызов уже завершён или открыт другой аккаунт".into());
    }
    if !read(|a| a.phone.active.is_null()) {
        if out || read(|a| a.phone.id() == c.s("id")) {
            update(|a| a.phone.mini = false);
            repaint();
            return Ok(());
        }
        end().await?;
    }
    close_modal();
    c["space"] = json!(space);
    c["video"] = json!(c.b("video") || c.s("video") == "true");
    c["outgoing"] = json!(out);
    c["title"] = json!(read(|a| a.name(c.s("chat"))));
    let begin = time();
    update(|a| {
        let p = &mut a.phone;
        p.incoming = Value::Null;
        p.busy = true;
        p.since = begin;
        p.missing = begin;
        p.active = c.clone();
    });
    repaint();
    let matches = || read(|a| a.phone.since == begin && a.phone.busy && a.space == space);
    let result: Result = async {
        if out && !c.s("chat").is_empty() {
            invoke("open_dm", json!({"peer":c["chat"]})).await?;
        }
        if !matches() {
            return Err("Вызов отменён".into());
        }
        invoke("$rtc-start", c.clone()).await?;
        if !matches() {
            return Err("Вызов отменён".into());
        }
        let (id, peers) = if out {
            (invoke("call_start", c.clone()).await?, Value::Null)
        } else {
            (c["id"].clone(), invoke("call_accept", c.clone()).await?)
        };
        if !matches() {
            let _ = invoke("call_end", json!({"id":id})).await;
            return Ok(());
        }
        emit("bind", json!({"id":id}));
        update(|a| {
            let p = &mut a.phone;
            p.active["id"] = id;
            p.busy = false;
            p.missing = time();
            for v in peers.list() {
                if let Some(s) = v.as_str()
                    && !p.peers.iter().any(|x| x == s)
                {
                    p.peers.push(s.into())
                }
            }
        });
        participants();
        sample();
        repaint();
        queue("reload", json!({}), 0);
        Ok(())
    }
    .await;
    if result.is_err() && read(|a| a.phone.since == begin) {
        reset()
    }
    result
}
fn signal(d: &Value) {
    let id = d.s("id");
    let action = d.s("action");
    if action == "offer" && d.b("ring") && !d.b("own") && time().saturating_sub(d.n("ts")) < LIMIT {
        if read(|a| a.phone.recent.iter().any(|(s, _)| s == id) || a.phone.id() == id) {
            return;
        }
        if read(|a| {
            !a.phone.active.is_null() && !a.phone.busy && a.phone.active["space"] == d["space"]
        }) {
            reset()
        }
        update(|a| {
            let p = &mut a.phone;
            p.recent.retain(|(_, t)| time().saturating_sub(*t) < LIMIT);
            p.recent.push((id.into(), time()));
            p.incoming = d.clone();
        });
    } else if matches!(action, "end" | "reject" | "accept") {
        update(|a| {
            let p = &mut a.phone;
            if p.incoming.s("id") == id
                && (d.b("own") || action == "end" && p.incoming["author"] == d["author"])
            {
                p.incoming = Value::Null
            }
            if action == "end" && !p.recent.iter().any(|(s, _)| s == id) {
                p.recent.retain(|(_, t)| time().saturating_sub(*t) < LIMIT);
                p.recent.push((id.into(), time()))
            }
        });
        if read(|a| a.phone.id() == id && !d.b("own") && a.phone.active["space"] == d["space"]) {
            if action == "accept" {
                update(|a| {
                    let p = &mut a.phone;
                    if !p.peers.iter().any(|x| x == d.s("author")) {
                        p.peers.push(d.s("author").into());
                        p.missing = time()
                    }
                });
            } else {
                emit("drop", json!({"id":d["device"]}));
                update(|a| {
                    let p = &mut a.phone;
                    p.peers.retain(|x| x != d.s("author"));
                    p.active["outgoing"] = json!(false)
                });
                if action == "reject" {
                    toast("Вызов отклонён")
                }
            }
            participants();
        }
    }
    repaint();
}
async fn tick() {
    let (id, c) = read(|a| (a.phone.id().to_string(), a.phone.incoming.clone()));
    if !c.is_null() {
        let done = time().saturating_sub(c.n("ts")) >= LIMIT
            || invoke("call_answered_elsewhere", json!({"space":c["space"]})).await
                == Ok(json!(true));
        if done {
            update(|a| {
                if a.phone.incoming == c {
                    a.phone.incoming = Value::Null
                }
            })
        }
    }
    if !id.is_empty() && !read(|a| a.phone.busy) {
        let session = invoke("call_session", json!({})).await;
        if read(|a| a.phone.id() == id)
            && let Ok(s) = session
        {
            if s.s("id") != id {
                reset();
                let _ = invoke("call_end", json!({"id":id})).await;
            } else {
                update(|a| a.phone.waiting = s["waiting_ms"].as_u64());
                sample();
            }
        }
    }
    update(|a| a.phone.tick = false);
    repaint();
}
pub async fn handle(action: &str, d: &Value) -> Result {
    match action {
        "call" => signal(d),
        "call-tick" => tick().await,
        "call-start" => return connect(d, true).await,
        "call-accept" => return connect(d, false).await,
        "call-end" => return end().await,
        "call-reject" => {
            let c = update(|a| a.phone.incoming.take());
            repaint();
            invoke("call_reject", c).await?;
        }
        "call-mini" => {
            update(|a| a.phone.mini = !a.phone.mini);
            repaint()
        }
        "call-invite" => show_modal("invite-call", Value::Null),
        "call-add" => {
            invoke("call_invite", json!({"chat":d.s("id")})).await?;
            close_modal();
            toast("Приглашение отправлено")
        }
        "voice-open" | "voice-refresh" => {
            if action == "voice-refresh" && read(|a| a.modal != "voice") {
                return Ok(());
            }
            let info = invoke("$rtc-devices", d.clone()).await?;
            if action == "voice-open" || read(|a| a.modal == "voice") {
                show_modal("voice", info)
            }
        }
        "voice-test" => {
            invoke("$rtc-test", d.clone()).await?;
        }
        "voice-save" => {
            invoke("$rtc-save", d.clone()).await?;
            close_modal();
            update(|a| a.phone.ring.clear());
            sample();
            repaint();
            toast("Параметры звука сохранены")
        }
        _ => {
            invoke(&action.replace("call-", "$rtc-"), d.clone()).await?;
            sample();
            repaint()
        }
    }
    Ok(())
}

pub fn view(a: &App) -> Markup {
    let p = &a.phone;
    let c = &p.incoming;
    let s = &p.snapshot;
    let (glyph, status) = p.status();
    html! {
    @if !c.is_null(){
      div.incoming-r role="alert" {
       (inbox::avatar(a,c.s("author")))
       div.grow {b {(c.s("name"))} div {(icon(if c.b("video"){"video"}else{"phone-incoming"},16)) " " @if c.b("video"){"Видеозвонок"}@else{"Входящий звонок"}}}
       (button("call-reject","","phone-off","Отклонить"))(button("call-accept","","phone","Ответить"))
      }
    }
    @if !p.active.is_null(){
     div class=(if p.mini{"rtc compact"}else{"rtc"}) {
      header{
       (icon(glyph,20)) div.grow{b {(p.active.s("title"))} span {(status)}}
       @if p.started!=0{time {(clock(time().saturating_sub(p.started)))}}
       @else if let Some(t)=p.waiting{time {(clock(t))}}
       @if !p.mini&&a.space==p.active.s("space"){(button("call-invite","","user-plus","Пригласить"))}
       (button("call-mini","",if p.mini{"maximize-2"}else{"minimize-2"},if p.mini{"Развернуть"}else{"Свернуть"}))
      }
      @if !p.mini{
       div.tiles-r {
        article class=(if s.b("talking"){"speaking"}else{""}){
         @if s.b("cam")||s.b("screen"){video #local-camera autoplay muted playsinline {}}@else{(inbox::avatar(a,&a.me))}
         footer {@if !s.b("mic"){(icon("mic-off",16))} " Вы"}
        }
        @for link in p.links(){
         @let who=link.s("account");
         article class=(if link.b("talk"){"speaking"}else{""}){
          @if link.b("video"){div.video-box id=(format!("video-{}",link.s("id"))) data-keep {}}
          @else {(inbox::avatar(a,who))}
          @if !link.s("error").is_empty(){strong {(icon("volume-x",18)) (link.s("error"))}}
          footer {(a.name(who)) " " @if !link["net"].is_null(){(icon("signal",15)) (link["net"].n("rtt")) " мс"}}
         }
        }
        @for who in p.peers.iter().filter(|x|!p.links().iter().any(|v|v.s("account")==*x)){
          article.awaiting {(inbox::avatar(a,who)) strong {(icon(if time().saturating_sub(p.missing)>=8000{"wifi-off"}else{"radio"},18))" Нет голосовой связи"} footer {(a.name(who))}}
        }
        @if p.peers.is_empty()&&p.links().is_empty(){
         article.awaiting {(icon(glyph,44)) b {(status)}}
        }
       }
       @if !s.s("micErr").is_empty(){button.rtc-error data-act="call-retry" {(icon("mic-off",18)) (s.s("micErr")) " · Повторить"}}
       @if !s.s("outErr").is_empty(){button.rtc-error data-act="voice-open" {(icon("volume-x",18)) (s.s("outErr"))}}
      }
      div.rtc-buttons{
       @if !p.busy{
       (button("call-mic","",if s.b("mic"){"mic"}else{"mic-off"},"Микрофон"))
       @if !p.mini{
         (button("call-cam","",if s.b("cam"){"video"}else{"video-off"},"Камера"))
         @if a.android{(button("call-flip","","switch-camera","Сменить камеру"))}
         @else{(button("call-screen","",if s.b("screen"){"screen-share-off"}else{"screen-share"},"Демонстрация экрана"))}
         (button("voice-open","","settings","Настройки звука"))
       }}
       (button("call-end","","phone-off","Завершить"))
      }
     }
    }
    }
}
pub fn dialog(a: &App) -> Markup {
    let d = &a.detail;
    let v = &d["v"];
    html! {
    div.modal{div.card.r-form{
     @if a.modal=="invite-call"{
       h3{"Пригласить в звонок"}
       @for m in a.members.iter().filter(|m|!m.b("me")&&!m.b("removed")&&!a.phone.peers.iter().any(|x|x==m.s("id"))){
         button.row data-act="call-add" data-id=(m.s("id")){(inbox::avatar(a,m.s("id")))(m.s("name"))}
       }
     }@else{
      form #voice-form data-submit="voice-save"{
       header.bar{b.grow{"Голос и видео"}(button("close","","x","Закрыть"))}
       @for (k,label,kind) in [("mic","Микрофон","audioinput"),("out","Динамики","audiooutput"),("cam","Камера","videoinput")]{
        label{(label)
         select name=(k) disabled[k=="out"&&!d.b("sink")]{
          option value=""{"Системное устройство"}
          @for (i,m) in d["devices"].list().iter().filter(|m|m.s("kind")==kind).enumerate(){
           option value=(m.s("id")) selected[m.s("id")==v.s(k)]{ @if m.s("label").is_empty(){(label) " " (i+1)}@else{(m.s("label"))}}
          }
          @if !v.s(k).is_empty()&&!d["devices"].list().iter().any(|x|x.s("id")==v.s(k)){option selected value=(v.s(k)){"Устройство недоступно"}}
         }
        }
       }
       @if !d.b("sink"){small{"Выход выбирается в системных настройках."}}
       @for (k,label,min,max) in [("inVol","Усиление, %",0,200),("outVol","Громкость, %",0,200),("threshold","Порог, дБ",-100,0),("kbps","Битрейт Opus, кбит/с",16,128)]{
         label{(label) input type="number" min=(min) max=(max) required name=(k) value=(v[k]);}
       }
       label{"Подавление шума" select name="ns"{@for (k,l) in [("off","Выкл."),("normal","RNNoise"),("strong","GTCRN")]{option value=(k) selected[v.s("ns")==k]{(l)}}}}
       label{"Активация" select name="mode"{option value="vad"{"Голосом"} option value="ptt" selected[v.s("mode")=="ptt"]{"По клавише"}}}
       label{"Код клавиши" input name="pttKey" value=(v.s("pttKey"));}
       @for (k,label) in [("aec","Подавлять эхо"),("agc","Автоусиление")]{label{input type="checkbox" name=(k) checked[v.b(k)]; (label)}}
       meter #voice-meter min="-100" max="0" value="-100" data-keep {}
       button type="button" data-act="voice-test"{"Начать / остановить проверку звука"}
       button.primary type="submit"{"Сохранить"}
      }
     }
    }}
    }
}
