use super::*;
#[derive(Default)]
pub(super) struct Tools {
    pub look: Option<String>,
    pub contact: Option<Id>,
    handle: Option<(Id, ContactHandle)>,
    pub members: bool,
    pub typing: HashMap<Chat, (Id, bool, Instant)>,
    pub forward: Vec<Id>,
    pub chat_settings: bool,
    pub more_tools: bool,
    pub mention_list: bool,
    pub timer: usize,
    pub when: String,
    pub multi: bool,
    pub anonymous: bool,
    pub scanner: Option<crate::video::scan::Scan>,
    pub qr: Option<(String, String, TextureHandle)>,
    pub unlink: Option<Id>,
    pub row_menu: Option<Chat>,
    pub message_menu: Option<(Chat, Id)>,
    pub delete: Option<Chat>,
    pub remove: bool,
    pub admin: Option<(Id, bool)>,
    pub pin: Option<Id>,
}
enum ContactHandle {
    Loading(tokio::sync::oneshot::Receiver<Result<Option<String>, ()>>),
    Ready(Result<Option<String>, ()>),
}

fn contact_action(
    ui: &mut Ui,
    c: Palette,
    icon: &str,
    title: &str,
    width: f32,
    primary: bool,
    enabled: bool,
) -> bool {
    let (r, response) = ui.allocate_exact_size(
        vec2(width, 46.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, title));
    let hover = ui
        .ctx()
        .animate_bool(response.id.with("hover"), enabled && response.hovered());
    let bg = if primary {
        c.accent.lerp_to_gamma(WHITE, 0.12 * hover)
    } else {
        c.field.lerp_to_gamma(c.selected, hover)
    };
    let ink = if !enabled {
        c.muted
    } else if primary {
        if c.accent == GOLD { RAIL } else { WHITE }
    } else {
        c.text
    };
    let p = ui.painter();
    p.rect_filled(r, 13, bg);
    let mut job = egui::text::LayoutJob::simple_singleline(title.into(), theme::medium(14.), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width((width - 38.).max(40.));
    let text = p.layout_job(job);
    let start = r.center() - vec2((text.size().x + 26.) * 0.5, 0.);
    theme::glyph(p, start + vec2(9., 0.), icon, 18., ink);
    p.galley(start + vec2(26., -text.size().y * 0.5), text, ink);
    enabled && response.on_hover_text(title).clicked()
}

impl App {
    pub(super) fn qr(&mut self, ctx: &Context, title: &str, value: String) {
        let Ok(code) = qrcode::QrCode::new(value.as_bytes()) else {
            self.notice = "Не удалось создать QR-код".into();
            self.error = true;
            return;
        };
        let w = code.width() + 8;
        let mut pixels = vec![Color32::WHITE; w * w];
        for y in 4..w - 4 {
            for x in 4..w - 4 {
                if code[(x - 4, y - 4)] == qrcode::Color::Dark {
                    pixels[y * w + x] = Color32::BLACK;
                }
            }
        }
        let tex = ctx.load_texture(
            "qr",
            ColorImage::new([w, w], pixels),
            TextureOptions::NEAREST,
        );
        self.tools.qr = Some((title.to_owned(), value, tex));
    }
    #[cfg(test)]
    pub(super) fn preview_handle(&mut self, id: Id, username: &str) {
        self.tools.handle = Some((id, ContactHandle::Ready(Ok(Some(username.into())))));
    }

    pub(super) fn contact_dialog(&mut self, ctx: &Context) {
        let data = self.inbox.clone();
        if self.tools.members {
            let open = theme::dialog(
                ctx,
                "group-members",
                "Участники",
                self.colors,
                |ui| {
                    for (id, name) in &data.people {
                        if data.members.contains(id) && theme::wide_button(ui, name) {
                            self.tools.contact = Some(*id);
                        }
                    }
                    if !self.archive_only()
                        && data.admins.contains(&data.me)
                        && theme::wide_button(ui, "Пригласить по ссылке")
                    {
                        self.send(Action::Invite(true));
                        self.adding_contact = true;
                    }
                },
            );
            self.tools.members = open && self.tools.contact.is_none() && !self.adding_contact;
            return;
        }
        let Some(id) = self.tools.contact.take() else {
            self.tools.handle = None;
            return;
        };
        let owner = data.accounts.get(&id).copied().unwrap_or(id);
        if self.tools.handle.as_ref().map(|(key, _)| *key) != Some(owner) {
            self.tools.handle = None;
            if !self.archive_only()
                && let Some(n) = self.node.clone()
            {
                let server = self.account.directory.server.clone();
                let (tx, rx) = tokio::sync::oneshot::channel();
                let repaint = ctx.clone();
                tokio::spawn(async move {
                    let result = n
                        .dir_name_of(&server, owner)
                        .await
                        .map(|r| r.map(|r| r.username))
                        .map_err(|_| ());
                    if tx.send(result).is_ok() {
                        repaint.request_repaint();
                    }
                });
                self.tools.handle = Some((owner, ContactHandle::Loading(rx)));
            }
        }
        if let Some((_, state)) = &mut self.tools.handle
            && let ContactHandle::Loading(rx) = state
        {
            match rx.try_recv() {
                Ok(value) => *state = ContactHandle::Ready(value),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    *state = ContactHandle::Ready(Err(()))
                }
                _ => {}
            }
        }
        let name = data
            .people
            .iter()
            .find(|p| p.0 == id)
            .map(|p| p.1.as_str())
            .or_else(|| {
                data.rows
                    .iter()
                    .find(|r| r.chat == Some(id))
                    .map(|r| r.title.as_str())
            })
            .unwrap_or("Контакт");
        let mut done = false;
        let open = theme::dialog(ctx, "contact-profile", "Контакт", self.colors, |ui| {
            let c = self.colors;
            let online = self.online.get(&id).is_some_and(|p| p.online);
            let status = presence_label(self.online.get(&id), now());
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 6.;
                let (r, _) = ui.allocate_exact_size(vec2(76., 76.), Sense::hover());
                self.face(ui.painter(), r.center(), 36., name, Some(id), online);
                ui.add_space(4.);
                ui.add(
                    Label::new(RichText::new(name).font(theme::bold(21.)).color(c.text))
                        .wrap()
                        .halign(Align::Center),
                );
                match self.tools.handle.as_ref().map(|(_, h)| h) {
                    Some(ContactHandle::Ready(Ok(Some(username)))) => {
                        let login = format!("@{username}");
                        if ui.link(&login).on_hover_text("Скопировать логин").clicked()
                        {
                            copy(ctx, login);
                            self.notice = "Логин скопирован".into();
                            self.error = false;
                        }
                    }
                    Some(ContactHandle::Loading(_)) => {
                        ui.weak("Проверяем логин…");
                    }
                    Some(ContactHandle::Ready(Ok(None))) => {
                        ui.weak("Логин не найден");
                    }
                    Some(ContactHandle::Ready(Err(()))) => {
                        if ui.link("Логин недоступен · Повторить").clicked()
                        {
                            self.tools.handle = None;
                        }
                    }
                    None => {}
                }
                if !status.is_empty() {
                    let ink = if online {
                        if c.light {
                            Color32::from_rgb(15, 120, 74)
                        } else {
                            Color32::from_rgb(88, 209, 149)
                        }
                    } else {
                        c.muted
                    };
                    ui.label(RichText::new(status).size(14.).color(ink));
                }
            });
            ui.add_space(8.);
            if self.archive_only() {
                if theme::wide_button(ui, "Открыть переписку") {
                    self.select(Some(id));
                    done = true;
                }
                return;
            }
            let available =
                self.sound.live.is_none() && self.sound.incoming.is_none() && !self.sound.pending;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.;
                let w = (ui.available_width() - 10.) * 0.5;
                if contact_action(ui, c, "chat", "Написать", w, true, true) {
                    self.send(Action::Dm(id));
                    done = true;
                }
                if contact_action(ui, c, "phone", "Позвонить", w, false, available) {
                    self.begin_call(Action::Start(Some(id), false));
                    done = true;
                }
            });
            ui.add_space(2.);
            if contact_action(
                ui,
                c,
                "shield-check",
                "Код безопасности",
                ui.available_width(),
                false,
                true,
            ) && let Some(n) = &self.node
            {
                self.qr(
                    ctx,
                    "Сверьте код с собеседником",
                    mycel_core::safety_code(&n.device_id(), &id),
                );
                done = true;
            }
            if data.owner == Some(data.me) && id != data.me && data.members.contains(&id) {
                let admin = data.admins.contains(&id);
                if contact_action(
                    ui,
                    c,
                    "shield",
                    if admin {
                        "Снять администратора"
                    } else {
                        "Назначить администратором"
                    },
                    ui.available_width(),
                    false,
                    true,
                ) {
                    self.tools.admin = Some((id, !admin));
                    done = true;
                }
            }
        });
        if open && !done {
            self.tools.contact = Some(id);
        }
    }

    pub(super) fn message_dialog(&mut self, ctx: &Context) {
        let Some((chat, id)) = self.tools.message_menu.take() else {
            return;
        };
        let data = self.inbox.clone();
        let Some(row) = data.rows.iter().find(|r| r.chat == chat) else {
            return;
        };
        let Some(m) = row.messages.iter().find(|m| m.id == id) else {
            return;
        };
        let mut done = false;
        let open = theme::dialog(
            ctx,
            "message-actions",
            "Сообщение",
            self.colors,
            |ui| {
                if !row.readonly {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        let w = (ui.available_width() - 20.) / 6.;
                        for g in ["👍", "❤️", "😂", "🔥", "😢", "👏"] {
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(w, 45.3), Sense::click());
                            ui.painter().rect_filled(
                                rect,
                                12,
                                if resp.hovered() {
                                    self.colors.selected
                                } else {
                                    self.colors.field
                                },
                            );
                            if let Some(idx) = emoji::index(g) {
                                self.extras.emoji.paint(
                                    ui,
                                    Rect::from_center_size(rect.center(), Vec2::splat(23.)),
                                    idx,
                                );
                            } else {
                                ui.painter().text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    g,
                                    FontId::proportional(20.),
                                    self.colors.text,
                                );
                            }
                            if resp.clicked() {
                                self.send(Action::React(id, g.into()));
                                done = true;
                            }
                        }
                    });
                    if theme::wide_button(ui, "Ответить") {
                        let d = self.drafts.entry(chat).or_default();
                        d.reply = Some(id);
                        d.edit = None;
                        self.folders.changed();
                        done = true;
                    }
                    if m.mine && m.editable && theme::wide_button(ui, "Изменить") {
                        let d = self.drafts.entry(chat).or_default();
                        d.edit = Some(id);
                        d.reply = None;
                        d.text = m.text.clone();
                        done = true;
                    }
                    if theme::wide_button(
                        ui,
                        if m.pinned {
                            "Открепить"
                        } else {
                            "Закрепить"
                        },
                    ) {
                        self.send(Action::Mark(id, !m.pinned));
                        done = true;
                    }
                    if theme::wide_button(ui, "Переслать") {
                        self.tools.forward = vec![id];
                        done = true;
                    }
                }
                if theme::wide_button(ui, "Скопировать") {
                    copy(ctx, m.text.clone());
                    done = true;
                }
                ui.visuals_mut().override_text_color = Some(Color32::LIGHT_RED);
                if theme::wide_button(ui, "Удалить у меня") {
                    self.confirm = Some((id, false));
                    done = true;
                }
                if m.mine && !row.readonly && theme::wide_button(ui, "Удалить у всех") {
                    self.confirm = Some((id, true));
                    done = true;
                }
            },
        );
        if open && !done {
            self.tools.message_menu = Some((chat, id));
        }
    }

    pub(super) fn row_dialog(&mut self, ctx: &Context) {
        let Some(chat) = self.tools.row_menu else {
            return;
        };
        let data = self.inbox.clone();
        let Some(r) = data.rows.iter().find(|r| r.chat == chat) else {
            self.tools.row_menu = None;
            return;
        };
        let mut done = false;
        let open = theme::dialog(ctx, "row-actions", &r.title, self.colors, |ui| {
            if theme::wide_button(
                ui,
                if r.pin.is_some() {
                    "Открепить"
                } else {
                    "Закрепить"
                },
            ) {
                self.send(Action::Pin(chat, r.pin.is_none()));
                done = true;
            }
            if !r.readonly
                && theme::wide_button(
                    ui,
                    if r.muted {
                        "Включить уведомления"
                    } else {
                        "Без уведомлений"
                    },
                )
            {
                self.send(Action::Mute(chat, !r.muted));
                done = true;
            }
            if theme::wide_button(
                ui,
                if r.archived {
                    "Вернуть из архива"
                } else {
                    "В архив"
                },
            ) {
                self.send(Action::Archive(chat, !r.archived));
                if self.selected == Some(chat) {
                    self.selected = None;
                }
                done = true;
            }
            if r.unread > 0 && theme::wide_button(ui, "Отметить прочитанным") {
                self.clear_notices(chat);
                self.send(Action::Read(chat));
                done = true;
            }
            if theme::wide_button(ui, "Добавить в папку") {
                self.folders.choose(Some(chat));
                done = true;
            }
            if !r.readonly
                && chat.is_some()
                && ui
                    .add_sized(
                        [ui.available_width(), 44.],
                        Button::new(
                            RichText::new("Удалить чат").color(Color32::from_rgb(196, 69, 47)),
                        ),
                    )
                    .clicked()
            {
                self.tools.remove = false;
                self.tools.delete = Some(chat);
                done = true;
            }
        });
        if !open || done {
            self.tools.row_menu = None;
        }
    }
    fn chat_tools(&mut self, ui: &mut Ui, r: &Row) {
        if theme::wide_button(ui, "Поиск по чату") {
            self.find.start("");
            ui.close();
        }
        if theme::wide_button(ui, "Папки чата") {
            self.folders.choose(Some(r.chat));
            ui.close();
        }
        if r.chat.is_none()
            && !r.readonly
            && self.inbox.admins.contains(&self.inbox.me)
            && theme::wide_button(ui, "Изменить название")
        {
            self.groups.rename = Some(r.title.clone());
            ui.close();
        }
        if theme::wide_button(
            ui,
            if r.pin.is_none() {
                "Закрепить"
            } else {
                "Открепить"
            },
        ) {
            self.send(Action::Pin(r.chat, r.pin.is_none()));
            ui.close();
        }
        if theme::wide_button(
            ui,
            if r.archived {
                "Вернуть из архива"
            } else {
                "В архив"
            },
        ) {
            self.send(Action::Archive(r.chat, !r.archived));
            self.selected = None;
            ui.close();
        }
        if theme::wide_button(ui, "Обновить") {
            self.send(Action::Reload);
            ui.close();
        }
        if r.readonly {
            return;
        }
        if theme::wide_button(
            ui,
            if r.muted {
                "Включить уведомления"
            } else {
                "Отключить уведомления"
            },
        ) {
            self.send(Action::Mute(r.chat, !r.muted));
            ui.close();
        }
        if let Some(id) = r.chat {
            if theme::wide_button(ui, "Код безопасности")
                && let Some(n) = &self.node
            {
                self.qr(
                    ui.ctx(),
                    "Сверьте код с собеседником",
                    mycel_core::safety_code(&n.device_id(), &id),
                );
                ui.close();
            }
        } else {
            let data = self.inbox.clone();
            ui.menu_button("Участники", |ui| {
                for &id in &data.members {
                    let name = data
                        .people
                        .iter()
                        .find(|x| x.0 == id)
                        .map(|p| p.1.clone())
                        .unwrap_or_else(|| {
                            if id == data.me {
                                data.profile.clone()
                            } else {
                                short(&id)
                            }
                        });
                    let admin = data.admins.contains(&id);
                    ui.label(format!(
                        "{name}  {}",
                        if Some(id) == data.owner {
                            "Владелец"
                        } else if admin {
                            "Администратор"
                        } else {
                            ""
                        }
                    ));
                    if data.owner == Some(data.me)
                        && id != data.me
                        && ui
                            .button(if admin {
                                "Снять права"
                            } else {
                                "Назначить администратором"
                            })
                            .clicked()
                    {
                        self.tools.admin = Some((id, !admin));
                        ui.close();
                    }
                }
            });
        }
        if ui
            .button(RichText::new("Удалить чат").color(Color32::LIGHT_RED))
            .clicked()
        {
            self.tools.delete = Some(r.chat);
            self.tools.remove = false;
            ui.close();
        }
    }
    pub(super) fn devices_ui(&mut self, ui: &mut Ui) {
        let Some(n) = &self.node else {
            return;
        };
        let me = n.device_id();
        let root = me == self.inbox.me;
        for &id in &self.inbox.devices {
            ui.horizontal(|ui| {
                let mut title = if id == me {
                    "Это устройство".to_string()
                } else {
                    format!("Устройство {}", short(&id))
                };
                if id == self.inbox.me {
                    title.push_str(" · основное");
                }
                ui.label(title);
                if root && id != me {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(
                            ui,
                            "trash-2",
                            "Отвязать устройство",
                            false,
                            self.colors.panel,
                            38.,
                        ) {
                            self.tools.unlink = Some(id);
                        }
                    });
                }
            });
        }
        if root {
            if theme::wide_button(ui, "Добавить устройство") {
                self.send(Action::DeviceInvite);
            }
        } else {
            theme::hint(
                ui,
                "Создать QR-код и отвязать устройство можно на основном устройстве.",
                self.colors,
            );
        }
    }
    pub(super) fn tool_windows(&mut self, ctx: &Context) {
        let width = (ctx.screen_rect().width() - 42.).clamp(200., 420.);
        let window = |title: &str| {
            Window::new(title.to_string())
                .default_width(width)
                .max_width(width)
                .max_height((ctx.screen_rect().height() - 85.).max(90.))
                .vscroll(true)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        };
        let mut verify = None;
        if let Some((title, link, texture)) = &self.tools.qr {
            let open = theme::dialog(ctx, "qr-code", title, self.colors, |ui| {
                ui.vertical_centered(|ui| {
                    let d = ui.available_width().min(272.);
                    ui.add(Image::new((texture.id(), Vec2::splat(d))));
                    if !link.is_empty() {
                        ui.add(Label::new(link).wrap().selectable(true));
                    }
                    if !link.starts_with("mycel://") && ui.button("Сверить по камере").clicked()
                    {
                        verify = Some(link.clone());
                    }
                    if theme::wide_button(ui, "Скопировать") {
                        copy(ctx, link.clone());
                    }
                });
            });
            if !open {
                self.tools.qr = None;
            }
        }
        if verify.is_some() {
            self.tools.qr = None;
            self.tools.scanner = Some(crate::video::scan::Scan::start(ctx, verify));
        }
        if self.tools.unlink.is_some() || self.tools.admin.is_some() || self.tools.delete.is_some()
        {
            let mut done = false;
            let open = theme::dialog(
                ctx,
                "confirm-action",
                "Подтверждение",
                self.colors,
                |ui| {
                    let action = if let Some(id) = self.tools.unlink {
                        ui.label(format!("Отключить устройство {}?", short(&id)));
                        Action::Unlink(id)
                    } else if let Some((id, on)) = self.tools.admin {
                        ui.label(format!("Изменить права участника {}?", short(&id)));
                        Action::Admin(id, on)
                    } else {
                        let c = self.tools.delete.unwrap();
                        ui.label("Удалить историю этого чата на данном устройстве? Это действие нельзя отменить.");
                        if c.is_some() {
                            ui.checkbox(&mut self.tools.remove, "Также убрать из контактов");
                        }
                        Action::DeleteChat(c, self.tools.remove)
                    };
                    ui.horizontal(|ui| {
                        if ui.button("Отмена").clicked() {
                            done = true;
                        }
                        if btn(ui, "Подтвердить", RED) {
                            self.send(action);
                            done = true;
                        }
                    });
                },
            );
            if done || !open {
                self.tools.unlink = None;
                self.tools.delete = None;
                self.tools.admin = None;
            }
        }
        if !self.tools.forward.is_empty() || self.sound.invite_open {
            let invite = self.sound.invite_open;
            let mut target = None;
            let mut rows = |ui: &mut Ui| {
                for row in &self.inbox.rows {
                    if row.readonly
                        || (invite && self.sound.live.as_ref().is_none_or(|l| l.chat == row.chat))
                    {
                        continue;
                    }
                    let clicked = if invite {
                        ui.button(&row.title).clicked()
                    } else {
                        theme::wide_button(ui, &row.title)
                    };
                    if clicked {
                        target = Some(row.chat);
                    }
                }
            };
            let mut open = if invite {
                let mut visible = true;
                window("Пригласить в звонок")
                    .open(&mut visible)
                    .show(ctx, rows);
                visible
            } else {
                theme::dialog(
                    ctx,
                    "forward-message",
                    "Переслать в чат",
                    self.colors,
                    &mut rows,
                )
            };
            if let Some(c) = target {
                if invite {
                    self.send(Action::InviteCall(c));
                } else {
                    self.send(Action::Forward(self.tools.forward.clone(), c));
                }
                open = false;
            }
            if !open {
                self.tools.forward.clear();
                self.sound.invite_open = false;
            }
        }
        if self.tools.mention_list
            && let Some(c) = self.selected
        {
            let data = self.inbox.clone();
            self.tools.mention_list = theme::dialog(
                ctx,
                "mention-list",
                "Упомянуть участника",
                self.colors,
                |ui| {
                    for (id, name) in data
                        .people
                        .iter()
                        .filter(|(id, _)| *id != data.me && data.members.contains(id))
                    {
                        if theme::wide_button(ui, name) {
                            let d = self.drafts.entry(c).or_default();
                            let tag = format!("@{name}");
                            if !d.text.is_empty() && !d.text.ends_with(char::is_whitespace) {
                                d.text.push(' ');
                            }
                            d.text.push_str(&tag);
                            d.text.push(' ');
                            d.mentions.retain(|(n, _)| n != &tag);
                            d.mentions.push((tag, *id));
                            self.folders.changed();
                            ui.close();
                        }
                    }
                },
            );
        }
        if self.tools.chat_settings
            && let Some(c) = self.selected
        {
            let data = self.inbox.clone();
            let Some(r) = data.rows.iter().find(|r| r.chat == c) else {
                self.tools.chat_settings = false;
                return;
            };
            let open = theme::dialog(
                ctx,
                "chat-settings",
                "Настройки чата",
                self.colors,
                |ui| {
                    if self.tools.more_tools && theme::wide_button(ui, "Назад") {
                        self.tools.more_tools = false;
                    }
                    if r.readonly || self.tools.more_tools {
                        self.chat_tools(ui, r);
                        return;
                    }
                    if theme::wide_button(ui, "Создать опрос") {
                        self.show_poll = true;
                        ui.close();
                    }
                    if theme::wide_button(ui, "Упомянуть участника") {
                        self.tools.mention_list = true;
                        ui.close();
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Автоудаление").size(14.));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let labels =
                                ["Выкл.", "1 минута", "1 час", "1 день", "7 дней", "30 дней"];
                            ui.spacing_mut().interact_size.y = 36.;
                            ComboBox::from_id_salt("ttl")
                                .selected_text(labels[self.tools.timer])
                                .width(108.)
                                .show_ui(ui, |ui| {
                                    for (i, label) in labels.iter().enumerate() {
                                        ui.selectable_value(&mut self.tools.timer, i, *label);
                                    }
                                });
                        });
                    });
                    if theme::wide_button(ui, "Применить") {
                        self.send(Action::Timer(
                            c,
                            [0, 60, 3600, 86400, 604800, 2592000][self.tools.timer],
                        ));
                        ui.close();
                    }
                    ui.label(RichText::new("Отложить текущий текст").size(14.));
                    theme::field(
                        ui,
                        TextEdit::singleline(&mut self.tools.when).hint_text("ДД.ММ.ГГГГ ЧЧ:ММ"),
                    )
                    .on_hover_text("Время на этом устройстве · ДД.ММ.ГГГГ ЧЧ:ММ");
                    let d = self.drafts.entry(c).or_default();
                    if d.edit.is_none() {
                        let at = chrono::NaiveDateTime::parse_from_str(
                            self.tools.when.trim(),
                            "%d.%m.%Y %H:%M",
                        )
                        .ok()
                        .and_then(|v| v.and_local_timezone(chrono::Local).single())
                        .filter(|v| v > &chrono::Local::now());
                        if ui
                            .add_enabled_ui(
                                at.is_some() && d.sent.is_none() && !d.text.trim().is_empty(),
                                |ui| theme::wide_button(ui, "Запланировать"),
                            )
                            .inner
                            && let Some(t) = at
                        {
                            d.sent = Some(d.text.clone());
                            let _ = self.tx.send(Action::Schedule(
                                c,
                                d.text.clone(),
                                d.reply,
                                t.timestamp_millis() as u64,
                            ));
                        }
                    }

                    let key = c.as_ref().map(short).unwrap_or_default();
                    for m in self.inbox.scheduled.iter().filter(|m| m.chat == key) {
                        ui.separator();
                        ui.strong(time(m.at));
                        ui.label(&m.text);
                        if let Some(e) = &m.error {
                            ui.colored_label(Color32::LIGHT_RED, e);
                        }
                        ui.horizontal_wrapped(|ui| {
                            for (send, label) in [(true, "Отправить сейчас"), (false, "Отменить")]
                            {
                                if ui.button(label).clicked() {
                                    self.send(Action::Process(m.id, send));
                                }
                            }
                        });
                    }
                    if theme::wide_button(ui, "Другие действия") {
                        self.tools.more_tools = true;
                    }
                },
            );
            self.tools.chat_settings = open;
        }
    }
}

