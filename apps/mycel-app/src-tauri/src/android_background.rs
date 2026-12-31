//! A wake-up without a visible activity uses the same Rust logic in both clients.
use super::*;

pub(crate) static PROFILE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A push came and no node lives in this process (Push.kt): opens the last space with its remembered
/// password, pulls the mailbox (which sends the Delivered receipts) and closes. Returns space, chat,
/// message id, title, body for Push.kt. Empty title and body remove that message's notification.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_org_mycel_app_Push_pull<'l>(
    mut env: jni::JNIEnv<'l>,
    _cls: jni::objects::JClass<'l>,
    ctx: jni::objects::JObject<'l>,
    root: jni::objects::JString<'l>,
    cache: jni::objects::JString<'l>,
) -> jni::sys::jboolean {
    let res = (|| {
        use jni::objects::JValue;
        let root = PathBuf::from(String::from(env.get_string(&root).ok()?));
        let cache = String::from(env.get_string(&cache).ok()?);
        tmpdir(cache);
        let _guard = PROFILE.try_lock().ok()?;
        let list = bg_list(&root)?;
        let id = list.last.clone()?;
        if list.space(&id)?.archive_only {
            return None;
        }
        let pw = zeroize::Zeroizing::new(vault::load_in(&mut env, &root, &id)?);
        Some(bg_block_on(pull(
            &root,
            &id,
            &pw,
            &list,
            |chat, message, title, text| {
                let result = env.with_local_frame(8, |env| {
                let space = env.new_string(&id)?;
                let chat = env.new_string(chat)?;
                let message = env.new_string(message)?;
                let title = env.new_string(title)?;
                let text = env.new_string(text)?;
                env.call_static_method(
                    "org/mycel/app/Push",
                    "reportPulled",
                    "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
                    &[JValue::Object(&ctx), JValue::Object(&space), JValue::Object(&chat),
                      JValue::Object(&message), JValue::Object(&title), JValue::Object(&text)],
                )?;
                Ok::<_, jni::errors::Error>(())
            });
                if result.is_err() {
                    let _ = env.exception_clear();
                }
                result.is_ok()
            },
        )))
    })();
    if res.is_none() {
        let _ = env.exception_clear();
    }
    u8::from(res.unwrap_or(false))
}

#[cfg(target_os = "android")]
fn tmpdir(cache: String) {
    if std::env::var_os("TMPDIR").is_none() {
        // SAFETY: as in `run`: core reads it only once a node is open.
        unsafe { std::env::set_var("TMPDIR", cache) };
    }
}

/// A space opened without UI (a push or a notification button with no node in this process).
#[cfg(target_os = "android")]
async fn open_bg(
    root: &Path,
    id: &str,
    pw: &str,
    list: &spaces::List,
    end: tokio::time::Instant,
) -> Option<(Arc<Node>, tokio::sync::mpsc::Receiver<Event>)> {
    if !spaces::dir(root, id).join("mycel.db").is_file() {
        return None;
    }
    let opts = Opts {
        n0: list.n0,
        extra_relays: list.relays.clone(),
        mailbox: list.mailbox.clone(),
        ..Default::default()
    };
    let (node, rx) = tokio::time::timeout_at(end, Node::open(&spaces::dir(root, id), pw, &opts))
        .await
        .ok()?
        .ok()?;
    if let Ok(t) = std::fs::read_to_string(root.join("push_token")) {
        node.set_push_token(t.trim().to_string());
    }
    node.set_push_notify(root.join("push_notify").exists());
    Some((node, rx))
}

