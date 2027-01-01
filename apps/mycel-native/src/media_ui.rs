use super::*;
use attachments::{Batch, Load, Loaded, Media, Source};
use mycel_core::mycel_proto::{MediaKind, Preview};

#[derive(Default)]
pub(super) struct Files {
    pub batch: Option<Batch>,
    pub clip: Option<crate::video::clip::Clip>,
    pub attach: Option<Chat>,
    pub sending: bool,
    pending: HashMap<Id, u8>,
    thumbs: HashMap<Id, Option<TextureHandle>>,
    failed: HashSet<Id>,
    placeholders: HashMap<Id, Option<TextureHandle>>,
    viewer: Option<(Id, TextureHandle)>,
    zoom: f32,
    pan: Vec2,
    requested: Option<Id>,
    queued_photo: Option<Id>,
    voice: Option<(Id, u64)>,
    speed: u64,
    pub recording: Option<(Chat, voice::Recording, Option<Id>)>,
    #[cfg(windows)]
    pub clipboard: bool,
}
impl Files {
    pub fn clear_auto(&mut self) {
        self.thumbs.retain(|_, t| t.is_some());
        self.failed.clear();
    }
    pub(super) fn dismiss_viewer(&mut self) -> bool {
        if self.viewer.is_none() && self.requested.is_none() {
            return false;
        }
        self.close_viewer();
        true
    }
    pub fn close_viewer(&mut self) {
        self.viewer = None;
        self.requested = None;
        self.queued_photo = None;
        self.voice = None;
    }
}
fn bytes(n: u64) -> String {
    if n >= 1 << 20 {
        format!("{:.1} МБ", n as f64 / 1048576.)
    } else if n >= 1024 {
        format!("{} КБ", n.div_ceil(1024))
    } else {
        format!("{n} Б")
    }
}
fn duration(t: u64) -> String {
    format!("{}:{:02}", t / 60000, t / 1000 % 60)
}

const ROWS: [&[usize]; 11] = [
    &[],
    &[1],
    &[2],
    &[1, 2],
    &[1, 3],
    &[2, 3],
    &[3, 3],
    &[2, 2, 3],
    &[2, 3, 3],
    &[3, 3, 3],
    &[3, 3, 4],
];

impl App {
    pub(super) fn pick_sources(&mut self, c: Chat, files: Vec<Source>) {
        if files.is_empty() {
            return;
        }
        if self.files.sending || self.files.batch.as_ref().is_some_and(|b| b.chat != c) {
            self.notice = "Сначала завершите предыдущую отправку".into();
            self.error = true;
            return;
        }
        let batch = self.files.batch.get_or_insert_with(|| Batch {
            chat: c,
            reply: self.drafts.get(&c).and_then(|d| d.reply),
            ..Default::default()
        });
        if batch.files.len() + files.len() > 50 {
            self.notice = "За раз можно отправить до 50 файлов".into();
            self.error = true;
            if batch.files.is_empty() {
                self.files.batch = None;
            }
            return;
        }
        batch.files.extend(files);
    }

