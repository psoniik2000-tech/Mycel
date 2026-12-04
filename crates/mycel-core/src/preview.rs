//! Link previews: only the sender fetches the page (and its picture); receivers read the event.

use super::tls_client;
use anyhow::{Result, bail};
use std::time::Duration;

pub struct Page {
    pub title: String,
    pub desc: String,
    /// Absolute URL of the preview picture.
    pub image: Option<String>,
}

/// At most `max` bytes of a body.
pub async fn fetch_bytes(url: &str, max: usize) -> Result<(String, Vec<u8>)> {
    let u = reqwest::Url::parse(url)?;
    if !matches!(u.scheme(), "http" | "https") {
        bail!("not http");
    }
    let mut r = tls_client(Duration::from_secs(8))?
        .get(u)
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (compatible; Mycel)",
        )
        .send()
        .await?
        .error_for_status()?;
    let kind = r
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let mut body = vec![];
    while let Some(c) = r.chunk().await? {
        body.extend_from_slice(&c);
        if body.len() >= max {
            body.truncate(max);
            break;
        }
    }
    Ok((kind, body))
}

pub async fn fetch_page(url: &str) -> Result<Page> {
    let (kind, body) = fetch_bytes(url, 300_000).await?;
    if !kind.contains("html") {
        bail!("not a page");
    }
    let mut page = parse(&String::from_utf8_lossy(&body));
    page.image = page
        .image
        .and_then(|i| reqwest::Url::parse(url).ok()?.join(&i).ok())
        .map(String::from);
    Ok(page)
}

fn entities(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The value of attribute `name` inside one tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    let low = tag.to_lowercase();
    let mut from = 0;
    while let Some(i) = low[from..].find(name) {
        let at = from + i;
        let after = tag[at + name.len()..].trim_start();
        if low[..at].ends_with(|c: char| c.is_whitespace()) && after.starts_with('=') {
            let v = after[1..].trim_start();
            let q = v.chars().next()?;
            return if q == '"' || q == '\'' {
                Some(entities(v[1..].split(q).next()?))
            } else {
                Some(entities(
                    v.split(|c: char| c.is_whitespace() || c == '>').next()?,
                ))
            };
        }
        from = at + name.len();
    }
    None
}

fn parse(html: &str) -> Page {
    let low = html.to_lowercase();
    let (mut title, mut desc, mut image) = (None, None, None);
    let mut plain_desc = None;
    let mut at = 0;
    while let Some(i) = low[at..].find("<meta") {
        let start = at + i;
        let end = low[start..].find('>').map_or(low.len(), |e| start + e);
        let tag = &html[start..end];
        let key = attr(tag, "property")
            .or_else(|| attr(tag, "name"))
            .unwrap_or_default()
            .to_lowercase();
        let val = attr(tag, "content");
        match key.as_str() {
            "og:title" => title = val,
            "og:description" => desc = val,
            "description" => plain_desc = val,
            "og:image" => image = image.or(val),
            _ => {}
        }
        at = end;
    }
    if title.is_none() {
        title = low.find("<title").and_then(|s| {
            let s = low[s..].find('>')? + s + 1;
            let e = low[s..].find("</title")? + s;
            Some(entities(html[s..e].trim()))
        });
    }
    let cut = |s: String, n: usize| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(n)
            .collect::<String>()
    };
    Page {
        title: cut(title.unwrap_or_default(), 120),
        desc: cut(desc.or(plain_desc).unwrap_or_default(), 240),
        image,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_open_graph() {
        let p = super::parse(
            r#"<html><head><title>Plain</title><meta property="og:title" content="A &amp; B"><meta name='description' content='plain d'><meta content="/i.png" property="og:image"></head>"#,
        );
        assert_eq!(
            (p.title.as_str(), p.desc.as_str(), p.image.as_deref()),
            ("A & B", "plain d", Some("/i.png"))
        );
    }
}