/// A bounded mailbox pull for Android's background worker. Report events as they arrive.
#[cfg(target_os = "android")]
async fn pull(
    root: &Path,
    id: &str,
    pw: &str,
    list: &spaces::List,
    mut report: impl FnMut(&str, &str, &str, &str) -> bool,
) -> bool {
    use tokio::time::{Duration, Instant, sleep_until};
    let end = Instant::now() + Duration::from_secs(8);
    let Some((node, mut rx)) = open_bg(root, id, pw, list, end).await else {
        return false;
    };
    let mut notified = false;
    // Something of a muted chat came: no content-free notice for it either.
    let mut muted = false;
    let done = {
        let sync = node.sync_now();
        let quiet = sleep_until(end);
        tokio::pin!(sync, quiet);
        let mut polled = None;
        loop {
            tokio::select! {
                // Drain events while mailboxes are checked. A slow mirror can use the entire
                // deadline even though a fast one already delivered and stored the message.
                result = &mut sync, if polled.is_none() => {
                    polled = Some(result);
                    quiet.as_mut().reset(end.min(Instant::now() + Duration::from_secs(2)));
                }
                Some(ev) = rx.recv() => {
                    if let Some(message) = removed_notification(&node, &ev) {
                        notified |= report("", &message, "", "");
                        continue;
                    }
                    let Ok((chat, _)) = node.event(&ev.id) else {
                        continue;
                    };
                    if is_call_offer(&ev) && (!fresh_call(&ev) || node.call_busy().await) {
                        continue;
                    }
                    if let Some((title, body)) = note(&node, &ev, &chat) {
                        if bg_muted(root,id,&chat,&node,&ev)
                        {
                            muted = true;
                        } else {
                            notified |= report(&chat_id(&chat), &event_notification_id(&ev), &title, &body);
                        }
                    }
                }
                _ = &mut quiet => break,
            }
        }
        polled.unwrap_or(false)
    };
    node.close().await;
    done || muted || notified
}

/// A notification's Reply (`text`) or Read (`text` null) button (Push.kt): through the node open in
/// this process, else the space is opened without UI as in `Push_pull`, given a moment to post, closed.
/// 0 → it failed.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_org_mycel_app_Push_act<'l>(
    mut env: jni::JNIEnv<'l>,
    _cls: jni::objects::JClass<'l>,
    root: jni::objects::JString<'l>,
    cache: jni::objects::JString<'l>,
    space: jni::objects::JString<'l>,
    chat: jni::objects::JString<'l>,
    message: jni::objects::JString<'l>,
    text: jni::objects::JString<'l>,
) -> u8 {
    use tokio::time::{Duration, Instant, sleep, timeout_at};
    let res = (|| {
        let mut get = |s: &jni::objects::JString| env.get_string(s).ok().map(String::from);
        let (root, cache, space, chat, message) = (
            get(&root)?,
            get(&cache)?,
            get(&space)?,
            get(&chat)?,
            get(&message)?,
        );
        let text = if text.is_null() {
            None
        } else {
            Some(get(&text)?)
        };
        let act = |n: &Node| {
            let c = chat_of(n, &chat).ok()?;
            match &text {
                Some(t) => {
                    let id = unhex(&message).ok()?;
                    let (event_chat, ev) = n.event(&id).ok()?;
                    if event_chat != c
                        || !matches!(
                            ev.body.msg(),
                            EventBody::Text { .. }
                                | EventBody::Media { .. }
                                | EventBody::Poll { .. }
                        )
                    {
                        return None;
                    }
                    n.send_text(&c, t, Some(id)).map(|_| ())
                }
                None => n.mark_read(&c),
            }
            .ok()
        };
        // Sending posts to the mailbox with tokio::spawn: run inside the runtime.
        let live = bg_live();
        if let Some((n, _)) = live.filter(|(_, id)| *id == space) {
            return bg_block_on(async { act(&n) });
        }
        tmpdir(cache);
        let root = PathBuf::from(root);
        let _guard = PROFILE.try_lock().ok()?;
        let list = bg_list(&root)?;
        if list.space(&space)?.archive_only {
            return None;
        }
        let pw = zeroize::Zeroizing::new(vault::load_in(&mut env, &root, &space)?);
        bg_block_on(async {
            // The BroadcastReceiver must finish quickly even when the mailbox is slow.
            let end = Instant::now() + Duration::from_secs(6);
            let (node, _rx) = open_bg(&root, &space, &pw, &list, end).await?;
            if text.is_none() {
                let sync_end = end.min(Instant::now() + Duration::from_secs(2));
                let _ = timeout_at(sync_end, node.sync_now()).await;
            }
            let r = act(&node);
            // Peers online get it at once; the mailbox post runs in the background.
            sleep(Duration::from_secs(2)).await;
            node.close().await;
            r
        })
    })();
    if res.is_none() {
        let _ = env.exception_clear();
    }
    res.is_some() as u8
}
