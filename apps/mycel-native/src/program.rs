use super::*;
use anyhow::{Context as _, Result, ensure};
use sha2::{Digest, Sha256};
use std::path::Path;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://api.github.com/repos/psoniik2000-tech/Mycel/releases/latest";
const DOWNLOADS: &str = "https://github.com/psoniik2000-tech/Mycel/releases/download";
#[derive(Clone)]
struct Release {
    version: String,
    url: String,
    digest: String,
    bytes: u64,
    name: String,
}
fn version(tag: &str) -> Option<[u32; 3]> {
    let v = tag.strip_prefix('v').unwrap_or(tag);
    let mut parts = v.split('.');
    let result = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(result)
}
fn release(json: &str, current: &str, android: bool) -> Result<Option<Release>> {
    let doc: serde_json::Value = serde_json::from_str(json)?;
    let tag = doc["tag_name"].as_str().context("Нет номера версии")?;
    let Some(new) = version(tag) else {
        return Ok(None);
    };
    if new <= version(current).context("Неизвестная версия")?
        || doc["draft"] == true
        || doc["prerelease"] == true
    {
        return Ok(None);
    }
    let v = tag.trim_start_matches('v');
    let suffix = if android {
        "arm64-v8a.apk"
    } else {
        "x64-setup.exe"
    };
    let name = format!("Mycel-Native_{v}_{suffix}");
    let Some(file) = doc["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["name"] == name)
    else {
        return Ok(None);
    };
    let url = format!("{DOWNLOADS}/{tag}/{name}");
    ensure!(
        file["browser_download_url"] == url,
        "Некорректная ссылка на релиз"
    );
    let digest = file["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("Для установщика нет контрольной суммы")?
        .to_ascii_lowercase();
    let bytes = file["size"]
        .as_u64()
        .filter(|v| (1..=512 * 1024 * 1024).contains(v))
        .context("Некорректный размер установщика")?;
    Ok(Some(Release {
        version: v.into(),
        url,
        digest,
        bytes,
        name,
    }))
}
fn verify(path: &Path, file: &Release) -> Result<()> {
    let mut input = std::fs::File::open(path)?;
    ensure!(
        input.metadata()?.len() == file.bytes,
        "Загружен неполный файл"
    );
    let mut hash = Sha256::new();
    std::io::copy(&mut input, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()) == file.digest,
        "Не совпала контрольная сумма обновления"
    );
    Ok(())
}
enum Progress {
    Found(Option<Release>),
    Percent(u8),
    Ready(PathBuf),
}
#[derive(Default)]
pub(super) struct Program {
    rx: Option<UnboundedReceiver<Result<Progress>>>,
    release: Option<Release>,
    ready: Option<PathBuf>,
    status: String,
    checked: Option<Instant>,
    dismissed: bool,
    installing: bool,
}
impl Program {
    fn start(&mut self, ctx: &Context) -> UnboundedSender<Result<Progress>> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.rx = Some(rx);
        self.ready = None;
        self.status.clear();
        ctx.request_repaint();
        tx
    }
    fn check(&mut self, ctx: Context) {
        let tx = self.start(&ctx);
        self.checked = Some(Instant::now());
        self.dismissed = false;
        self.release = None;
        tokio::spawn(async move {
            let _ = tx.send(mycel_core::https_text(RELEASES).await.and_then(|json| {
                release(&json, CURRENT, cfg!(target_os = "android")).map(Progress::Found)
            }));
            ctx.request_repaint();
        });
    }
    fn download(&mut self, ctx: Context, root: &Path) {
        let tx = self.start(&ctx);
        let Some(file) = self.release.clone() else {
            return;
        };
        let folder = root.join("cache").join("updates");
        tokio::spawn(async move {
            let res = async {
                std::fs::create_dir_all(&folder)?;
                let dest = folder.join(&file.name);
                if dest.exists() && verify(&dest, &file).is_ok() {
                    return Ok(Progress::Ready(dest));
                }
                let tmp = tempfile::NamedTempFile::new_in(&folder)?.into_temp_path();
                let mut last = 0;
                mycel_core::https_download(&file.url, &tmp, |done, _| {
                    let pct = (done.saturating_mul(100) / file.bytes).min(100) as u8;
                    if pct != last {
                        last = pct;
                        let _ = tx.send(Ok(Progress::Percent(pct)));
                        ctx.request_repaint();
                    }
                })
                .await?;
                verify(&tmp, &file)?;
                tmp.persist(&dest)?;
                Ok(Progress::Ready(dest))
            }
            .await;
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }
    fn poll(&mut self) {
        let Some(rx) = &mut self.rx else { return };
        while let Ok(item) = rx.try_recv() {
            self.status = match item {
                Ok(Progress::Found(r)) => {
                    self.release = r;
                    self.release
                        .as_ref()
                        .map(|r| {
                            format!(
                                "Доступна версия {} · {} МБ",
                                r.version,
                                r.bytes.div_ceil(1024 * 1024)
                            )
                        })
                        .unwrap_or_else(|| {
                            "Для этой платформы нет более новой нативной версии".into()
                        })
                }
                Ok(Progress::Percent(v)) => {
                    self.status = format!("Загрузка · {v}%");
                    continue;
                }
                Ok(Progress::Ready(p)) => {
                    self.ready = Some(p);
                    "Обновление проверено и готово к установке".into()
                }
                Err(e) => {
                    self.installing = false;
                    format!("Не удалось обновить Mycel · {e:#}")
                }
            };
            self.rx = None;
            break;
        }
    }
}
impl App {
    pub(super) fn poll_program(&mut self, ctx: &Context) {
        self.program.poll();
        if self.program.ready.is_some()
            && self.program.installing
            && self.sound.live.is_none()
            && self.sound.incoming.is_none()
            && !self.sound.pending
            && !self.busy
        {
            self.program.installing = false;
            self.install_program(ctx);
        }
        let p = &mut self.program;
        if !cfg!(test) && self.node.is_some() && p.rx.is_none() && p.release.is_none() {
            let period = Duration::from_secs(6 * 3600);
            let delay = p
                .checked
                .map_or(Duration::ZERO, |t| period.saturating_sub(t.elapsed()));
            if delay.is_zero() {
                p.check(ctx.clone());
            } else {
                ctx.request_repaint_after(delay);
            }
        }
    }
    pub(super) fn update_banner(&mut self, ui: &mut Ui) {
        let p = &mut self.program;
        let Some(file) = &p.release else { return };
        if p.dismissed {
            return;
        }
        let mut start = false;
        boxy(
            self.colors.panel.lerp_to_gamma(self.colors.accent, 0.16),
            10,
        )
        .corner_radius(14)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Mycel {}", file.version));
                if p.rx.is_some() {
                    ui.label(&p.status);
                } else if self.sound.live.is_some()
                    || self.sound.incoming.is_some()
                    || self.sound.pending
                {
                    ui.weak("После звонка");
                } else {
                    start = btn(
                        ui,
                        if p.ready.is_some() {
                            "Установить"
                        } else {
                            "Обновить"
                        },
                        self.colors.accent,
                    );
                }
                if ui.small_button("×").on_hover_text("Позже").clicked() {
                    p.dismissed = true;
                }
            });
            if p.status.starts_with("Не удалось") {
                ui.weak(&p.status);
            }
        });
        if start {
            p.installing = true;
            if p.ready.is_none() {
                p.download(ui.ctx().clone(), &self.root);
            }
            ui.ctx().request_repaint();
        }
    }
    pub(super) fn program_page(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            self.art.brand(ui, 56.);
            ui.vertical(|ui| {
                ui.heading("Mycel");
                ui.weak(format!("Версия {CURRENT} · {}", std::env::consts::OS));
            });
        });
        ui.separator();
        #[cfg(windows)]
        if let Some(shell) = self.shell.as_mut() {
            if ui
                .checkbox(&mut shell.startup, "Запускать вместе с Windows")
                .changed()
                && let Err(e) = crate::shell::startup(shell.startup)
            {
                shell.startup = !shell.startup;
                self.notice = e.to_string();
                self.error = true;
            }
            if shell.has_tray() {
                ui.weak("Закрытие окна сворачивает Mycel в трей. Для полного выхода откройте меню значка рядом с часами.");
            }
            ui.separator();
        }
        let p = &mut self.program;

        if p.rx.is_some() {
            ui.spinner();
        } else if ui.button("Проверить обновления").clicked() {
            p.check(ui.ctx().clone());
        }
        if !p.status.is_empty() {
            ui.label(&p.status);
        }
        if p.release.is_some()
            && p.ready.is_none()
            && p.rx.is_none()
            && btn(ui, "Скачать обновление", self.colors.accent)
        {
            p.download(ui.ctx().clone(), &self.root);
        }
        if p.ready.is_some() && ui.button("Установить обновление").clicked() {
            self.install_program(ui.ctx());
        }
        ui.separator();
        ui.weak("Twemoji © Twitter и участники jdecked/twemoji · CC BY 4.0");
        ui.horizontal_wrapped(|ui| {
            if ui.link("Исходные изображения").clicked() {
                self.open_web(ui.ctx(), "https://github.com/jdecked/twemoji");
            }
            if ui.link("Лицензия CC BY 4.0").clicked() {
                self.open_web(ui.ctx(), "https://creativecommons.org/licenses/by/4.0/");
            }
        });
        ui.weak("Fluent Emoji © Microsoft Corporation · MIT");
        ui.collapsing("GTCRN · шумоподавление", |ui| {
            ui.label(include_str!("../assets/gtcrn/LICENSE"));
        });
        ui.collapsing("Inter и Lucide", |ui| {
            ui.label(include_str!("../assets/fonts/Inter-LICENSE.txt"));
            ui.label(include_str!("../assets/fonts/Lucide-LICENSE.txt"));
        });
        ui.collapsing("Лицензия на стикеры", |ui| {
            ui.label(include_str!("../../mycel-app/public/stickers/LICENSE.txt"));
        });
    }
    fn install_program(&mut self, ctx: &Context) {
        if let Some(path) = self.program.ready.clone()
            && self.can_switch()
        {
            let Some(release) = self.program.release.as_ref() else {
                return;
            };
            if let Err(e) = verify(&path, release) {
                self.program.ready = None;
                self.program.status = format!("Не удалось проверить файл · {e}");
                return;
            }
            #[cfg(not(windows))]
            let _ = ctx;
            #[cfg(windows)]
            match std::process::Command::new(path).spawn() {
                Ok(_) => {
                    if let Some(shell) = &mut self.shell {
                        shell.quitting = true;
                    }
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                Err(e) => self.program.status = e.to_string(),
            }
            #[cfg(target_os = "android")]
            if let Err(e) = crate::android::install(&path) {
                self.program.status = format!("Не удалось открыть установщик · {e}");
            }
        }
    }
}
#[test]
fn update_accepts_only_native_release_with_digest() {
    let name = "Mycel-Native_0.10.0_x64-setup.exe";
    let mut doc = serde_json::json!({"tag_name":"v0.10.0","assets":[{"name":name,"browser_download_url":format!("{DOWNLOADS}/v0.10.0/{name}"),"digest":format!("sha256:{:x}",Sha256::digest(b"yes")),"size":3}]});
    let win = release(&doc.to_string(), "0.8.0", false).unwrap().unwrap();
    let f = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(f.path(), b"yes").unwrap();
    verify(f.path(), &win).unwrap();
    std::fs::write(f.path(), b"bad").unwrap();
    assert!(verify(f.path(), &win).is_err());
    assert!(release(&doc.to_string(), "0.8.0", true).unwrap().is_none());
    assert!(
        release(&doc.to_string(), "0.10.0", false)
            .unwrap()
            .is_none()
    );
    doc["assets"][0]["browser_download_url"] = "https://example.com".into();
    assert!(release(&doc.to_string(), "0.8.0", false).is_err());
    doc["assets"][0]["name"] = "Mycel-0.10.0-windows-setup.exe".into();
    assert!(release(&doc.to_string(), "0.8.0", false).unwrap().is_none());
}

#[test]
fn native_upgrade_from_080_on_both_platforms() {
    for (android, suffix) in [(true, "arm64-v8a.apk"), (false, "x64-setup.exe")] {
        let name = format!("Mycel-Native_0.8.1_{suffix}");
        let mut doc = serde_json::json!({"tag_name":"v0.8.1","assets":[{"name":name,"browser_download_url":format!("{DOWNLOADS}/v0.8.1/{name}"),"digest":format!("sha256:{:x}",Sha256::digest(b"abc")),"size":3}]});
        let data = doc.to_string();
        assert_eq!(
            release(&data, "0.8.0", android).unwrap().unwrap().name,
            name
        );
        assert!(release(&data, "0.8.1", android).unwrap().is_none());
        assert!(release(&data, "0.8.0", !android).unwrap().is_none());
        doc["draft"] = true.into();
        assert!(
            release(&doc.to_string(), "0.8.0", android)
                .unwrap()
                .is_none()
        );
    }
}