    #[cfg(windows)]
    pub(super) fn imports(&mut self, ctx: &Context) {
        let Some(c) = self.selected else {
            return;
        };
        if self.tab == Tab::Settings
            || self.files.sending
            || self
                .inbox
                .rows
                .iter()
                .find(|r| r.chat == c)
                .is_none_or(|r| r.readonly)
        {
            return;
        }
        let files = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone().map(Source::file))
                .collect()
        });
        self.pick_sources(c, files);
        if std::mem::take(&mut self.files.clipboard)
            || (ctx.input(|i| i.key_pressed(Key::V) && i.modifiers.command)
                && !ctx.input(|i| {
                    i.events
                        .iter()
                        .any(|e| matches!(e,egui::Event::Paste(text) if !text.is_empty()))
                })
                && self.files.batch.is_none())
        {
            let load = || -> anyhow::Result<Source> {
                let image = arboard::Clipboard::new()?.get_image()?;
                anyhow::ensure!(
                    image.width.saturating_mul(image.height) <= 50_000_000,
                    "Изображение слишком большое"
                );
                let dir = self.root.join("tmp");
                std::fs::create_dir_all(&dir)?;
                let file = tempfile::Builder::new()
                    .prefix("image-")
                    .suffix(".png")
                    .tempfile_in(dir)?;
                image::write_buffer_with_format(
                    &mut file.as_file(),
                    &image.bytes,
                    image.width as u32,
                    image.height as u32,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                )?;
                Ok(Source::temporary(file.into_temp_path()))
            };
            match load() {
                Ok(file) => self.pick_sources(c, vec![file]),
                Err(_) => {
                    self.notice = "В буфере обмена нет доступного изображения".into();
                    self.error = true;
                }
            }
        }
    }

    pub(super) fn file_windows(&mut self, ctx: &Context) {
        if self.files.sending {
            Area::new(egui::Id::new("upload"))
                .anchor(Align2::CENTER_TOP, [0., 20.])
                .show(ctx, |ui| {
                    boxy(self.colors.panel, 10).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Отправка вложений…");
                        });
                    });
                });
        }
        if let Some(b) = &mut self.files.batch {
            let mut add = false;
            let mut send = false;
            let mut cancel = false;
            let title = if b.files.len() == 1 {
                "Отправить файл".into()
            } else {
                format!("Отправить файлы ({})", b.files.len())
            };
            let open = theme::dialog(ctx, "send-files", &title, self.colors, |ui| {
                ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() * 0.32).min(304.))
                    .show(ui, |ui| {
                        let mut remove = None;
                        for (i, file) in b.files.iter().enumerate() {
                            ui.horizontal(|ui| {
                                if ui.button("×").on_hover_text("Убрать").clicked() {
                                    remove = Some(i);
                                }
                                let kind = match file.kind(b.original) {
                                    MediaKind::Photo => "Фото",
                                    MediaKind::Video => "Видео",
                                    MediaKind::VideoNote => "Кружок",
                                    _ => "Файл",
                                };
                                ui.add(
                                    Label::new(format!("{kind}  ·  {}", file.name())).truncate(),
                                );
                            });
                        }
                        if let Some(i) = remove {
                            b.files.remove(i);
                        }
                    });
                if b.files
                    .iter()
                    .any(|f| matches!(f.kind(false), MediaKind::Photo | MediaKind::Video))
                {
                    let mut compress = !b.original;
                    if theme::toggle(ui, "Сжать фото и видео", &mut compress, self.colors)
                    {
                        b.original = !compress;
                    }
                    if b.original {
                        theme::hint(
                            ui,
                            "Оригиналы могут содержать дату и место съёмки.",
                            self.colors,
                        );
                    }
                }
                theme::field(
                    ui,
                    TextEdit::multiline(&mut b.caption)
                        .hint_text(RichText::new("Подпись").color(self.colors.muted))
                        .desired_rows(1),
                );
                send = theme::primary(ui, "Отправить", self.colors, !b.files.is_empty());
                add = theme::wide_button(ui, "Добавить");
                cancel = theme::wide_button(ui, "Отмена");
            });
            let c = b.chat;
            if cancel || !open || b.files.is_empty() || ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.files.batch = None;
            } else if send {
                let b = self.files.batch.take().unwrap();
                if let Some(d) = self.drafts.get_mut(&b.chat)
                    && d.reply == b.reply
                {
                    d.reply = None;
                }
                self.files.sending = true;
                self.send(Action::Upload(b));
            } else if add {
                self.pick_file(c);
            }
        }
        if let Some((c, ref recording, reply)) = self.files.recording {
            let mut send = false;
            let mut cancel = false;
            let open = theme::dialog(
                ctx,
                "voice-note",
                "Голосовое сообщение",
                self.colors,
                |ui| {
                    let title = self
                        .inbox
                        .rows
                        .iter()
                        .find(|r| r.chat == c)
                        .map_or("Чат", |r| r.title.as_str());
                    ui.label(format!(
                        "{title}  ·  {}",
                        duration(recording.duration as u64)
                    ));
                    ui.horizontal(|ui| {
                        cancel = ui.button("Отменить").clicked();
                        send = btn(ui, "Отправить", self.colors.accent);
                    });
                },
            );
            if send {
                let (_, r, _) = self.files.recording.take().unwrap();
                self.send(Action::Note(c, r, reply));
            } else if cancel || !open {
                self.files.recording = None;
            }
        }
        self.attachment_menu(ctx);
        self.video_notes(ctx);
        self.viewer(ctx);
    }

    pub(super) fn request_media(&mut self, id: Id, mode: Load) {
        if self.files.pending.contains_key(&id) {
            if mode == Load::Photo && self.files.requested != Some(id) {
                self.files.queued_photo = Some(id);
            }
            return;
        }
        if mode == Load::Photo {
            self.files.requested = Some(id);
        }
        self.files.pending.insert(id, 0);
        self.files.failed.remove(&id);
        self.send(Action::Load(id, mode));
    }
    pub(super) fn progress(&mut self, id: Id, percent: u8) {
        if let Some(value) = self.files.pending.get_mut(&id) {
            *value = percent;
        }
    }
    pub(super) fn loaded(
        &mut self,
        ctx: &Context,
        id: Id,
        mode: Load,
        result: anyhow::Result<Loaded>,
    ) {
        self.files.pending.remove(&id);
        if matches!(mode, Load::Thumbnail(_)) && self.files.queued_photo == Some(id) {
            self.files.queued_photo = None;
            self.request_media(id, Load::Photo);
        }
        match result {
            Ok(Loaded::Thumb(image)) => {
                if self.files.thumbs.len() >= 48 {
                    let selected = self.selected;
                    let recent: HashSet<Id> = self
                        .inbox
                        .rows
                        .iter()
                        .filter(|r| Some(r.chat) == selected)
                        .flat_map(|r| {
                            r.messages
                                .iter()
                                .rev()
                                .filter(|m| m.attachment == Some(MediaKind::Photo))
                                .take(20)
                                .map(|m| m.id)
                        })
                        .collect();
                    self.files.thumbs.retain(|k, _| recent.contains(k));
                }
                self.files.thumbs.insert(
                    id,
                    image.map(|im| ctx.load_texture("thumbnail", im, TextureOptions::LINEAR)),
                );
            }
            Ok(Loaded::Photo(im)) => {
                if self.files.requested != Some(id) {
                    return;
                }
                self.files.zoom = 1.;
                self.files.pan = Vec2::ZERO;
                let small = im.width() <= 420 && im.height() <= 420;
                let t = ctx.load_texture("photo", im, TextureOptions::LINEAR);
                self.files.viewer = Some((id, t));
                if !matches!(self.files.thumbs.get(&id), Some(Some(_))) {
                    if small {
                        self.files
                            .thumbs
                            .insert(id, Some(self.files.viewer.as_ref().unwrap().1.clone()));
                    } else {
                        self.files.thumbs.remove(&id);
                    }
                }
            }
            Ok(Loaded::Voice(path)) => {
                if self.sound.live.is_none()
                    && self.note.as_ref().is_none_or(|note| note.chat.is_none())
                    && let Some((waiting, pos)) = self.files.voice
                    && waiting == id
                {
                    self.note = Some(voice::Note::play(
                        path,
                        self.sound.out.clone(),
                        id,
                        pos,
                        self.files.speed.max(100),
                    ));
                    self.files.voice = None;
                }
            }
            Ok(Loaded::Clip(path)) => {
                if self.sound.live.is_none() && self.note.is_none() && self.files.clip.is_none() {
                    self.files.clip = Some(crate::video::clip::Clip::play(
                        ctx,
                        id,
                        path,
                        self.sound.out.clone(),
                    ));
                } else {
                    self.notice = "Завершите звонок или запись перед воспроизведением".into();
                    self.error = true;
                }
            }
            Ok(Loaded::Video) => {}
            Err(e) => {
                self.files.failed.insert(id);
                if !matches!(mode, Load::Thumbnail(_)) {
                    self.error = true;
                    self.notice = format!("Не удалось открыть вложение · {e:#}");
                }
            }
        }
    }

    fn photo_tile(&mut self, ui: &mut Ui, m: &Message, size: Vec2, readonly: bool) {
        let Some(media) = m.media.as_ref() else {
            return;
        };
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let video = matches!(m.attachment, Some(MediaKind::Video | MediaKind::VideoNote));
        let full = self.files.thumbs.get(&m.id).and_then(|t| t.as_ref());
        let tex = if let Some(t) = full {
            Some(t)
        } else {
            if self.files.placeholders.len() >= 100 && !self.files.placeholders.contains_key(&m.id)
            {
                self.files.placeholders.clear();
            }
            self.files
                .placeholders
                .entry(m.id)
                .or_insert_with(|| match &media.preview {
                    Some(Preview::Frame(bytes)) => message_extras::texture(ui.ctx(), bytes),
                    Some(Preview::Blurhash(hash)) => {
                        blurhash::decode(hash, 32, 24, 1.).ok().map(|pixels| {
                            ui.ctx().load_texture(
                                "blur",
                                ColorImage::from_rgba_unmultiplied([32, 24], &pixels),
                                TextureOptions::LINEAR,
                            )
                        })
                    }
                    _ => None,
                })
                .as_ref()
        };
        let p = ui.painter();
        let rounding = if m.attachment == Some(MediaKind::VideoNote) {
            (rect.width().min(rect.height()) * 0.5).min(255.) as u8
        } else {
            9
        };
        p.rect_filled(rect, rounding, self.colors.field);
        if let Some(t) = tex {
            let scale = rect.aspect_ratio() / t.aspect_ratio();
            let uv =
                Rect::from_center_size(pos2(0.5, 0.5), vec2(scale.min(1.), (1. / scale).min(1.)));
            Image::new(t)
                .uv(uv)
                .corner_radius(rounding)
                .paint_at(ui, rect);
        }
        let failed = self.files.failed.contains(&m.id);
        let pending = self.files.pending.get(&m.id);
        if full.is_none() || video || pending.is_some() {
            let label = if let Some(percent) = pending {
                format!("{percent}%")
            } else if failed {
                "↻".into()
            } else if video {
                "▶".into()
            } else {
                "↓".into()
            };
            let c = rect.center();
            p.circle_filled(c, 19., Color32::from_black_alpha(156));
            p.text(
                c,
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(if pending.is_some() { 12. } else { 18. }),
                WHITE,
            );
            if rect.height() > 78. {
                let tag = Rect::from_min_size(rect.left_top() + vec2(4., 4.), vec2(66., 18.));
                p.rect_filled(tag, 7, Color32::from_black_alpha(160));
                p.text(
                    tag.center(),
                    Align2::CENTER_CENTER,
                    if media.duration > 0 {
                        duration(media.duration as u64)
                    } else {
                        bytes(media.size)
                    },
                    FontId::proportional(11.),
                    WHITE,
                );
            }
        }
        if response.clicked() {
            self.request_media(m.id, if video { Load::Video } else { Load::Photo });
        } else if !video
            && !failed
            && !self.files.thumbs.contains_key(&m.id)
            && self.files.pending.len() < 2
        {
            self.request_media(
                m.id,
                Load::Thumbnail(
                    self.notifications.auto_photos
                        && !self.notifications.data_saver
                        && self.sound.live.is_none(),
                ),
            );
        }
        response.context_menu(|ui| {
            if ui.button("Сохранить").clicked() {
                self.save_file(m.id);
                ui.close();
            }
            if !readonly {
                if ui.button("Переслать").clicked() {
                    self.tools.forward = vec![m.id];
                    ui.close();
                }
                if ui.button("Удалить у меня").clicked() {
                    self.confirm = Some((m.id, false));
                    ui.close();
                }
            }
        });
    }

    pub(super) fn media_body(&mut self, ui: &mut Ui, m: &Message, r: &Row) {
        let Some(media) = &m.media else {
            return;
        };
        match m.attachment {
            Some(MediaKind::Photo | MediaKind::Video | MediaKind::VideoNote) => {
                let mut tiles = vec![m];
                if self.find.is_empty() {
                    tiles.extend(
                        media
                            .tiles
                            .iter()
                            .filter_map(|i| r.messages.get(*i))
                            .filter(|tile| tile.expires.is_none_or(|t| t > now())),
                    );
                }
                let width = ui.available_width().min(440.);
                let mut i = 0;
                for &cols in ROWS[tiles.len()] {
                    let w = (width - (cols - 1) as f32 * 3.) / cols as f32;
                    let h = if tiles.len() == 1 {
                        if m.attachment == Some(MediaKind::VideoNote) {
                            w
                        } else if let Some((x, y)) = media.dims.filter(|(x, y)| *x > 0 && *y > 0) {
                            (w * y as f32 / x as f32).clamp(90., 345.)
                        } else {
                            w * 0.68
                        }
                    } else if cols == 1 {
                        w * 0.625
                    } else {
                        w
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.;
                        for tile in &tiles[i..i + cols] {
                            self.photo_tile(ui, tile, vec2(w, h), r.readonly);
                        }
                    });
                    i += cols;
                }
                for tile in &tiles {
                    if let Some(a) = &tile.media
                        && !a.caption.is_empty()
                    {
                        ui.label(&a.caption);
                    }
                }
                if tiles.len() > 1 && !r.readonly && ui.small_button("Переслать альбом").clicked()
                {
                    self.tools.forward = tiles.iter().map(|m| m.id).collect();
                }
            }
            Some(MediaKind::Voice) => {
                self.voice_player(ui, m.id, media);
                if m.mine
                    && !r.readonly
                    && let Some(played) = media.played
                {
                    ui.small(if played {
                        "Прослушано"
                    } else {
                        "Нет отметки о прослушивании"
                    });
                }
                self.transcript(ui, m);
            }
            _ => {
                ui.strong(&media.name);
                ui.small(bytes(media.size));
                if !media.caption.is_empty() {
                    ui.label(&media.caption);
                }
            }
        }
        if ui.small_button("Сохранить").clicked() {
            self.save_file(m.id);
        }
    }

    fn voice_player(&mut self, ui: &mut Ui, id: Id, media: &Media) {
        let player = self
            .note
            .as_ref()
            .and_then(|n| n.player.as_ref())
            .filter(|p| p.id == id)
            .cloned();
        let playing = player.as_ref().is_some_and(|p| !p.paused.load(Relaxed));
        let pos = player.as_ref().map_or(0, |p| p.position.load(Relaxed));
        let length = player
            .as_ref()
            .map_or(0, |p| p.duration.load(Relaxed))
            .max(media.duration as u64);
        let mut start = None;
        ui.horizontal(|ui| {
            let busy = self.files.clip.is_some()
                || self.sound.live.is_some()
                || self.note.as_ref().is_some_and(|n| n.chat.is_some())
                || self.files.pending.contains_key(&id);
            if ui
                .add_enabled(
                    !busy,
                    Button::new(if playing { "Ⅱ" } else { "▶" })
                        .min_size(vec2(34., 34.))
                        .corner_radius(17),
                )
                .clicked()
            {
                if let Some(p) = &player {
                    p.paused.store(playing, Relaxed);
                } else {
                    start = Some(0);
                }
            }
            let w = (ui.available_width() - 62.).max(40.);
            let (r, response) = ui.allocate_exact_size(vec2(w, 34.), Sense::click_and_drag());
            let bars = match &media.preview {
                Some(Preview::Waveform(samples)) => samples.as_slice(),
                _ => &[],
            };
            let count = (w / 4.).clamp(12., 64.) as usize;
            for i in 0..count {
                let x = (i as f32 + 0.5) / count as f32;
                let v = bars.get(i * bars.len() / count).copied().unwrap_or(64) as f32;
                let c = r.left_center() + vec2(w * x, 0.);
                ui.painter().rect_filled(
                    Rect::from_center_size(c, vec2(2.4, 4. + v * 0.105)),
                    1,
                    if x * (length.max(1) as f32) < pos as f32 {
                        self.colors.accent
                    } else {
                        self.colors.text.gamma_multiply(0.75)
                    },
                );
            }
            if !busy
                && (response.clicked() || response.dragged())
                && length > 0
                && let Some(point) = response.interact_pointer_pos()
            {
                let at = (((point.x - r.left()) / w).clamp(0., 1.) * length as f32) as u64;
                if let Some(p) = &player {
                    p.seek.store(at, Relaxed);
                } else {
                    start = Some(at);
                }
            }
            let rate = self.files.speed.max(100);
            if ui
                .small_button(format!("{}×", rate as f32 / 100.))
                .clicked()
            {
                self.files.speed = match rate {
                    100 => 150,
                    150 => 200,
                    _ => 100,
                };
                if let Some(p) = &player {
                    p.rate.store(self.files.speed, Relaxed);
                }
            }
        });
        if let Some(pos) = start {
            self.files.voice = Some((id, pos));
            self.request_media(id, Load::Voice);
        }
        ui.small(if let Some(p) = self.files.pending.get(&id) {
            format!("Загрузка  ·  {p}%")
        } else {
            format!("{}  /  {}", duration(pos), duration(length))
        });
    }

    #[cfg(all(test, windows))]
    pub(super) fn preview_photo(&mut self, ctx: &Context) {
        let row = &mut Arc::get_mut(&mut self.inbox).unwrap().rows[0];
        self.selected = Some(row.chat);
        for m in row.messages.iter_mut().take(2) {
            m.attachment = Some(MediaKind::Photo);
        }
        let id = row.messages[0].id;
        self.files.requested = Some(id);
        self.loaded(
            ctx,
            id,
            Load::Photo,
            Ok(Loaded::Photo(ColorImage::filled(
                [540, 320],
                Color32::from_rgb(44, 91, 114),
            ))),
        );
    }

    fn viewer(&mut self, ctx: &Context) {
        let Some((id, t)) = &self.files.viewer else {
            return;
        };
        let id = *id;
        let data = self.inbox.clone();
        let photos: Vec<_> = data
            .rows
            .iter()
            .find(|r| Some(r.chat) == self.selected)
            .into_iter()
            .flat_map(|r| &r.messages)
            .filter(|m| {
                m.attachment == Some(MediaKind::Photo) && m.expires.is_none_or(|t| t > now())
            })
            .collect();
        let Some(index) = photos.iter().position(|m| m.id == id) else {
            self.files.close_viewer();
            return;
        };
        let m = photos[index];
        let mut close = false;
        let mut save = false;
        let mut step = 0;
        let modal = Modal::new(egui::Id::new("photo-viewer"))
            .frame(Frame::new().fill(Color32::BLACK))
            .backdrop_color(Color32::BLACK)
            .show(ctx, |ui| {
                let size = ctx.screen_rect().size();
                let (r, drag) = ui.allocate_exact_size(size, Sense::click_and_drag());
                let p = ui.painter();
                let ratio = (size.x / t.size_vec2().x)
                    .min(size.y / t.size_vec2().y)
                    .min(1.);
                let zoom = &mut self.files.zoom;
                *zoom = (*zoom
                    * ui.input(|i| i.zoom_delta() * (i.smooth_scroll_delta.y * 0.003).exp()))
                .clamp(1., 5.);
                if drag.double_clicked() {
                    *zoom = if *zoom > 1. { 1. } else { 2. };
                }
                let extent = t.size_vec2() * ratio * *zoom;
                let limit = ((extent - size) * 0.5).max(Vec2::ZERO);
                self.files.pan = (self.files.pan + drag.drag_delta()).clamp(-limit, limit);
                p.image(
                    t.id(),
                    Rect::from_center_size(r.center() + self.files.pan, extent),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
                let bar = Color32::from_black_alpha(115);
                let header = Rect::from_min_size(r.min, vec2(size.x, 56.));
                p.rect_filled(header, 0, bar);
                let button = |point: Pos2, icon: &str, title: &str| {
                    let rect = Rect::from_center_size(point, Vec2::splat(44.));
                    let response = ui
                        .interact(rect, ui.id().with(title), Sense::click())
                        .on_hover_text(title);
                    if response.hovered() {
                        p.rect_filled(rect, 22, Color32::from_white_alpha(32));
                    }
                    theme::glyph(p, point, icon, 22., Color32::WHITE);
                    response.clicked()
                };
                close = button(header.left_center() + vec2(28., 0.), "back", "Закрыть");
                let info = p.with_clip_rect(Rect::from_min_max(
                    header.min + vec2(57., 0.),
                    header.max - vec2(118., 0.),
                ));
                info.text(
                    header.min + vec2(57., 7.),
                    Align2::LEFT_TOP,
                    &m.author,
                    theme::bold(15.),
                    Color32::WHITE,
                );
                info.text(
                    header.min + vec2(57., 29.),
                    Align2::LEFT_TOP,
                    time(m.ts),
                    FontId::proportional(12.),
                    Color32::LIGHT_GRAY,
                );
                p.text(
                    header.right_center() - vec2(53., 0.),
                    Align2::RIGHT_CENTER,
                    format!("{} из {}", index + 1, photos.len()),
                    FontId::proportional(14.),
                    Color32::WHITE,
                );
                let download = header.right_center() - vec2(26., 0.);
                let hit = ui.interact(
                    Rect::from_center_size(download, Vec2::splat(44.)),
                    ui.id().with("save-photo"),
                    Sense::click(),
                );
                save = hit.on_hover_text("Сохранить").clicked();
                let pen = Stroke::new(1.8_f32, Color32::WHITE);
                p.line_segment([download - vec2(0., 9.), download + vec2(0., 4.)], pen);
                p.add(Shape::line(
                    vec![
                        download + vec2(-5., -1.),
                        download + vec2(0., 4.),
                        download + vec2(5., -1.),
                    ],
                    pen,
                ));
                p.line_segment([download + vec2(-8., 9.), download + vec2(8., 9.)], pen);
                let swipe = if drag.drag_stopped() && *zoom == 1. {
                    ctx.input(|i| i.pointer.velocity().x)
                } else {
                    0.
                };
                if index > 0
                    && (button(r.left_center() + vec2(28., 0.), "‹", "Предыдущее фото")
                        || ctx.input(|i| i.key_pressed(Key::ArrowLeft))
                        || swipe > 300.)
                {
                    step = -1;
                }
                if index + 1 < photos.len()
                    && (button(r.right_center() - vec2(28., 0.), "next", "Следующее фото")
                        || ctx.input(|i| i.key_pressed(Key::ArrowRight))
                        || swipe < -300.)
                {
                    step = 1;
                }
                if let Some(media) = &m.media
                    && !media.caption.is_empty()
                {
                    let caption = p.layout(
                        media.caption.clone(),
                        FontId::proportional(15.),
                        Color32::WHITE,
                        (size.x - 32.).max(40.),
                    );
                    let h = (caption.size().y + 20.).min(size.y * 0.3);
                    let foot = Rect::from_min_size(r.left_bottom() - vec2(0., h), vec2(size.x, h));
                    p.rect_filled(foot, 0, bar);
                    ui.scope_builder(
                        UiBuilder::new().max_rect(foot.shrink2(vec2(16., 10.))),
                        |ui| {
                            ScrollArea::vertical().id_salt(id).show(ui, |ui| {
                                ui.vertical_centered(|ui| ui.label(caption));
                            });
                        },
                    );
                }
            });
        if save {
            self.save_file(id);
        }
        if close || modal.should_close() {
            self.files.close_viewer();
        } else if step != 0 {
            self.request_media(photos[(index as isize + step) as usize].id, Load::Photo);
        }
    }
}

