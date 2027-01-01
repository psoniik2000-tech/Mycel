use super::*;

type Sticker = (&'static str, &'static str, &'static str, &'static [u8]);
const STICKERS: &[Sticker] = include!(concat!(env!("OUT_DIR"), "/stickers.rs"));

#[derive(Default)]
pub(super) struct Extras {
    pub picker: bool,
    pub anchor: Pos2,
    stickers: bool,
    pub emoji: emoji::Emoji,
    group: Option<&'static str>,
    art: HashMap<&'static str, TextureHandle>,
    previews: HashMap<Id, Option<TextureHandle>>,
}

pub(super) fn texture(ctx: &Context, data: &[u8]) -> Option<TextureHandle> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(8 << 20);
    reader.limits(limits);
    let pixels = reader.decode().ok()?.thumbnail(320, 240).into_rgba8();
    let size = [pixels.width() as usize, pixels.height() as usize];
    Some(ctx.load_texture(
        "inline",
        ColorImage::from_rgba_unmultiplied(size, pixels.as_raw()),
        TextureOptions::LINEAR,
    ))
}

impl Extras {
    fn sticker(&mut self, ctx: &Context, (_, id, _, data): Sticker) -> Option<&TextureHandle> {
        if !self.art.contains_key(id) {
            self.art.insert(id, texture(ctx, data)?);
        }
        self.art.get(id)
    }
}

pub(super) fn mentioned(d: &Draft) -> Vec<Id> {
    let mut ids = Vec::new();
    for (name, id) in &d.mentions {
        if d.text.match_indices(name).any(|(i, _)| {
            d.text[..i]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
                && d.text[i + name.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric() && c != '_')
        }) && !ids.contains(id)
        {
            ids.push(*id)
        }
    }
    ids
}

pub(super) fn mention_picker(
    _ui: &mut Ui,
    input: &Response,
    d: &mut Draft,
    data: &Inbox,
    chat: Chat,
) {
    if chat.is_some() || d.edit.is_some() || !(input.has_focus() || input.lost_focus()) {
        return;
    }
    let Some((head, fragment)) = d.text.rsplit_once('@') else {
        return;
    };
    if fragment.chars().any(char::is_whitespace)
        || head.chars().next_back().is_some_and(|c| !c.is_whitespace())
    {
        return;
    }
    let prefix = head.len();
    let q = fragment.to_lowercase();
    let mut choices = data
        .people
        .iter()
        .filter(|(id, name)| data.members.contains(id) && name.to_lowercase().contains(&q))
        .take(6)
        .peekable();
    if choices.peek().is_none() {
        return;
    }
    Popup::from_response(input)
        .align(RectAlign::TOP_START)
        .open(true)
        .show(|ui| {
            for (id, name) in choices {
                if ui.button(format!("@{name}")).clicked() {
                    let tag = format!("@{name}");
                    d.text.truncate(prefix);
                    d.text.push_str(&tag);
                    d.text.push(' ');
                    d.mentions.retain(|(n, _)| n != &tag);
                    d.mentions.push((tag, *id));
                    input.request_focus();
                    if let Some(mut state) = TextEdit::load_state(ui.ctx(), input.id) {
                        let end = egui::text::CCursor::new(d.text.chars().count());
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(end)));
                        state.store(ui.ctx(), input.id);
                    }
                }
            }
        });
}

