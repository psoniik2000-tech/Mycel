use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
#[path = "win_popup.rs"]
mod win_popup;

pub(super) fn show(
    app: &AppHandle,
    space: &str,
    chat: &str,
    message: &str,
    title: &str,
    body: &str,
    sound: bool,
) {
    let handle = app.clone();
    let route = message_route(space, chat, message);
    let chat = format!("{space}/{chat}");
    let (message, title, body) = (message.to_owned(), title.to_owned(), body.to_owned());
    let _ = app.run_on_main_thread(move || {
        let id = handle.config().identifier.clone();
        let fallback = handle.clone();
        win_popup::notify(
            &id,
            chat,
            message,
            title,
            body,
            sound,
            move || {
                super::show_main(&handle);
                let _ = handle.emit("deep-link://new-url", [route]);
            },
            move |title, body| {
                let _ = fallback
                    .notification()
                    .builder()
                    .title(title)
                    .body(body)
                    .show();
            },
        );
    });
}

pub(super) fn dismiss(app: &AppHandle, chat: String, message: Option<String>) {
    let _ = app.run_on_main_thread(move || win_popup::dismiss(Some(chat), message));
}

fn message_route(space: &str, chat: &str, message: &str) -> String {
    format!("mycel://notification?space={space}&chat={chat}&message={message}")
}

#[test]
fn notification_keeps_group_chat_link() {
    assert_eq!(
        message_route("main", "", "abc"),
        "mycel://notification?space=main&chat=&message=abc"
    );
}