impl App {
    pub(super) fn scan_button(&mut self, ui: &mut Ui) {
        if ui
            .add_sized(
                vec2(44., 44.),
                Button::new(if ui.layout().main_dir.is_horizontal() {
                    "QR"
                } else {
                    "Сканировать QR"
                }),
            )
            .on_hover_text("Сканировать QR")
            .clicked()
        {
            self.tools.scanner = Some(crate::video::scan::Scan::start(ui.ctx(), None));
        }
    }
    pub(super) fn scan_window(&mut self, ctx: &Context) {
        let Some(scan) = &self.tools.scanner else {
            return;
        };
        let mut done = false;
        match scan.result.try_recv() {
            Ok(Ok(value)) => {
                if let Some(code) = &scan.expected {
                    self.error = *code != value;
                    self.notice = if self.error {
                        "Коды безопасности НЕ совпадают"
                    } else {
                        "Коды безопасности совпадают"
                    }
                    .into();
                } else if ["mycel://join/", "mycel://contact/", "mycel://device/"]
                    .iter()
                    .any(|k| value.starts_with(k))
                    && !value.chars().any(char::is_control)
                {
                    self.incoming_link = Some(value);
                } else {
                    self.error = true;
                    self.notice = "Этот QR-код не содержит приглашения Mycel".into();
                }
                done = true;
                ctx.request_repaint();
            }
            Ok(Err(e)) => {
                self.error = true;
                self.notice = e.to_string();
                done = true;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.error = true;
                self.notice = "Не удалось открыть сканер".into();
                done = true;
            }
            _ => {}
        }
        if !done {
            let modal = Modal::new(egui::Id::new("scan")).show(ctx, |ui| {
                let view = scan.view.lock().unwrap();
                ui.set_width((ctx.screen_rect().width() - 48.).clamp(180., 420.));
                ui.heading("Сканировать QR-код");
                if let Some((_, t)) = view.images.get(&[0; 32]) {
                    ui.label("Поместите код в центр кадра");
                    ui.add(
                        Image::new(t)
                            .max_size(vec2(
                                ui.available_width(),
                                ctx.screen_rect().height() * 0.55,
                            ))
                            .shrink_to_fit(),
                    );
                } else if view.choices.is_empty() {
                    ui.spinner();
                } else {
                    ui.label("Выберите камеру");
                    for (name, src) in &view.choices {
                        if ui.button(name).clicked() {
                            let _ = scan.tx.try_send(Cmd::Set(Some(src.clone())));
                        }
                    }
                }
                if ui.button("Отмена").clicked() {
                    done = true;
                }
            });
            done |= modal.should_close();
        }
        if done {
            self.tools.scanner = None;
            ctx.request_repaint();
        }
    }
}
