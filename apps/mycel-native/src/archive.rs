//! The 0.6 backup format contains messages and media, never a live device identity.
use super::*;
use mycel_core::{backup, dir};
use std::io::{BufWriter, Write};

pub const PHRASE: &str = "recovery-phrase";
pub type Secret = Zeroizing<String>;
#[cfg(target_os = "android")]
pub type ImportFile = std::sync::Arc<tempfile::TempPath>;
#[cfg(not(target_os = "android"))]
pub type ImportFile = PathBuf;
pub enum Pick {
    Save { key: Secret, media: bool, all: bool },
    Restore,
    Html(Chat),
}
impl Pick {
    pub fn filename(&self) -> &'static str {
        match self {
            Self::Save { .. } => "Mycel.mycelbak",
            Self::Restore => "",
            Self::Html(_) => "Mycel.html",
        }
    }
}
pub enum Job {
    #[cfg(target_os = "android")]
    Selected(ImportFile),
    Write(Pick, fs::File),
    Import(Secret, ImportFile),
    Upload(String),
    Download(String, Secret),
    #[cfg(target_os = "android")]
    Cancelled,
}
pub enum Outcome {
    #[cfg(target_os = "android")]
    Selected(ImportFile),
    Saved(String),
    Added(String),
    #[cfg(target_os = "android")]
    Cancelled,
}

fn server(addr: &str) -> Result<String> {
    let mut list = account::addresses(addr, false)?;
    ensure!(list.len() == 1, "Выберите один сервер копии");
    Ok(list.remove(0))
}

pub async fn run(job: Job, root: &Path, session: Option<&Session>) -> Result<Outcome> {
    let root = root.to_path_buf();
    match job {
        #[cfg(target_os = "android")]
        Job::Cancelled => Ok(Outcome::Cancelled),
        #[cfg(target_os = "android")]
        Job::Selected(file) => Ok(Outcome::Selected(file)),
        Job::Import(key, path) => {
            tokio::task::spawn_blocking(move || import(&root, &key, &path)).await?
        }
        Job::Download(address, words) => {
            let phrase =
                Secret::new(backup::phrase(&words).context("Проверьте все 24 слова и их порядок")?);
            let bytes = dir::history::download(&server(&address)?, &phrase)
                .await
                .context("Не удалось получить текстовую копию")?;
            tokio::task::spawn_blocking(move || {
                let temp = tempfile::tempdir_in(&root)?;
                let file = temp.path().join("archive");
                fs::write(&file, bytes)?;
                import(&root, &phrase, &file)
            })
            .await?
        }
        Job::Upload(addr) => {
            let s = session.context("Откройте профиль")?;
            ensure!(
                !s.readonly,
                "Для сохранения текста откройте действующий профиль"
            );
            let address = server(&addr)?;
            let phrase = Secret::new(
                vault::load(&root, PHRASE).context("Сначала сохраните фразу восстановления")?,
            );
            let key = phrase.clone();
            let id = s.id.clone();
            let pw = s.secret.lock().unwrap().clone();
            let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
                let l = list(&root)?;
                let space = l.space(&id).context("Нет профиля")?;
                let temp = tempfile::tempdir_in(&root)?;
                let path = temp.path().join("text");
                backup::write_text(&path, &key, (&space.name, &spaces::dir(&root, &id), &pw))?;
                ensure!(
                    fs::metadata(&path)?.len() <= dir::history::MAX_ARCHIVE as u64,
                    "Текстовая копия больше 16 МБ"
                );
                Ok(fs::read(path)?)
            })
            .await??;
            s.node.upload_text_archive(&address, &phrase, bytes).await?;
            Ok(Outcome::Saved(
                "Зашифрованный текст сохранён на сервере".into(),
            ))
        }
        Job::Write(pick, mut dest) => {
            let s = session.context("Откройте профиль")?;
            let id = s.id.clone();
            let pw = s.secret.lock().unwrap().clone();
            let node = s.node.clone();
            tokio::task::spawn_blocking(move || {
                let l = list(&root)?;
                let info = match pick {
                    Pick::Save { key, media, all } => {
                        ensure!(!key.is_empty(), "Введите пароль резервной копии");
                        let mut included = vec![];
                        let mut skipped = vec![];
                        for space in &l.spaces {
                            let password = if space.id == id {
                                Some(pw.clone())
                            } else if all {
                                vault::load(&root, &space.id).map(Secret::new)
                            } else {
                                continue;
                            };
                            if let Some(password) = password {
                                included.push((
                                    space.name.clone(),
                                    spaces::dir(&root, &space.id),
                                    password,
                                ));
                            } else {
                                skipped.push(space.name.as_str());
                            }
                        }
                        let refs: Vec<_> = included
                            .iter()
                            .map(|(name, dir, pw)| (name.as_str(), dir.as_path(), pw.as_str()))
                            .collect();
                        ensure!(!refs.is_empty(), "Нет доступных профилей");
                        let temp = tempfile::tempdir_in(&root)?;
                        let path = temp.path().join("backup");
                        backup::write(&path, &key, &refs, media)?;
                        std::io::copy(&mut fs::File::open(&path)?, &mut dest)?;
                        let mut status = format!("Копия сохранена · профилей {}", refs.len());
                        if !skipped.is_empty() {
                            status += &format!(
                                " · без сохранённого пароля пропущены {}",
                                skipped.join(", ")
                            );
                        }
                        status
                    }
                    Pick::Html(chat) => {
                        let data = inbox(&node, l.space(&id).context("Нет профиля")?, true)?;
                        let row = data
                            .rows
                            .iter()
                            .find(|r| r.chat == chat)
                            .context("Переписка не найдена")?;
                        html(&mut dest, &node, row)?;
                        "Переписка экспортирована в HTML".into()
                    }
                    Pick::Restore => anyhow::bail!("Неверное назначение файла"),
                };
                dest.sync_all()?;
                Ok(Outcome::Saved(info))
            })
            .await?
        }
    }
}

