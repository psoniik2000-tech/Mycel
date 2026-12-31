pub(crate) fn first_url(text: &str) -> Option<String> {
    let w = text
        .split_whitespace()
        .find(|w| w.starts_with("http://") || w.starts_with("https://"))?;
    Some(w.trim_end_matches(['.', ',', ')', '!', '?', ';']).into())
}

pub(crate) async fn fetch_preview(url: &str) -> Option<mycel_core::LinkPreview> {
    let page = mycel_core::preview::fetch_page(url).await.ok()?;
    if page.title.is_empty() && page.desc.is_empty() {
        return None;
    }
    let image = match page.image {
        Some(i) => match mycel_core::preview::fetch_bytes(&i, 2_000_000).await {
            Ok((_, b)) => mycel_media::thumb(&b).ok().filter(|t| t.len() <= 40_000),
            Err(_) => None,
        },
        None => None,
    };
    Some(mycel_core::LinkPreview {
        url: url.into(),
        title: page.title,
        desc: page.desc,
        image,
    })
}
