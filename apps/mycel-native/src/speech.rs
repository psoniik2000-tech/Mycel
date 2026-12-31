//! Offline voice notes. Downloads always require an explicit action, even in automatic mode.
use crate::{
    model::{Id, Pipe, Session, Update},
    recognizer, voice,
};
use anyhow::{Context, Result, ensure};
use mycel_core::mycel_proto::MediaKind;

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Model {
    #[default]
    Auto,
    Fast,
    Accurate,
}
impl Model {
    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Fast => "fast",
            Self::Accurate => "accurate",
        }
    }
}

pub enum Job {
    Download(Model),
    Delete,
    Note(Id, Model, bool),
}
pub enum Progress {
    Download(u64, u64),
    Note(String, i32),
    Done(Result<()>),
}
pub fn key(id: &Id) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn execute(s: &Session, job: Job, pipe: &Pipe) -> Result<()> {
    let dir = s.root.join("stt");
    let p = pipe.clone();
    match job {
        Job::Download(model) => {
            let percent = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX));
            recognizer::download(&dir, model.key(), move |done, total| {
                let current = done.saturating_mul(100) / total.max(1);
                if current != percent.swap(current, std::sync::atomic::Ordering::Relaxed) {
                    p.send(Update::Speech(Progress::Download(done, total)));
                }
            })
            .await
            .map_err(anyhow::Error::msg)?;
        }
        Job::Delete => {
            tokio::task::spawn_blocking(move || recognizer::remove_models(&dir))
                .await?
                .map_err(anyhow::Error::msg)?;
        }
        Job::Note(id, model, automatic) => {
            let n = &s.node;
            let key = key(&id);
            if n.transcript(&key)?.is_some() {
                return Ok(());
            }
            ensure!(
                recognizer::ready(&dir, model.key()),
                "Скачайте модель в настройках расшифровки"
            );
            let (_, event) = n.event(&id)?;
            let (kind, blob) = mycel_core::media(&event).context("Голосовое недоступно")?;
            ensure!(
                kind == MediaKind::Voice && blob.size <= 64 * 1024 * 1024,
                "Запись не подходит для расшифровки"
            );
            if automatic {
                if !n.has_blob(blob).await {
                    return Ok(());
                }
            } else {
                n.fetch(blob, event.author_device, |_| {}).await?;
            }
            let path = n.media_path(blob).await?;
            let text = tokio::task::spawn_blocking(move || -> Result<_> {
                let pcm = voice::decode_note(&path)?;
                recognizer::run(&dir, model.key(), &pcm, move |text, pct| {
                    p.send(Update::Speech(Progress::Note(text.trim().to_owned(), pct)));
                })
                .map_err(anyhow::Error::msg)
            })
            .await??;
            ensure!(!text.trim().is_empty(), "Не удалось распознать речь");
            n.set_transcript(&key, text.trim())?;
        }
    }
    Ok(())
}
