//! Attachments, media viewer, recording and local transcription for the chat.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Media {
    fetching: HashSet<String>,
    failed: HashSet<String>,
    transcripts: HashMap<String, Transcript>,
    video: bool,
    recording: Option<(String, String)>,
}

#[derive(Default)]
struct Transcript {
    text: Option<String>,
    busy: bool,
    open: bool,
    error: String,
    partial: String,
    progress: String,
}

fn visual(m: &Value) -> bool {
    matches!(m["media"].s("kind"), "photo" | "video")
}

/// Other people's messages may arrive between items. Keep their order, cap a group at ten.
pub fn albums(messages: &[Value]) -> Vec<Vec<&Value>> {
    let mut groups: Vec<Vec<&Value>> = Vec::new();
    let mut open: HashMap<&str, usize> = HashMap::new();
    for msg in messages {
        if msg["call"].is_null() {
            let author = msg.s("author");
            let album = msg["media"].s("album");
            let previous = open.remove(author);
            if visual(msg) && !album.is_empty() {
                if let Some(i) = previous
                    && groups[i].len() < 10
                    && groups[i][0]["media"].s("album") == album
                {
                    groups[i].push(msg);
                    open.insert(author, i);
                    continue;
                }
                open.insert(author, groups.len());
            }
        }
        groups.push(vec![msg]);
    }
    groups
}

pub fn album(a: &App, items: &[&Value]) -> Markup {
    const ROWS: [&[usize]; 11] = [
        &[],
        &[1],
        &[2],
        &[1, 2],
        &[1, 3],
        &[2, 3],
        &[3, 3],
        &[2, 2, 3],
        &[2, 3, 3],
        &[3, 3, 3],
        &[3, 3, 4],
    ];
    let widths = ROWS[items.len().min(10)]
        .iter()
        .flat_map(|&n| std::iter::repeat_n(n, n));
    html! {
        div.album {
            @for (msg, columns) in items.iter().zip(widths) {
                div style=(format!("grid-column:span {};aspect-ratio:{}", 12 / columns, if columns == 1 { "1.6" } else { "1" })) {
                    (view(a, msg))
                }
            }
        }
    }
}

/// Avoid pulling a chat's entire attachment history on every open. Only visible thumbnails
/// and short audio/video notes are eligible, never arbitrary files or full videos.
fn automatic(m: &Value) -> bool {
    matches!(m.s("kind"), "photo" | "voice" | "videonote") && (1..=10 << 20).contains(&m.n("size"))
}

fn waiting(a: &App, msg: &Value) -> Markup {
    let id = msg.s("id");
    let media = &msg["media"];
    let busy = a.media.fetching.contains(id);
    let failed = a.media.failed.contains(id);
    html! {
        div.dl data-mid=(id) data-bytes=(media.n("size"))
            data-auto=[(!busy && !failed && automatic(media)).then_some("fetch")] {
            @if busy {
                svg.ring viewBox="0 0 36 36" { circle cx="18" cy="18" r="15" pathLength="100" stroke-dasharray="8 100" {} }
                span.small role="status" { "0%" }
            } @else {
                (button("media-download", id, if failed { "rotate-cw" } else { "download" },
                        if failed { "Повторить загрузку" } else { "Скачать" }))
            }
            span.muted.small { (size(media.n("size"))) }
        }
        @if failed {
            p.error.small { "Не удалось скачать. Попробуйте ещё раз, когда собеседник будет на связи." }
        }
    }
}

pub fn view(a: &App, msg: &Value) -> Markup {
    html! {
        @if !msg["media"].is_null() {
            div.media id=(format!("media-{}", msg.s("id"))) { (content(a,msg)) }
        }
    }
}