fn import(root: &Path, key: &str, path: &Path) -> Result<Outcome> {
    ensure!(!key.is_empty(), "Введите пароль копии");
    let temp = tempfile::tempdir_in(root)?;
    let mut staged = vec![];
    let names = backup::restore(path, key, key, |_| {
        let id = format!("{}-{}", spaces::new_id(), staged.len());
        let d = temp.path().join(&id);
        staged.push(id);
        Ok(d)
    })
    .map_err(|e| {
        if e.to_string() == backup::BAD_PASSWORD {
            anyhow::anyhow!("Проверьте пароль или фразу копии")
        } else {
            e
        }
    })?;
    ensure!(
        !names.is_empty() && names.len() == staged.len(),
        "Копия не содержит профилей"
    );
    let mut l = list(root)?;
    for id in &staged {
        ensure!(
            !spaces::dir(root, id).try_exists()?,
            "Такой профиль уже существует"
        );
        existing(&temp.path().join(id))?;
    }
    let first = staged[0].clone();
    if !root.join("spaces.json").try_exists()? {
        l.save(root)?;
    }
    fs::create_dir_all(root.join("spaces"))?;
    let mut moved = vec![];
    let publish = (|| -> Result<()> {
        for (name, id) in names.into_iter().zip(staged) {
            let from = temp.path().join(&id);
            let to = spaces::dir(root, &id);
            fs::rename(&from, &to)?;
            moved.push((from, to));
            l.spaces.push(Space {
                id,
                name: format!("{name} · Архив"),
                archive_only: true,
                muted: vec![],
                pinned: vec![],
                archived: vec![],
                hidden: vec![],
                removed: vec![],
            });
        }
        save_index(root, &l)
    })();
    if let Err(e) = publish {
        for (from, to) in moved {
            let _ = fs::rename(to, from);
        }
        return Err(e);
    }
    Ok(Outcome::Added(first))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
/// Embed downloaded files in one portable document. Never fetch data during export.
fn html(out: &mut fs::File, n: &Node, row: &Row) -> Result<()> {
    let mut w = BufWriter::new(out);
    write!(
        w,
        "<!doctype html><html lang=\"ru\"><meta charset=utf-8><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{0}</title><style>body{{font:16px system-ui;max-width:48rem;margin:auto;padding:1rem}}article{{white-space:pre-wrap;padding:.75rem;border-bottom:1px solid #aaa}}time{{color:#777;font-size:.85em}}img,video{{max-width:100%}}</style><h1>{0}</h1>",
        escape(&row.title)
    )?;
    for m in &row.messages {
        let when = chrono::DateTime::from_timestamp_millis(m.ts as i64)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%d.%m.%Y %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        write!(
            w,
            "<article><b>{}</b> <time>{when}</time><br>{}",
            if m.mine {
                "Вы".into()
            } else {
                escape(&m.author)
            },
            escape(&m.text)
        )?;
        for (text, count) in &m.options {
            write!(w, "<br>• {} — {count}", escape(text))?;
        }
        if let Some(media) = &m.media {
            if !media.caption.is_empty() && media.caption != m.text {
                write!(w, "<br>{}", escape(&media.caption))?;
            }
            let (_, event) = n.event(&m.id)?;
            if let Some((_, blob)) = mycel_core::media(&event) {
                let name = if media.name.is_empty() {
                    "Вложение".to_owned()
                } else {
                    escape(&media.name)
                };
                let runtime = tokio::runtime::Handle::current();
                if runtime.block_on(n.has_blob(blob)) || n.media_file(blob).is_file() {
                    let mut f = fs::File::open(runtime.block_on(n.media_path(blob))?)?;
                    write!(
                        w,
                        "<br><a download=\"{name}\" href=\"data:application/octet-stream;base64,"
                    )?;
                    let mut encoder = base64::write::EncoderWriter::new(
                        &mut w,
                        &base64::engine::general_purpose::STANDARD,
                    );
                    std::io::copy(&mut f, &mut encoder)?;
                    encoder.finish()?;
                    drop(encoder);
                    write!(w, "\">{name}</a>")?;
                } else {
                    write!(w, "<br>{name} · нет на устройстве")?;
                }
            }
        }
        if let Some(t) = &m.transcript {
            write!(w, "<br>{}", escape(t))?;
        }
        writeln!(w, "</article>")?;
    }
    writeln!(w, "</html>")?;
    w.flush()?;
    Ok(())
}