impl App {
    fn attachment_menu(&mut self, ctx: &Context) {
        let Some(c) = self.files.attach else {
            return;
        };
        let mut done = false;
        let open = theme::dialog(
            ctx,
            "attach-actions",
            "Вложение",
            self.colors,
            |ui| {
                if ui
                    .add_sized(
                        [ui.available_width(), 40.],
                        Button::new("Фото, видео или файлы"),
                    )
                    .clicked()
                {
                    self.pick_file(c);
                    done = true;
                }
                #[cfg(windows)]
                if ui
                    .add_sized(
                        [ui.available_width(), 40.],
                        Button::new("Изображение из буфера обмена"),
                    )
                    .clicked()
                {
                    self.files.clipboard = true;
                    done = true;
                }
                if self.sound.live.is_none()
                    && self.note.is_none()
                    && self.files.clip.is_none()
                    && ui
                        .add_sized(
                            [ui.available_width(), 40.],
                            Button::new("Записать видеосообщение"),
                        )
                        .clicked()
                {
                    self.files.clip = Some(crate::video::clip::Clip::record(
                        ctx,
                        c,
                        self.sound.mic.clone(),
                        self.root.join("tmp"),
                    ));
                    done = true;
                }
                if ui
                    .add_sized([ui.available_width(), 40.], Button::new("Опрос"))
                    .clicked()
                {
                    self.show_poll = true;
                    done = true;
                }
            },
        );
        if !open || done || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.files.attach = None;
        }
    }
    fn video_notes(&mut self, ctx: &Context) {
        if self.files.clip.as_ref().is_some_and(|c| c.done()) {
            let clip = self.files.clip.take().unwrap();
            let c = clip.chat;
            match clip.finish() {
                Ok(Some(file)) => {
                    if let Some(c) = c {
                        self.pick_sources(c, vec![file]);
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    self.notice = format!("Видеосообщение · {e:#}");
                    self.error = true;
                }
            }
        }
        let Some(clip) = &self.files.clip else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let recording = clip.chat.is_some();
        let size = (ctx.screen_rect().height() - 190.)
            .min(ctx.screen_rect().width() - 60.)
            .clamp(115., 416.);
        Window::new(if recording {
            "Запись видео"
        } else {
            "Видеосообщение"
        })
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_width(size.max(226.));
            let (start, choices) = {
                let s = clip.state.lock().unwrap();
                (s.started, s.choices.clone())
            };
            let t = clip
                .view
                .lock()
                .unwrap()
                .images
                .get(&[0; 32])
                .map(|(_, t)| t.clone());
            ui.vertical_centered(|ui| {
                if let Some(t) = t {
                    let aspect = t.aspect_ratio();
                    let uv = Rect::from_center_size(
                        pos2(0.5, 0.5),
                        vec2((1. / aspect).min(1.), aspect.min(1.)),
                    );
                    ui.add(
                        Image::new(&t)
                            .uv(uv)
                            .fit_to_exact_size(Vec2::splat(size))
                            .corner_radius((size * 0.5) as u8),
                    );
                } else if recording && !choices.is_empty() && start.is_none() {
                    ui.label("Выберите камеру для начала записи");
                    for (title, id) in choices {
                        if ui
                            .add_sized([ui.available_width(), 42.], Button::new(title).truncate())
                            .clicked()
                        {
                            let _ = clip
                                .tx
                                .try_send(Cmd::Set(Some(crate::video::Source::Camera(id))));
                            clip.state.lock().unwrap().choices.clear();
                        }
                    }
                } else {
                    ui.spinner();
                    ui.label("Подключение…");
                }
            });
            ui.horizontal_wrapped(|ui| {
                if let Some(t) = start {
                    ui.label(format!(
                        "{} / 1:00",
                        duration(t.elapsed().as_millis() as u64)
                    ));
                    if btn(ui, "Готово", self.colors.accent) {
                        clip.stop();
                    }
                }
                if let Some(p) = &clip.player {
                    let paused = p.paused.load(Relaxed);
                    if ui
                        .button(if paused {
                            "Продолжить"
                        } else {
                            "Пауза"
                        })
                        .clicked()
                    {
                        p.paused.store(!paused, Relaxed);
                    }
                    ui.label(format!(
                        "{} / {}",
                        duration(p.position.load(Relaxed)),
                        duration(p.duration.load(Relaxed))
                    ));
                }
                cancel = ui
                    .button(if recording {
                        "Отмена"
                    } else {
                        "Закрыть"
                    })
                    .clicked();
            });
        });
        ctx.request_repaint_after(Duration::from_millis(180));
        if cancel || !open || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.files.clip = None;
        }
    }
}
