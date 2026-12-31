use super::*;
#[cfg(target_os = "android")]
use crate::media_format::video_prepare;
#[cfg(windows)]
use crate::video_win::prepare as video_prepare;
use eframe::egui::ColorImage;
use mycel_core::mycel_proto::Preview;
use std::io::Write;

pub struct Media {
    pub name: String,
    pub size: u64,
    pub duration: u32,
    pub dims: Option<(u32, u32)>,
    pub preview: Option<Preview>,
    pub caption: String,
    pub played: Option<bool>,
    pub head: Option<usize>,
    pub tiles: Vec<usize>,
}
impl Media {
    pub(super) fn from_blob(
        blob: &BlobRef,
        caption: &Option<String>,
        played: Option<bool>,
    ) -> Self {
        Self {
            name: blob
                .name
                .as_deref()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
            size: blob.size,
            duration: blob.duration_ms.unwrap_or_default(),
            dims: blob.dims,
            preview: match &blob.preview {
                Some(Preview::Waveform(b)) => {
                    Some(Preview::Waveform(b.iter().take(128).copied().collect()))
                }
                Some(Preview::Frame(b)) if b.len() <= 128 * 1024 => blob.preview.clone(),
                Some(Preview::Blurhash(h)) if h.len() <= 200 && h.is_ascii() => {
                    blob.preview.clone()
                }
                _ => None,
            },
            caption: caption.clone().unwrap_or_default(),
            played,
            head: None,
            tiles: vec![],
        }
    }
}

/// A selected file is borrowed. Only app-owned clipboard or Android cache copies are removed.
pub struct Source {
    pub path: PathBuf,
    _temp: Option<tempfile::TempPath>,
    pub video_note: Option<u32>,
}
impl Source {
    #[cfg(not(target_os = "android"))]
    pub fn file(path: PathBuf) -> Self {
        Self {
            path,
            _temp: None,
            video_note: None,
        }
    }
    pub fn temporary(file: tempfile::TempPath) -> Self {
        Self {
            path: file.to_path_buf(),
            _temp: Some(file),
            video_note: None,
        }
    }
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    pub fn mime(&self) -> &'static str {
        crate::media_format::mime_of(
            &self
                .path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase(),
        )
    }
    pub fn kind(&self, original: bool) -> MediaKind {
        if self.video_note.is_some() {
            MediaKind::VideoNote
        } else if self.mime().starts_with("video/") {
            MediaKind::Video
        } else if !original && matches!(self.mime(), "image/png" | "image/jpeg" | "image/webp") {
            MediaKind::Photo
        } else {
            MediaKind::File
        }
    }
}
#[derive(Default)]
pub struct Batch {
    pub chat: Chat,
    pub files: Vec<Source>,
    pub original: bool,
    pub caption: String,
    pub reply: Option<Id>,
}

struct Prepared {
    kind: MediaKind,
    meta: BlobRef,
    temp: Option<tempfile::TempPath>,
}
fn prepare(
    src: PathBuf,
    name: String,
    mime: &'static str,
    kind: MediaKind,
    original: bool,
    duration: Option<u32>,
    folder: &Path,
) -> Result<Prepared> {
    let mut meta = BlobRef {
        hash: [0; 32],
        key: [0; 32],
        size: 0,
        mime: mime.into(),
        name: Some(name.clone()),
        preview: None,
        duration_ms: duration,
        dims: None,
    };
    let mut temp = None;
    if kind == MediaKind::Photo {
        let (w, h) = image::image_dimensions(&src)?;
        ensure!(
            u64::from(w) * u64::from(h) <= 50_000_000,
            "Фото слишком большое. Отправьте оригинал"
        );
        let photo = mycel_media::photo(&src)?;
        let mut f = tempfile::Builder::new()
            .suffix(".webp")
            .tempfile_in(folder)?;
        f.write_all(&photo.webp)?;
        temp = Some(f.into_temp_path());
        meta.mime = "image/webp".into();
        meta.name = Some(format!("{name}.webp"));
        meta.preview = Some(Preview::Blurhash(photo.blurhash));
        meta.dims = Some(photo.dims);
    }
    #[cfg(any(windows, target_os = "android"))]
    if kind == MediaKind::Video && !original {
        let tmp = tempfile::tempdir_in(folder)?;
        let out = tmp.path().join("clip.mp4");
        let poster = tmp.path().join("poster.jpg");
        if let Ok(format) = video_prepare(&src, &out, &poster) {
            let mut fields = format.split(',');
            let compressed = fields.next() == Some("c");
            meta.dims = fields
                .next()
                .and_then(|w| Some((w.parse().ok()?, fields.next()?.parse().ok()?)));
            meta.preview = fs::read(&poster)
                .ok()
                .and_then(|bytes| mycel_media::thumb(&bytes).ok())
                .filter(|v| v.len() <= 40000)
                .map(Preview::Frame);
            if compressed && out.is_file() {
                let target = tempfile::Builder::new()
                    .suffix(".mp4")
                    .tempfile_in(folder)?
                    .into_temp_path();
                fs::rename(&out, &target)?;
                temp = Some(target);
                meta.name = Some(format!("{name}.mp4"));
                meta.mime = "video/mp4".into();
            }
        }
    }
    Ok(Prepared { kind, meta, temp })
}

