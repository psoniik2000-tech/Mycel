//! A single native entry point for user-initiated web links. Don't expose an
//! arbitrary URL, file or process opener to the WebView.
use super::R;
use tauri::Url;

pub(super) fn checked(input: &str) -> R<Url> {
    let invalid = || "Недопустимая ссылка".to_string();
    let bytes = input.as_bytes();
    if bytes.len() > 8192
        || bytes.iter().enumerate().any(|(i, b)| {
            *b == b'%'
                && !bytes
                    .get(i + 1..i + 3)
                    .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        })
        || input.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '\\' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(invalid());
    }
    let (scheme, rest) = input.split_once("://").ok_or_else(invalid)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if !["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
        || authority.is_empty()
        || authority.contains('@')
    {
        return Err(invalid());
    }
    let url = Url::parse(input).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || url
            .host_str()
            .is_some_and(|h| h.starts_with('.') || h.contains(".."))
        || url.as_str().len() > 8192
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::checked;
    #[test]
    fn only_normal_http_and_https_go_to_the_os() {
        for good in [
            "https://example.org/a_(b)?id=обзор#one",
            "HTTP://example.org:8080/?mail=a@b",
            "https://пример.рф/страница",
            "http://[::1]:1420/",
        ] {
            assert!(checked(good).is_ok(), "{good}");
        }
        for bad in [
            "javascript:alert(1)",
            "file:///a",
            "mycel://join/test",
            "intent://example.org",
            "data:text/html,x",
            "https:///x",
            "https://",
            "http://?x",
            "http://exa mple.org",
            "http://x\n.com",
            "https://example.org\\@other.org",
            "https://alice:x@example.org",
            "https://trusted.example@other.org",
            "https://@bad.org",
            "https://site.org:65537",
            "https://example.org/%gg",
            "https://example.org/unfinished%",
            "https://not..a.host",
            "https://.",
            "https://example.org/\u{202e}file",
        ] {
            assert!(checked(bad).is_err(), "{bad}");
        }
        assert!(checked(&format!("https://example.org/{}", "a".repeat(8192))).is_err());
    }
}
