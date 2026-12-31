#[cfg(target_os = "android")]
use std::path::Path;

pub(crate) fn mime_of(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Android: poster + re-encode through Video.kt; "c,W,H" / "o,W,H" (see there).
#[cfg(target_os = "android")]
pub(crate) fn video_prepare(from: &Path, to: &Path, poster: &Path) -> Result<String, String> {
    crate::vault::with_class("org.mycel.app.Video", |env, class, ctx| {
        use jni::objects::{JObject, JString, JValue};
        let s = [from, to, poster]
            .map(|p| env.new_string(p.to_string_lossy()).map(JObject::from))
            .into_iter()
            .collect::<jni::errors::Result<Vec<_>>>()?;
        let r = env
            .call_static_method(
                class,
                "prepare",
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[
                    JValue::Object(ctx),
                    JValue::Object(&s[0]),
                    JValue::Object(&s[1]),
                    JValue::Object(&s[2]),
                ],
            )?
            .l()?;
        Ok(String::from(env.get_string(&JString::from(r))?))
    })
}