impl Batch {
    pub(super) async fn upload(&mut self, n: &Node, dir: PathBuf) -> Result<()> {
        ensure!(
            !self.files.is_empty() && self.files.len() <= 50,
            "Выберите от 1 до 50 файлов"
        );
        let original = self.original;
        fs::create_dir_all(&dir)?;
        self.files
            .sort_by_key(|s| s.kind(original) == MediaKind::File);
        let mut ready = Vec::new();
        // Validate the entire selection before publishing any event.
        for file in &self.files {
            ensure!(file.path.is_file(), "Нет файла {}", file.name());
            n.check_size(&file.path)?;
            let (src, name, mime, kind, duration, folder) = (
                file.path.clone(),
                file.name(),
                file.mime(),
                file.kind(original),
                file.video_note,
                dir.clone(),
            );
            let item = tokio::task::spawn_blocking(move || {
                prepare(src, name, mime, kind, original, duration, &folder)
            })
            .await??;
            if let Some(path) = &item.temp {
                n.check_size(path)?;
            }
            ready.push(item);
        }
        let count = ready
            .iter()
            .filter(|f| matches!(f.kind, MediaKind::Photo | MediaKind::Video))
            .count();
        let mut album = String::new();
        for (i, mut f) in ready.into_iter().enumerate() {
            if i < count && count.saturating_sub(i / 10 * 10) > 1 {
                if i % 10 == 0 {
                    album = mycel_core::new_album()?;
                }
                f.meta.set_album(&album);
            }
            let src = f.temp.as_deref().unwrap_or(&self.files[0].path);
            let caption = (!self.caption.trim().is_empty()).then(|| self.caption.trim().to_owned());
            n.send_media_reply(&self.chat, f.kind, src, f.meta, caption, self.reply)
                .await?;
            // If a later item fails, an explicit retry can only send the unsent suffix.
            self.files.remove(0);
            self.caption.clear();
            self.reply = None;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Load {
    Thumbnail(bool),
    Photo,
    Voice,
    Video,
}
pub enum Loaded {
    Thumb(Option<ColorImage>),
    Photo(ColorImage),
    Voice(PathBuf),
    Clip(PathBuf),
    Video,
}
pub(super) async fn load(n: &Node, id: Id, mode: Load, p: &Pipe) -> Result<Loaded> {
    let (_, e) = n.event(&id)?;
    let (kind, blob) = mycel_core::media(&e).context("Сообщение удалено")?;
    if let Load::Thumbnail(auto) = mode {
        ensure!(kind == MediaKind::Photo, "Это не фотография");
        if !(auto && (1..=10 << 20).contains(&blob.size))
            && !n.media_file(blob).is_file()
            && !n.has_blob(blob).await
        {
            return Ok(Loaded::Thumb(None));
        }
    }
    if kind == MediaKind::Photo || kind == MediaKind::Voice {
        ensure!(
            blob.size <= 64 << 20,
            "Для большого файла выберите сохранение"
        );
    }
    let mut previous = 0;
    n.fetch(blob, e.author_device, |bytes| {
        let percent = bytes
            .saturating_mul(100)
            .checked_div(blob.size)
            .unwrap_or_default()
            .min(100);
        if percent >= previous + 4 {
            previous = percent;
            p.send(Update::Progress(id, percent as u8));
        }
    })
    .await?;
    let src = n.media_path(blob).await?;
    match (mode, kind) {
        (Load::Voice, MediaKind::Voice) => Ok(Loaded::Voice(src)),
        (Load::Thumbnail(_), MediaKind::Photo) => Ok(Loaded::Thumb(Some(
            tokio::task::spawn_blocking(move || photo(&src, 420)).await??,
        ))),
        (Load::Photo, MediaKind::Photo) => Ok(Loaded::Photo(
            tokio::task::spawn_blocking(move || photo(&src, 2560)).await??,
        )),
        (Load::Video, MediaKind::Video | MediaKind::VideoNote) => {
            if blob.size <= 64 << 20
                && (kind == MediaKind::VideoNote || blob.mime_type().starts_with("video/webm"))
                && let Ok(f) = fs::File::open(&src)
                && let Ok(webm) = matroska_demuxer::MatroskaFile::open(f)
                && webm.tracks().iter().any(|t| t.codec_id() == "V_VP8")
                && webm.tracks().iter().any(|t| t.codec_id() == "A_OPUS")
            {
                return Ok(Loaded::Clip(src));
            }
            tokio::task::spawn_blocking(move || open_video(&src)).await??;
            Ok(Loaded::Video)
        }
        _ => anyhow::bail!("Тип вложения изменился"),
    }
}

fn open_video(src: &Path) -> Result<()> {
    use std::io::Read;
    let mut sig = [0u8; 12];
    fs::File::open(src)?.read_exact(&mut sig)?;
    let ext = src
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    ensure!(
        match ext.as_str() {
            "mp4" | "m4v" | "mov" => &sig[4..8] == b"ftyp",
            "webm" | "mkv" => sig[..4] == [0x1a, 0x45, 0xdf, 0xa3],
            _ => false,
        },
        "Неподдерживаемый формат. Можно сохранить файл отдельно"
    );
    #[cfg(windows)]
    {
        let file = windows::Storage::StorageFile::GetFileFromPathAsync(
            &windows::core::HSTRING::from(src.as_os_str()),
        )?
        .join()?;
        ensure!(
            windows::System::Launcher::LaunchFileAsync(&file)?.join()?,
            "Нет приложения для воспроизведения видео"
        );
    }
    #[cfg(target_os = "android")]
    crate::android::open_video(src).map_err(anyhow::Error::msg)?;
    #[cfg(not(any(windows, target_os = "android")))]
    std::process::Command::new("xdg-open").arg(src).spawn()?;
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn album_stages_before_sending_and_keeps_reply_and_originals() {
        let dir = tempfile::tempdir().unwrap();
        let login = Login {
            root: dir.path().to_path_buf(),
            network: None,
            id: None,
            name: "album".into(),
            password: Zeroizing::new("x".into()),
            remember: false,
            invite: String::new(),
            credentials: Default::default(),
        };
        let session = login.open().await.unwrap();
        let n = &session.node;
        let quote = n.send_text(&None, "история <тест> &", None).unwrap();
        let path = dir.path().join("photo.png");
        image::RgbaImage::from_pixel(48, 24, image::Rgba([1, 50, 128, 255]))
            .save(&path)
            .unwrap();
        let file = dir.path().join("note.txt");
        let mut batch = Batch {
            caption: "Подпись".into(),
            reply: Some(quote.id),
            files: vec![
                Source::file(file.clone()),
                Source::file(path.clone()),
                Source::file(path.clone()),
            ],
            ..Default::default()
        };
        let tmp = dir.path().join("tmp");
        assert!(batch.upload(n, tmp.clone()).await.is_err());
        let index = list(dir.path()).unwrap();
        let snapshot = || inbox(n, index.space(&session.id).unwrap(), false).unwrap();
        assert_eq!(snapshot().rows[0].messages.len(), 1);
        fs::write(&file, b"local text").unwrap();
        batch.upload(n, tmp.clone()).await.unwrap();
        assert!(batch.files.is_empty() && path.exists() && file.exists());
        assert!(batch.upload(n, tmp).await.is_err());
        let data = snapshot();
        let messages = &data.rows[0].messages;
        assert_eq!(messages.len(), 4);
        let first = messages[1].media.as_ref().unwrap();
        assert_eq!(first.tiles, vec![2]);
        assert_eq!(first.dims, Some((48, 24)));
        assert_eq!(messages[1].reply, Some(quote.id));
        assert_eq!(first.caption, "Подпись");
        assert_eq!(messages[2].media.as_ref().unwrap().head, Some(1));
        assert!(messages[2].reply.is_none());
        assert_eq!(messages[3].attachment, Some(MediaKind::File));
        let html = dir.path().join("chat.html");
        let job = archive::Job::Write(archive::Pick::Html(None), fs::File::create(&html).unwrap());
        archive::run(job, dir.path(), Some(&session)).await.unwrap();
        let doc = fs::read_to_string(html).unwrap();
        assert_eq!(doc.matches("base64,").count(), 3);
        assert!(doc.contains("base64,bG9jYWwgdGV4dA=="));
        assert!(doc.contains("история &lt;тест&gt; &amp;"));
        n.close().await;
    }
}
