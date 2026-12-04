//! Windows: poster and 720p re-encode of a video before sending, like Video.kt on Android.
//! WinRT MediaTranscoder (Media Foundation underneath), so no ffmpeg ships with the app.
use std::path::Path;
use windows::{
    Media::MediaProperties::{MediaEncodingProfile, VideoEncodingQuality},
    Media::Transcoding::MediaTranscoder,
    Storage::{
        CreationCollisionOption, FileProperties::ThumbnailMode, StorageFile, StorageFolder,
        Streams::DataReader,
    },
    core::HSTRING,
};

/// "c,W,H" (re-encoded into `to`) or "o,W,H" (send the original); the poster goes to `poster`.
/// `Err` means nothing usable: the caller sends the file as is.
pub fn prepare(from: &Path, to: &Path, poster: &Path) -> Result<String, String> {
    run(from, to, poster).map_err(|e| e.to_string())
}

fn run(from: &Path, to: &Path, poster: &Path) -> windows::core::Result<String> {
    let src = StorageFile::GetFileFromPathAsync(&HSTRING::from(from.as_os_str()))?.join()?;
    let p = src.Properties()?.GetVideoPropertiesAsync()?.join()?;
    let (w, h) = (p.Width()?, p.Height()?);
    // Best effort: a missing poster only means no blurhash preview.
    let _ = save_poster(&src, poster);
    let mp4 = from
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    // Already small (720p class) and mp4: re-encoding would only lose quality.
    if mp4 && w.min(h) <= 720 && w.max(h) <= 1280 {
        return Ok(format!("o,{w},{h}"));
    }
    let dir = to.parent().unwrap_or(Path::new("."));
    let name = to.file_name().unwrap_or_default();
    let out = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(dir.as_os_str()))?
        .join()?
        .CreateFileAsync(
            &HSTRING::from(name),
            CreationCollisionOption::ReplaceExisting,
        )?
        .join()?;
    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
    let prep = MediaTranscoder::new()?
        .PrepareFileTranscodeAsync(&src, &out, &profile)?
        .join()?;
    if !prep.CanTranscode()? {
        return Ok(format!("o,{w},{h}"));
    }
    prep.TranscodeAsync()?.join()?;
    let (ow, oh) = {
        let q = out.Properties()?.GetVideoPropertiesAsync()?.join()?;
        (q.Width()?, q.Height()?)
    };
    // Not smaller: keep the original.
    if std::fs::metadata(to).map_or(true, |o| {
        o.len() >= std::fs::metadata(from).map_or(0, |s| s.len())
    }) {
        return Ok(format!("o,{w},{h}"));
    }
    Ok(format!("c,{ow},{oh}"))
}

fn save_poster(src: &StorageFile, to: &Path) -> windows::core::Result<()> {
    let t = src
        .GetThumbnailAsyncOverloadDefaultOptions(ThumbnailMode::VideosView, 640)?
        .join()?;
    let r = DataReader::CreateDataReader(&t.GetInputStreamAt(0)?)?;
    let n = t.Size()? as u32;
    r.LoadAsync(n)?.join()?;
    let mut buf = vec![0u8; n as usize];
    r.ReadBytes(&mut buf)?;
    std::fs::write(to, buf)
        .map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))
}
