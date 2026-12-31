use crate::vault;
#[cfg(target_os = "android")]
pub(crate) fn remove_notification(space: &str, message: &str) {
    let _ = vault::with_class("org.mycel.app.Push", |env, class, ctx| {
        use jni::objects::{JObject, JValue};
        let space = JObject::from(env.new_string(space)?);
        let message = JObject::from(env.new_string(message)?);
        env.call_static_method(
            class,
            "removeMessage",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(ctx),
                JValue::Object(&space),
                JValue::Object(&message),
            ],
        )?;
        Ok(())
    });
}

#[cfg(target_os = "android")]
pub(crate) fn clear_chat_notifications(space: &str, chat: &str) {
    let _ = vault::with_class("org.mycel.app.Push", |env, class, ctx| {
        use jni::objects::{JObject, JValue};
        let space = JObject::from(env.new_string(space)?);
        let chat = JObject::from(env.new_string(chat)?);
        env.call_static_method(
            class,
            "clearChat",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(ctx),
                JValue::Object(&space),
                JValue::Object(&chat),
            ],
        )?;
        Ok(())
    });
}