fn web_url(word: &str) -> bool {
    url::Url::parse(word)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

impl App {
    pub(super) fn open_web(&mut self, ctx: &Context, url: &str) {
        if !web_url(url) {
            return;
        }
        #[cfg(not(target_os = "android"))]
        ctx.open_url(OpenUrl::new_tab(url));
        #[cfg(target_os = "android")]
        {
            let _ = ctx;
            if !crate::android::browser(url) {
                self.error = true;
                self.notice = "Не удалось открыть ссылку в браузере".into();
            }
        }
    }
    pub(super) fn sticker_window(&mut self, ctx: &Context) {
        if !self.extras.picker {
            return;
        }
        let Some(chat) = self.selected else {
            return;
        };
        let mut open = true;
        let mut choice = None;
        let anchor = self.extras.anchor;
        let w = (ctx.screen_rect().right() - anchor.x - 8.).clamp(150., 500.);
        let panel = Area::new(egui::Id::new("picker"))
            .order(Order::Foreground)
            .movable(false)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(anchor)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(self.colors.panel)
                    .corner_radius(18)
                    .shadow(ctx.style().visuals.window_shadow)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        ui.set_width(w - 16.);
                        ScrollArea::vertical()
                            .id_salt("picker-scroll")
                            .max_height((anchor.y - 28.).max(104.))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.selectable_value(&mut self.extras.stickers, false, "Эмодзи");
                                    ui.selectable_value(&mut self.extras.stickers, true, "Стикеры");
                                });
                                if !self.extras.stickers {
                                    if let Some(g) = self.extras.emoji.picker(
                                        ui,
                                        self.node.as_deref(),
                                        self.colors.field,
                                    ) {
                                        self.drafts.entry(chat).or_default().text.push_str(&g);
                                        self.folders.changed();
                                    }
                                    return;
                                }
                                ui.horizontal_wrapped(|ui| {
                                    let mut last = "";
                                    let current = self.extras.group.get_or_insert(STICKERS[0].0);
                                    for &(group, ..) in STICKERS {
                                        if group != last {
                                            ui.selectable_value(current, group, group);
                                            last = group;
                                        }
                                    }
                                });
                                ui.separator();
                                let size = 62.;
                                let group = self.extras.group.unwrap_or(STICKERS[0].0);
                                ScrollArea::vertical()
                                    .id_salt(group)
                                    .max_height((ctx.screen_rect().height() * 0.38).min(304.))
                                    .show(ui, |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(4., 4.);
                                            for &item in STICKERS.iter().filter(|s| s.0 == group) {
                                                let (rect, response) = ui.allocate_exact_size(
                                                    Vec2::splat(size + 4.),
                                                    Sense::click(),
                                                );
                                                if response.hovered() {
                                                    ui.painter().rect_filled(
                                                        rect,
                                                        7,
                                                        self.colors.field,
                                                    );
                                                }
                                                if ui.is_rect_visible(rect)
                                                    && let Some(t) = self.extras.sticker(ctx, item)
                                                {
                                                    Image::new(t).paint_at(ui, rect.shrink(2.));
                                                }
                                                response.widget_info(|| {
                                                    WidgetInfo::labeled(
                                                        WidgetType::Button,
                                                        true,
                                                        item.2,
                                                    )
                                                });
                                                if response.clicked() {
                                                    choice = Some(item);
                                                }
                                            }
                                        });
                                    });
                                ui.collapsing("Fluent Emoji · Microsoft", |ui| {
                                    ui.small(include_str!(
                                        "../../mycel-app/public/stickers/LICENSE.txt"
                                    ));
                                });
                            });
                    });
            });
        if panel.response.clicked_elsewhere()
            && ctx
                .pointer_latest_pos()
                .is_some_and(|p| p.y < anchor.y || p.x < anchor.x || p.x > anchor.x + 86.)
        {
            open = false;
        }
        if let Some((_, id, emoji, _)) = choice {
            let d = self.drafts.entry(chat).or_default();
            if self.extras.stickers && d.edit.is_none() {
                if d.sent.is_none() {
                    let _ = self.tx.send(Action::Sticker(
                        chat,
                        id.into(),
                        emoji.into(),
                        d.reply.take(),
                    ));
                }
                open = false;
            } else {
                d.text.push_str(emoji);
                self.folders.changed();
            }
        }
        self.extras.picker = open && !ctx.input(|i| i.key_pressed(Key::Escape));
    }
    pub(super) fn message_body(&mut self, ui: &mut Ui, m: &Message, r: &Row) {
        if let Some(name) = &m.forwarded {
            ui.small(format!("Переслано от {name}"));
        }
        if let Some(t) = &m.quote
            && ui
                .add(Button::new(format!("Ответ · {t}")).truncate())
                .clicked()
        {
            self.tools.pin = m.reply;
            self.find.clear();
            self.limit = r.messages.len();
        }
        let sticker = m
            .sticker
            .as_deref()
            .and_then(|id| STICKERS.iter().find(|s| s.1 == id));
        if m.media.is_some() {
            self.media_body(ui, m, r);
        } else if let Some(&item) = sticker
            && let Some(t) = self.extras.sticker(ui.ctx(), item)
        {
            let size: f32 = 132.;
            ui.add(Image::new(t).fit_to_exact_size(Vec2::splat(size.min(ui.available_width()))));
        } else if let Some(call) = m.call {
            let ongoing = r
                .lobby
                .as_ref()
                .is_some_and(|l| l.id == call && l.until > now());
            let missed = m.text.starts_with("Пропущенный");
            let ink = if missed {
                Color32::from_rgb(240, 98, 97)
            } else if ongoing {
                GREEN
            } else {
                self.colors.text
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                let (icon, _) = ui.allocate_exact_size(Vec2::splat(34.), Sense::hover());
                ui.painter()
                    .circle_filled(icon.center(), 17., ink.gamma_multiply(0.13));
                theme::glyph(
                    ui.painter(),
                    icon.center(),
                    if m.video_call { "camera" } else { "phone" },
                    18.,
                    ink,
                );
                let width = (ui.available_width() - 62.).max(60.);
                ui.allocate_ui_with_layout(vec2(width, 38.), Layout::top_down(Align::Min), |ui| {
                    ui.set_min_width(width);
                    ui.spacing_mut().item_spacing.y = 2.;
                    let (title, duration) = m.text.split_once("  ·  ").unwrap_or((&m.text, ""));
                    ui.label(RichText::new(title).font(theme::medium(14.)).color(ink));
                    let direction = if m.mine {
                        "Исходящий"
                    } else {
                        "Входящий"
                    };
                    ui.small(if duration.is_empty() {
                        direction.to_owned()
                    } else {
                        format!("{direction} · {duration}")
                    });
                });
                if !r.readonly && self.sound.live.is_none() && self.sound.incoming.is_none() {
                    if ongoing {
                        if btn(ui, "Войти", BLUE) {
                            self.accept(call);
                        }
                    } else if r.lobby.as_ref().is_none_or(|l| l.until <= now())
                        && icon_button(
                            ui,
                            if m.video_call { "camera" } else { "phone" },
                            "Перезвонить",
                            false,
                            if m.mine {
                                self.colors.mine
                            } else {
                                self.colors.theirs
                            },
                            32.,
                        )
                    {
                        self.begin_call(Action::Start(r.chat, m.video_call));
                    }
                }
            });
        } else {
            let size = self.appearance.size as f32;
            if m.text.contains("https://") || m.text.contains("http://") {
                for line in m.text.split('\n') {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        for part in line.split_inclusive(char::is_whitespace) {
                            let word = part.trim_end();
                            let url = word.trim_end_matches(['.', ',', ')', '!', '?', ';']);
                            if web_url(url) {
                                if ui
                                    .add(
                                        Label::new(
                                            RichText::new(url)
                                                .size(size)
                                                .underline()
                                                .color(self.colors.text),
                                        )
                                        .sense(Sense::click())
                                        .selectable(false)
                                        .wrap(),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.open_web(ui.ctx(), url);
                                }
                                if part.len() > url.len() {
                                    ui.label(RichText::new(&part[url.len()..]).size(size));
                                }
                            } else {
                                self.extras.emoji.message(ui, part, size);
                            }
                        }
                    });
                }
            } else {
                self.extras.emoji.message(ui, &m.text, size);
            }
            for word in m
                .text
                .split_whitespace()
                .filter(|w| {
                    w.starts_with("https://")
                        || w.starts_with("http://")
                        || w.starts_with("mycel://")
                })
                .take(6)
            {
                let url = word.trim_end_matches(['.', ',', ')', '!', '?', ';']);
                if url.starts_with("mycel://join/") || url.starts_with("mycel://contact/") {
                    if ui.link("Открыть приглашение").clicked() {
                        self.navigate(Tab::People);
                        self.invite = url.into();
                    }
                } else if web_url(url) {
                    let host = url::Url::parse(url)
                        .ok()
                        .and_then(|u| u.host_str().map(str::to_owned))
                        .unwrap_or_default();
                    let Some(link) = m.link.as_ref().filter(|l| l.url == url) else {
                        continue;
                    };
                    let preview = ui.vertical(|ui| {
                        if let Some(bytes) = &link.image {
                            if self.extras.previews.len() >= 32
                                && !self.extras.previews.contains_key(&m.id)
                            {
                                self.extras.previews.clear();
                            }
                            if let Some(t) = self
                                .extras
                                .previews
                                .entry(m.id)
                                .or_insert_with(|| texture(ui.ctx(), bytes))
                                .as_ref()
                            {
                                ui.add(Image::new(t).max_width(ui.available_width()));
                            }
                        }
                        if !link.title.is_empty() {
                            ui.strong(&link.title);
                        }
                        if !link.desc.is_empty() {
                            ui.small(&link.desc);
                        }
                        ui.label(RichText::new(host).color(self.colors.label));
                    });
                    if preview
                        .response
                        .interact(Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(url)
                        .clicked()
                    {
                        self.open_web(ui.ctx(), url);
                    }
                }
            }
        }
        if m.edited {
            ui.small("изменено");
        }
        if !m.reactions.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (emoji, n, mine) in &m.reactions {
                    let button = if let Some(&item) = STICKERS.iter().find(|s| s.2 == emoji)
                        && let Some(t) = self.extras.sticker(ui.ctx(), item)
                    {
                        Button::image_and_text(
                            Image::new(t).fit_to_exact_size(vec2(18., 18.)),
                            n.to_string(),
                        )
                    } else {
                        Button::new(format!("{emoji} {n}"))
                    };
                    if ui
                        .add_enabled(!r.readonly, button.selected(*mine))
                        .clicked()
                    {
                        self.send(Action::React(m.id, emoji.clone()));
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_and_mentions_are_compatible() {
        assert_eq!(STICKERS.len(), 180);
        let mut ids = HashSet::new();
        for &(_, id, _, bytes) in STICKERS {
            assert!(ids.insert(id));
            assert!(image::load_from_memory(bytes).is_ok(), "{id}");
        }
        let mut d = Draft {
            text: "@Ира, @Ира и @Антон".into(),
            mentions: vec![("@Ира".into(), [1; 32]), ("@Ан".into(), [2; 32])],
            ..Default::default()
        };
        assert_eq!(mentioned(&d), vec![[1; 32]]);
        d.text.clear();
        assert!(mentioned(&d).is_empty());
        assert!(!web_url("file:///C:/test"));
        assert!(!web_url("mycel://join/123"));
        assert!(web_url("https://example.org/a"));
    }
}