fn content(a: &App, msg: &Value) -> Markup {
    let id = msg.s("id");
    let media = &msg["media"];
    let path = media.s("path");
    let name = media["name"].as_str().unwrap_or("Файл");
    let (w, h) = match media["dims"].list() {
        [w, h] => (
            w.as_u64().unwrap_or(4).max(1),
            h.as_u64().unwrap_or(3).max(1),
        ),
        _ => (4, 3),
    };
    let ratio = format!("aspect-ratio:{}", (w as f64 / h as f64).clamp(0.65, 3.0));
    html! {
        @match media.s("kind") {
            "photo" | "video" if path.is_empty() => {
                div.photo style=(ratio) {
                    @if let Some(hash) = media["blurhash"].as_str() {
                        canvas.blur data-blur=(hash) width="32" height="32" aria-hidden="true" {}
                    }
                    div.over { (waiting(a,msg)) }
                }
            }
            "photo" => {
                button.photo type="button" aria-label="Открыть фото" data-act="media-open" data-id=(id) style=(ratio) {
                    img data-asset=(path) loading="lazy" decoding="async" alt="Фото";
                }
            }
            "video" => {
                button.video type="button" data-act="media-open" data-id=(id) aria-label="Смотреть видео" {
                    video data-asset=(path) data-poster="true" preload="metadata" muted playsinline {}
                    span.playbtn { (icon("play", 22)) }
                }
            }
            "voice" | "videonote" => {
                @if path.is_empty() {
                    (waiting(a,msg))
                } @else {
                    @if media.s("kind") == "voice" {
                        (voice(a, msg))
                    } @else {
                        video.circle data-asset=(path) data-id=(id) data-act="media-circle"
                            aria-label="Видеосообщение" role="button" tabindex="0" preload="metadata" muted playsinline loop {}
                    }
                    @if storage("stt_mode").as_deref() != Some("off") || a.media.transcripts.get(id).is_some_and(|t| t.text.is_some()) {
                        div id=(format!("stt-{id}")) data-mid=(id) data-auto=[(!a.media.transcripts.contains_key(id)).then_some("transcript")] {
                            (transcript(a, id))
                        }
                    }
                }
            }
            _ => {
                div.file {
                    (icon("file-text", 27))
                    div.grow {
                        div.ellipsis title=(name) { (name) }
                        @if path.is_empty() { (waiting(a,msg)) }
                        @else {
                            div.actions {
                                span.muted.small { (size(media.n("size"))) }
                                button.link type="button" data-act="media-open" data-id=(id) { (icon("external-link",14)) " Открыть" }
                                button.link type="button" data-act="media-save" data-id=(id) {
                                    (icon("save",14)) @if a.android { " Сохранить" } @else { " Сохранить как" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn voice(a: &App, msg: &Value) -> Markup {
    let id = msg.s("id");
    let media = &msg["media"];
    let length = media.n("duration_ms");
    let wave = media["wave"].list();
    let can_report = !msg.b("mine") && !a.readonly() && !id.starts_with("tmp-");
    html! {
        div.voice data-mid=(id) data-asset-path=(media.s("path")) data-bytes=(media.n("size"))
            data-duration=(length) data-mime=(media.s("mime")) data-report=[can_report.then_some("true")] {
            button.icon.play type="button" data-act="media-play" data-id=(id) aria-label="Воспроизвести голосовое" title="Воспроизвести голосовое" {
                (icon("play",18)) (icon("pause",18)) (icon("loader-circle",18))
            }
            div.voice-track {
                div.wave {
                    @if wave.is_empty() {
                        @for _ in 0..48 { i style="height:28%" {} }
                    } @else {
                        @for bar in wave.iter().take(64) {
                            i style=(format!("height:{}%", 10 + bar.as_u64().unwrap_or(0).min(255) * 83 / 255)) {}
                        }
                    }
                    span.wave-pin {}
                    input type="range" min="0" max=(if length>0 {length} else {1000}) step="1" value="0"
                        aria-label="Перемотать голосовое" disabled[length == 0 && media.n("size") > 16 << 20];
                }
                div.voice-info {
                    span.voice-time { "0:00 / " @if length == 0 { "–:––" } @else { (clock(length)) } }
                    @if let Some(played) = msg["voicePlayed"].as_bool().filter(|_| msg.b("mine") && !a.readonly()) {
                        @let hint = if !played { "Подтверждения нет. У собеседника могут быть выключены отметки." }
                            else if a.chat.as_deref() == Some("") { "Слушал хотя бы один участник" }
                            else { "Собеседник включил голосовое" };
                        span.voice-receipt.confirmed[played] title=(hint) aria-label=(hint) {
                            @if played { (icon("headphones", 13)) "Прослушано" }
                            @else { (icon("circle-dashed", 13)) "Нет отметки" }
                        }
                    }
                }
            }
            button.rate type="button" data-act="media-rate" data-id=(id) title="Скорость воспроизведения" aria-label="Скорость 1×" { "1×" }
        }
    }
}

fn transcript(a: &App, id: &str) -> Markup {
    let empty = Transcript::default();
    let t = a.media.transcripts.get(id).unwrap_or(&empty);
    html! {
        @if let Some(text) = &t.text {
            @let short = storage("stt_view").as_deref() == Some("short");
            p.transcript.short[short && !t.open] data-id=(id) data-act=[short.then_some("media-toggle-text")] {
                @if text.is_empty() { span.muted { "Речь не распознана" } } @else { (text) }
            }
        } @else if !t.partial.is_empty() {
            p.transcript role="status" { (t.partial) " " (icon("loader-circle", 14)) }
        } @else {
            @if !t.error.is_empty() { p.error.small { (&t.error) } }
            button.chip.transcribe.fail[!t.error.is_empty()] type="button" data-act="media-transcribe"
                data-id=(id) disabled[t.busy] title="Расшифровать речь на этом устройстве" {
                @if t.busy { (icon("loader-circle", 14)) " " (&t.progress) }
                @else if !t.error.is_empty() { (icon("rotate-cw", 14)) " Повторить" }
                @else { (icon("captions", 14)) " В текст" }
            }
        }
    }
}

fn photo(name: &str) -> bool {
    matches!(extension(name).as_str(), "jpg" | "jpeg" | "png" | "webp")
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn viewer(a: &App) -> Markup {
    let shots: Vec<_> = a.messages.iter().filter(|m| visual(m)).collect();
    let Some(index) = shots.iter().position(|m| m.s("id") == a.detail.s("id")) else {
        return html! {};
    };
    let msg = shots[index];
    let m = &msg["media"];
    let id = msg.s("id");
    let caption = if !msg.s("text").is_empty() || m.s("album").is_empty() {
        msg.s("text")
    } else {
        shots
            .iter()
            .find(|other| {
                other["author"] == msg["author"]
                    && other["media"]["album"] == m["album"]
                    && !other.s("text").is_empty()
            })
            .map_or("", |s| s.s("text"))
    };
    html! {
        div.viewer role="dialog" aria-modal="true" aria-label="Просмотр медиа" data-mid=(id) {
            div.stage {
                div.slide.current {
                    @if m.s("path").is_empty() { (waiting(a,msg)) }
                    @else if m.s("kind") == "photo" {
                        img data-asset=(m.s("path")) alt="Фото" draggable="false";
                    } @else {
                        video data-asset=(m.s("path")) controls playsinline autoplay {}
                    }
                }
            }
            header {
                (button("media-close", "", "arrow-left", "Закрыть (Esc)"))
                div.grow {
                    b.ellipsis { (a.name(msg.s("author"))) }
                    small data-media-time=(msg.n("ts")) {}
                }
                span { (index+1) " из " (shots.len()) }
                @if !m.s("path").is_empty() {
                    (button("media-external", id, "external-link", "Открыть в другой программе"))
                    (button("media-save", id, "save", "Сохранить"))
                }
            }
            @if index > 0 {
                button.icon.nav-btn.prev type="button" data-act="media-open" data-id=(shots[index-1].s("id")) title="Раньше (←)" aria-label="Предыдущий файл" {
                    (icon("chevron-left",28))
                }
            }
            @if let Some(next) = shots.get(index+1) {
                button.icon.nav-btn.next type="button" data-act="media-open" data-id=(next.s("id")) title="Позже (→)" aria-label="Следующий файл" {
                    (icon("chevron-right",28))
                }
            }
            @if !caption.is_empty() { footer { (caption) } }
        }
    }
}

pub fn dialog(a: &App) -> Markup {
    if a.modal == "media-view" {
        return viewer(a);
    }
    let paths = a.detail["paths"].list();
    html! {
        div.modal {
            form.card.dialog data-submit="media-send" role="dialog" aria-modal="true" aria-label="Вложения" {
                @if a.modal == "media-attach" {
                    h3 { "Прикрепить" }
                    button type="button" data-act="media-pick" { (icon("paperclip",18)) " Фото, видео или файл" }
                    button type="button" data-act="chat-poll" { (icon("chart-bar",18)) " Создать опрос" }
                } @else {
                    h3 { @if paths.len() > 1 { "Отправить файлы (" (paths.len()) ")" } @else { "Отправить файл" } }
                    div.send-previews {
                        @for path in paths.iter().filter_map(Value::as_str) {
                            @if photo(path) {
                                img data-asset=(path) alt=(file_name(path));
                            } @else if matches!(extension(path).as_str(), "mp4" | "m4v" | "webm" | "mov" | "mkv") {
                                video data-asset=(path) data-poster="true" preload="metadata" muted playsinline {}
                            } @else {
                                div.file-chip { (icon("paperclip",16)) span.ellipsis { (file_name(path)) } }
                            }
                        }
                    }
                    @if paths.iter().filter_map(Value::as_str).any(photo) {
                        label.check {
                            input type="checkbox" id="media-compress" name="compress" checked[storage("compress").as_deref()!=Some("0")];
                            " Сжать фото"
                        }
                        p.muted.small.media-compression {
                            span.compressed { "Файл станет меньше. Данные камеры и место съёмки будут удалены." }
                            span.original { "Фото уйдёт без сжатия, вместе с датой и местом съёмки, если они записаны в файле." }
                        }
                    }
                    input id="media-caption" name="caption" placeholder="Подпись" aria-label="Подпись";
                    button.primary type="submit" { (icon("send",16)) " Отправить" }
                }
                button type="button" data-act="media-close" { "Отмена" }
            }
        }
    }
}

/// Keep the same button under the pointer while recording and during unrelated chat updates.
pub fn composer(a: &App) -> Markup {
    let video = a.media.video;
    let title = if video {
        "Удерживайте для записи видео. Нажмите для перехода к голосовым"
    } else {
        "Удерживайте для записи голосового. Нажмите для перехода к видео"
    };
    html! {
        div.media-buttons data-space=(&a.space) data-chat=(a.chat.as_deref().unwrap_or_default()) {
            (button("media-attach", "", "paperclip", "Прикрепить файл или создать опрос"))
            input type="file" id="media-files" multiple hidden;
            div.recording hidden {
                i.dot {} span.rec-time { "0:00,0" }
                span.muted.small.grow { "‹ Влево для отмены" }
                button.link type="button" data-act="media-cancel" { "Отмена" }
            }
            video.circle.live hidden autoplay muted playsinline {}
            div.lock-tip hidden { (icon("lock",18)) (icon("chevron-up",16)) }
            button.icon.mic type="button" data-act="media-record" data-video=(video.to_string()) title=(title) aria-label=(title) {
                i.halo {} (icon(if video { "video" } else { "mic" },22)) (icon("send",22))
            }
            div.drop hidden { "Отпустите, чтобы прикрепить" }
        }
    }
}

fn current_space(id: &str) -> bool {
    read(|a| a.space == id)
}

fn patch_message(id: &str, speech: bool) {
    let part = format!("{}-{id}", if speech { "stt" } else { "media" });
    let body = read(|a| {
        let m = a.message(id);
        (!m.is_null()).then(|| {
            if speech {
                transcript(a, id)
            } else {
                content(a, m)
            }
        })
    });
    if let Some(body) = body {
        patch(&part, &body.into_string());
        if !speech && read(|a| a.modal == "media-view" && a.detail.s("id") == id) {
            paint("dialog");
        }
    }
}

async fn download(id: &str) -> Result {
    let space = update(|a| {
        let m = &a.message(id)["media"];
        if m.is_null() || !m.s("path").is_empty() || !a.media.fetching.insert(id.into()) {
            return None;
        }
        a.media.failed.remove(id);
        Some(a.space.clone())
    });
    let Some(space) = space else {
        return Ok(());
    };
    patch_message(id, false);
    let path = invoke("fetch_media", json!({"id":id})).await;
    update(|a| {
        a.media.fetching.remove(id);
        if a.space != space {
            return;
        }
        if let Some(msg) = a
            .messages
            .iter_mut()
            .find(|m| m.s("id") == id && m["media"].is_object())
        {
            if let Ok(path) = path {
                msg["media"]["path"] = path;
            } else {
                a.media.failed.insert(id.into());
            }
        }
    });
    patch_message(id, false);
    Ok(())
}

fn speech_status(id: &str, update_speech: impl FnOnce(&mut Transcript)) {
    let changed = update(|a| {
        if let Some(t) = a.media.transcripts.get_mut(id) {
            update_speech(t);
            return true;
        }
        false
    });
    if changed {
        patch_message(id, true);
    }
}

async fn recognize(id: &str, space: &str, path: &str, automatic: bool) -> Result<Option<String>> {
    let cached = invoke("transcript", json!({"id":id})).await?;
    if let Some(text) = cached.as_str() {
        return Ok(Some(text.to_owned()));
    }
    if automatic && storage("stt_mode").as_deref() != Some("auto") {
        return Ok(None);
    }
    let model = storage("stt_kind").unwrap_or_else(|| "auto".into());
    if invoke("stt_model", json!({"model":model})).await? != true {
        if automatic {
            return Ok(None);
        }
        let mb = match model.as_str() {
            "fast" => 60,
            "accurate" => 190,
            _ => 133,
        };
        if !confirm(&format!(
            "Скачать модель распознавания речи ({mb} МБ)? Аудио останется на этом устройстве."
        ))
        .await
        {
            return Ok(None);
        }
        speech_status(id, |t| t.progress = "Загружаем модель…".into());
        invoke("stt_download", json!({"model":model})).await?;
    }
    if !current_space(space) || read(|a| a.message(id).is_null()) {
        return Ok(None);
    }
    speech_status(id, |t| t.progress = "Распознаём…".into());
    let text = invoke(
        "$media-transcribe",
        json!({"id":id,"path":path,"model":model,"space":space}),
    )
    .await?;
    Ok(text.as_str().map(str::to_string))
}

async fn transcribe(id: &str, automatic: bool) {
    let args = update(|a| {
        let m = &a.message(id)["media"];
        if !matches!(m.s("kind"), "voice" | "videonote") || m.s("path").is_empty() {
            return None;
        }
        let path = m.s("path").to_owned();
        if automatic && a.media.transcripts.contains_key(id) {
            return None;
        }
        let t = a.media.transcripts.entry(id.into()).or_default();
        if t.busy || t.text.is_some() {
            return None;
        }
        t.error.clear();
        t.busy = true;
        t.progress = "Распознаём…".into();
        Some((a.space.clone(), path))
    });
    let Some((space, path)) = args else {
        return;
    };
    if !automatic {
        patch_message(id, true);
    }
    let result = recognize(id, &space, &path, automatic).await;
    if !current_space(&space) {
        return;
    }
    speech_status(id, |t| {
        t.busy = false;
        t.partial.clear();
        match result {
            Ok(text) => t.text = text,
            Err(error) => t.error = error,
        }
    });
}

async fn preview(paths: Value, space: &str, chat: &str) {
    if paths.list().is_empty() {
        return;
    }
    let data = json!({"paths": paths,"space":space,"chat":chat});
    let _ = invoke("allow_preview", json!({"paths":data["paths"]})).await;
    if read(|a| a.space == space && a.chat.as_deref() == Some(chat) && !a.readonly()) {
        show_modal("media-send", data);
    }
}

pub async fn handle(action: &str, d: &Value) -> Result {
    let id = d.s("id");
    let (space, chat, android, writable) = read(|a| {
        (
            a.space.clone(),
            a.chat.clone().unwrap_or_default(),
            a.android,
            a.chat.is_some() && !a.readonly(),
        )
    });
    match action {
        "media-close" => close_modal(),
        "media-download" => download(id).await?,
        "media-seen" => transcribe(id, true).await,
        "media-transcribe" => transcribe(id, false).await,
        "media-toggle-text" => speech_status(id, |t| t.open = !t.open),
        "media-segment" => speech_status(id, |t| {
            if t.busy {
                t.partial = d.s("text").to_owned();
                t.progress = format!("Распознаём… {}%", d.n("pct").min(100));
            }
        }),
        "media-model" => {
            let loading = read(|a| {
                a.media
                    .transcripts
                    .iter()
                    .filter(|(_, t)| t.busy && t.progress.starts_with("Загружаем"))
                    .map(|(id, _)| id.clone())
                    .collect::<Vec<_>>()
            });
            for id in loading {
                speech_status(&id, |t| {
                    t.progress = format!(
                        "Загружаем модель… {}%",
                        d.n("done").saturating_mul(100) / d.n("total").max(1)
                    )
                });
            }
        }
        "media-open" if read(|a| visual(a.message(id))) => {
            show_modal("media-view", json!({"id":id}))
        }
        "media-open" | "media-external" => {
            invoke("open_media", json!({"id":id})).await?;
        }
        "media-save" => {
            if read(|a| a.message(id)["media"].s("path").is_empty()) {
                download(id).await?;
            }
            if !current_space(&space) || read(|a| a.message(id)["media"].s("path").is_empty()) {
                return Ok(());
            }
            if android {
                let at = invoke("save_download", json!({"id":id})).await?;
                toast(&format!(
                    "Сохранено в «{}»",
                    at.as_str().unwrap_or("Загрузки")
                ));
            } else {
                let name = read(|a| {
                    let m = &a.message(id)["media"];
                    let ext = m
                        .s("mime")
                        .split(['/', ';'])
                        .nth(1)
                        .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric()))
                        .unwrap_or("bin");
                    if m.s("name").is_empty() {
                        format!("mycel.{ext}")
                    } else {
                        file_name(m.s("name")).to_owned()
                    }
                });
                let path = invoke("$save", json!({"defaultPath":name})).await?;
                if path.is_string() && current_space(&space) {
                    invoke("save_media", json!({"id":id,"to":path})).await?;
                }
            }
        }
        "media-play" | "media-rate" | "media-circle" => {
            invoke(&format!("${action}"), json!({"id":id})).await?;
        }
        "media-attach" if writable => show_modal("media-attach", Value::Null),
        "media-pick" if writable => {
            close_modal();
            if android {
                invoke("$media-pick", json!({})).await?;
            } else {
                preview(
                    invoke("$open", json!({"multiple":true})).await?,
                    &space,
                    &chat,
                )
                .await;
            }
        }
        "media-files" if writable && space == d.s("space") && chat == d.s("chat") => {
            preview(d["paths"].clone(), &space, &chat).await
        }
        "media-send" if writable => {
            let paths = read(|a| {
                (a.modal == "media-send"
                    && a.detail.s("space") == space
                    && a.detail.s("chat") == chat)
                    .then(|| a.detail["paths"].clone())
            });
            let Some(paths) = paths else {
                return Ok(());
            };
            let compress = d["compress"].as_bool().unwrap_or(true);
            if d["compress"].is_boolean() {
                save("compress", Some(if compress { "1" } else { "0" }));
            }
            close_modal();
            let sent = invoke(
                "send_files",
                json!({"paths":paths,"original":!compress,"caption":d.s("caption"),"chat":chat}),
            )
            .await;
            refresh().await?;
            sent?;
            emit("sound", json!({}));
            emit("bottom", json!({}));
        }
        "media-record" if writable => {
            let video = update(|a| {
                a.media.video = !a.media.video;
                a.media.video
            });
            paint("thread");
            toast(if video {
                "Удерживайте для записи видео"
            } else {
                "Удерживайте для записи голосового"
            });
        }
        "media-start" if writable && d.s("space") == space && d.s("chat") == chat => {
            let video = update(|a| {
                a.media.recording = Some((space.clone(), chat.clone()));
                a.media.video
            });
            let result = invoke("$media-start",json!({"space":space,"chat":chat,"video":video,"android":android,"token":d["token"]})).await;
            if result.is_err() {
                update(|a| a.media.recording = None);
            }
            result?;
        }
        "media-finish" | "media-cancel" => {
            let send = action == "media-finish"
                && writable
                && update(|a| a.media.recording.take()) == Some((space.clone(), chat.clone()));
            if !send {
                update(|a| a.media.recording = None);
            }
            let sent = invoke(
                "$media-finish",
                json!({"send":send,"chat":chat,"space":space}),
            )
            .await?;
            if sent.is_string() {
                emit("sound", json!({}));
                refresh().await?;
                emit("bottom", json!({}));
            }
        }
        _ => {}
    }
    Ok(())
}
