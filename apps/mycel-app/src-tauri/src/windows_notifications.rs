use tauri::AppHandle;
use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::Notifications::{ToastNotification, ToastNotificationManager},
    core::{HSTRING, h},
};

pub(super) fn show(
    app: &AppHandle,
    space: &str,
    chat: &str,
    message: &str,
    title: &str,
    body: &str,
) {
    let id = HSTRING::from(&app.config().identifier);
    let result = toast_xml(space, chat, message, title, body).and_then(|xml| {
        ToastNotificationManager::CreateToastNotifierWithId(&id)?
            .Show(&ToastNotification::CreateToastNotification(&xml)?)
    });
    if let Err(error) = result {
        eprintln!("Windows notification: {error}");
    }
}

fn toast_xml(
    space: &str,
    chat: &str,
    message: &str,
    title: &str,
    body: &str,
) -> windows::core::Result<XmlDocument> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(h!(
        r#"<toast activationType="protocol"><visual><binding template="ToastGeneric"/></visual></toast>"#
    ))?;
    // Protocol activation also works when the toast has moved to Notification Center.
    xml.DocumentElement()?.SetAttribute(
        h!("launch"),
        &HSTRING::from(format!(
            "mycel://notification?space={space}&chat={chat}&message={message}"
        )),
    )?;
    let binding = xml.GetElementsByTagName(h!("binding"))?.Item(0)?;
    for value in [title, body] {
        let text = xml.CreateElement(h!("text"))?;
        let value = value.replace(
            |c: char| matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}'),
            "�",
        );
        text.AppendChild(&xml.CreateTextNode(&HSTRING::from(value))?)?;
        binding.AppendChild(&text)?;
    }
    Ok(xml)
}

#[test]
fn notification_keeps_group_chat_link_and_treats_messages_as_text() {
    let xml = toast_xml("main", "", "abc", "A & B", "<action>📷\0").unwrap();
    let toast = xml.DocumentElement().unwrap();
    assert_eq!(
        toast.GetAttribute(h!("activationType")).unwrap(),
        "protocol"
    );
    assert_eq!(
        toast.GetAttribute(h!("launch")).unwrap(),
        "mycel://notification?space=main&chat=&message=abc"
    );
    let texts = xml.GetElementsByTagName(h!("text")).unwrap();
    assert_eq!(texts.Length().unwrap(), 2);
    assert_eq!(texts.Item(0).unwrap().InnerText().unwrap(), "A & B");
    assert_eq!(texts.Item(1).unwrap().InnerText().unwrap(), "<action>📷�");
}
