use super::*;
#[derive(Default)]
pub(super) struct Tools {
    pub look: Option<String>,
    pub typing: HashMap<Chat, (Id, bool, Instant)>,
    pub forward: Vec<Id>,
    pub scheduled: bool,
    pub when: String,
    pub multi: bool,
    pub anonymous: bool,
    pub scanner: Option<crate::video::scan::Scan>,
    pub qr: Option<(String, String, TextureHandle)>,
    pub unlink: Option<Id>,
    pub delete: Option<Chat>,
    pub remove: bool,
    pub admin: Option<(Id, bool)>,
    pub pin: Option<Id>,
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
    pub(super) fn chat_tools(&mut self, ui: &mut Ui, r: &Row) {
        if r.readonly {
            return;
        }
        if ui
            .button(if r.muted {
                "Включить уведомления"
            } else {
                "Отключить уведомления"
            })
            .clicked()
        {
            self.send(Action::Mute(r.chat, !r.muted));
            ui.close();
        }
        if ui.button("Отложенные сообщения").clicked() {
            self.tools.scheduled = true;
            self.tools.when = (chrono::Local::now() + chrono::Duration::minutes(10))
                .format("%d.%m.%Y %H:%M")
                .to_string();
            ui.close();
        }
        ui.menu_button("Автоудаление", |ui| {
            for (seconds, label) in [
                (0, "Выкл."),
                (60, "1 минута"),
                (3600, "1 час"),
                (86400, "1 день"),
                (604800, "1 неделя"),
                (2592000, "30 дней"),
            ] {
                if ui.selectable_label(r.timer == seconds, label).clicked() {
                    self.send(Action::Timer(r.chat, seconds));
                    ui.close();
                }
            }
        });
        if let Some(id) = r.chat {
            if ui.button("Код безопасности").clicked()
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
        ui.collapsing("Связанные устройства",|ui|{
            let Some(n)=&self.node else{return;};
            let me=n.device_id();
            for &id in &self.inbox.devices{
                ui.horizontal_wrapped(|ui|{
                    ui.monospace(short(&id));
                    if id==me{ui.small("Это устройство");}
                    if id==self.inbox.me{ui.small("Основное");}
                    else if me==self.inbox.me && ui.button("Отключить").clicked(){self.tools.unlink=Some(id);}
                });
            }
            if me==self.inbox.me && btn(ui,"Привязать устройство",GOLD){self.send(Action::DeviceInvite);}
            ui.weak("На новом устройстве вставьте приглашение при создании профиля. Передавайте ссылку только своему устройству.");
        });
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
            let mut open = true;
            window(title).open(&mut open).show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    let d = width.min(272.);
                    ui.add(Image::new((texture.id(), Vec2::splat(d))));
                    if link.len() < 160 {
                        ui.add(Label::new(link).wrap().selectable(true));
                    }
                    if !link.starts_with("mycel://") && ui.button("Сверить по камере").clicked()
                    {
                        verify = Some(link.clone());
                    }
                    if btn(ui, "Копировать", GOLD) {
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
            window("Подтверждение").show(ctx,|ui|{
                let action=if let Some(id)=self.tools.unlink{
                    ui.label(format!("Отключить устройство {}?",short(&id)));Action::Unlink(id)
                }else if let Some((id,on))=self.tools.admin{
                    ui.label(format!("Изменить права участника {}?",short(&id)));Action::Admin(id,on)
                }else{
                    let c=self.tools.delete.unwrap();
                    ui.label("Удалить историю этого чата на данном устройстве? Это действие нельзя отменить.");
                    if c.is_some(){ui.checkbox(&mut self.tools.remove,"Также убрать из контактов");}
                    Action::DeleteChat(c,self.tools.remove)
                };
                ui.horizontal(|ui|{
                    if ui.button("Отмена").clicked(){done=true;}
                    if btn(ui,"Подтвердить",RED){self.send(action);done=true;}
                });
            });
            if done {
                self.tools.unlink = None;
                self.tools.delete = None;
                self.tools.admin = None;
            }
        }
        if !self.tools.forward.is_empty() || self.sound.invite_open {
            let mut open = true;
            let invite = self.sound.invite_open;
            let mut target = None;
            window(if invite {
                "Пригласить в звонок"
            } else {
                "Переслать в чат"
            })
            .open(&mut open)
            .show(ctx, |ui| {
                for row in &self.inbox.rows {
                    if row.readonly
                        || (invite && self.sound.live.as_ref().is_none_or(|l| l.chat == row.chat))
                    {
                        continue;
                    }
                    if ui.button(&row.title).clicked() {
                        target = Some(row.chat);
                    }
                }
            });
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
        if self.tools.scheduled
            && let Some(c) = self.selected
        {
            let mut open = true;
            window("Отложенные сообщения").open(&mut open).show(ctx,|ui|{
                ui.label("Время на этом устройстве · ДД.ММ.ГГГГ ЧЧ:ММ");
                ui.text_edit_singleline(&mut self.tools.when);
                let d=self.drafts.entry(c).or_default();
                if d.edit.is_none(){
                    ui.add(TextEdit::multiline(&mut d.text).hint_text("Сообщение").desired_rows(2));
                    let at=chrono::NaiveDateTime::parse_from_str(self.tools.when.trim(),"%d.%m.%Y %H:%M").ok().and_then(|v|v.and_local_timezone(chrono::Local).single()).filter(|v|v>&chrono::Local::now());
                    if ui.add_enabled(at.is_some() && d.sent.is_none()&&!d.text.trim().is_empty(),Button::new("Отправить позже")).clicked() && let Some(t)=at{
                        d.sent=Some(d.text.clone());let _=self.tx.send(Action::Schedule(c,d.text.clone(),d.reply,t.timestamp_millis() as u64));
                    }
                }
                ui.weak("Отправка выполняется при открытом профиле. Если он закрыт, сообщение уйдёт при следующем входе.");
                let key=c.as_ref().map(short).unwrap_or_default();
                for m in self.inbox.scheduled.iter().filter(|m|m.chat==key){
                    ui.separator();ui.strong(time(m.at));ui.label(&m.text);
                    if let Some(e)=&m.error{ui.colored_label(Color32::LIGHT_RED,e);}
                    ui.horizontal_wrapped(|ui|{for (send,label) in [(true,"Отправить сейчас"),(false,"Отменить")]{
                        if ui.button(label).clicked(){self.send(Action::Process(m.id,send));}
                    }});
                }
            });
            self.tools.scheduled = open;
        }
    }
}

impl App {
    pub(super) fn scan_button(&mut self, ui: &mut Ui) {
        if ui.button("Сканировать QR").clicked() {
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
