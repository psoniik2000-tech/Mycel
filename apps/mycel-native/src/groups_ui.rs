use super::*;
use groups::{Created, Group};

#[derive(Default)]
pub(super) struct Groups {
    pub open: bool,
    name: String,
    joining: bool,
    link: String,
    members: HashSet<Id>,
    pub(super) busy: bool,
    pub switcher: bool,
    pub spaces_mode: bool,
    pub removing: Option<String>,
    pub rename: Option<String>,
    next: Option<Created>,
    pub open_group: bool,
    pub warning: Option<String>,
    pub(super) add_profile: bool,
}
impl App {
    pub(super) fn group_form(&mut self, link: &str) {
        self.groups.open = true;
        self.groups.joining = !link.is_empty();
        self.groups.name = if link.is_empty() {
            String::new()
        } else {
            "Группа".into()
        };
        self.groups.link = link.into();
        self.groups.members.clear();
    }
    pub(super) fn group_result(&mut self, result: anyhow::Result<Created>) {
        self.groups.busy = false;
        match result {
            Ok(group) => {
                self.groups.open = false;
                self.reload();
                self.switch_to(group, true);
            }
            Err(e) => {
                self.error = true;
                self.notice = format!("Не удалось открыть группу · {e:#}");
            }
        }
    }
    pub(super) fn switch_to(&mut self, target: Created, open_group: bool) {
        if !self.can_switch() {
            return;
        }
        self.groups.next = Some(target);
        self.groups.open_group = open_group;
        self.send(Action::Lock);
    }
    pub(super) fn can_switch(&mut self) -> bool {
        if self.sound.live.is_some()
            || self.sound.incoming.is_some()
            || self.note.is_some()
            || self.files.sending
            || self.files.batch.is_some()
            || self.backup.busy
            || self.groups.busy
        {
            self.error = true;
            self.notice =
                "Перед сменой профиля завершите звонок, запись или отправку файлов".into();
            false
        } else {
            true
        }
    }
    pub(super) fn after_lock(&mut self, ctx: &Context) {
        let mut previous = std::mem::take(&mut self.groups);
        if let Some(id) = previous.removing.take() {
            self.confirm_profile_removal(id);
        } else if previous.add_profile {
            self.id = None;
            self.password = Zeroizing::default();
        } else if let Some(target) = previous.next.take() {
            self.id = Some(target.id);
            self.password = target.password;
            self.groups.open_group = previous.open_group;
            self.groups.warning = target.warning;
            self.remember = self
                .id
                .as_ref()
                .is_some_and(|id| crate::vault::load(&self.root, id).is_some());
            if !self.password.is_empty() || self.remember {
                self.login(ctx);
            } else {
                self.notice = "Введите пароль выбранного профиля".into();
                self.error = false;
            }
        }
    }
    pub(super) fn group_sidebar(&mut self, ui: &mut Ui) {
        let mut target = None;
        ScrollArea::vertical().id_salt("spaces").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for space in &self.list.spaces {
                let current = self.id.as_ref() == Some(&space.id);
                let (r, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::click());
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let p = ui.painter();
                if response.hovered() {
                    p.rect_filled(r, 14, self.colors.selected);
                }
                let mut job = egui::text::LayoutJob::simple_singleline(
                    space.name.clone(),
                    theme::medium(15.),
                    self.colors.text,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width((r.width() - 52.).max(10.));
                let text = p.layout_job(job);
                let left = r.center() - vec2((text.size().x + 32.) * 0.5, 0.);
                theme::glyph(p, left + vec2(10., 0.), "people", 20., self.colors.text);
                p.galley(
                    left + vec2(32., -text.size().y * 0.5),
                    text,
                    self.colors.text,
                );
                if response.clicked() {
                    target = Some((current, space.id.clone()));
                }
            }
        });
        if let Some((current, id)) = target {
            if current {
                self.select(None);
            } else {
                self.switch_to(
                    Created {
                        id,
                        password: Zeroizing::default(),
                        warning: None,
                    },
                    true,
                );
            }
        }
    }
    pub(super) fn group_windows(&mut self, ctx: &Context) {
        let height = (ctx.screen_rect().height() * 0.4).max(85.);
        if self.groups.switcher {
            let mut target = None;
            let mut add = false;
            let open = theme::dialog(
                ctx,
                "space-switcher",
                if self.groups.spaces_mode {
                    "Пространства"
                } else {
                    "Группы и профили"
                },
                self.colors,
                |ui| {
                    let width = ui.available_width();
                    ScrollArea::vertical().max_height(height).show(ui, |ui| {
                        for space in &self.list.spaces {
                            let current = self.id.as_ref() == Some(&space.id);
                            let title = self
                                .account_names
                                .get(&space.id)
                                .cloned()
                                .unwrap_or_else(|| space_label(&self.list, space));
                            if ui
                                .add_sized(
                                    [width - 12., 40.],
                                    Button::new(title).selected(current).truncate(),
                                )
                                .clicked()
                                && !current
                            {
                                target = Some(space.id.clone());
                            }
                        }
                    });
                    add = theme::wide_button(ui, "Добавить аккаунт или группу");
                },
            );
            self.groups.switcher = open;
            if let Some(id) = target {
                self.switch_to(
                    Created {
                        id,
                        password: Zeroizing::default(),
                        warning: None,
                    },
                    false,
                );
            } else if add && self.can_switch() {
                self.groups.add_profile = true;
                self.send(Action::Lock);
            }
        }
        if let Some(title) = &mut self.groups.rename {
            let mut save = false;
            let open = theme::dialog(
                ctx,
                "group-title",
                "Название группы",
                self.colors,
                |ui| {
                    theme::field(
                        ui,
                        TextEdit::singleline(title)
                            .char_limit(96)
                            .hint_text("Название группы"),
                    );
                    save = theme::primary(ui, "Сохранить", self.colors, !title.trim().is_empty());
                },
            );
            if save {
                let name = title.trim().to_owned();
                self.send(Action::RenameGroup(name));
                self.groups.rename = None;
            } else if !open {
                self.groups.rename = None;
            }
        }
        if !self.groups.open {
            return;
        }
        let g = &mut self.groups;
        let mut submit = false;
        let mut invite = false;
        let open = theme::dialog(ctx, "group-create", "Группа", self.colors, |ui| {
            if g.busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Открываем группу…");
                });
                return;
            }
            if !g.joining {
                theme::field(
                    ui,
                    TextEdit::singleline(&mut g.name)
                        .char_limit(96)
                        .hint_text(RichText::new("Название группы").color(self.colors.muted)),
                );
                ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    for (id, name) in &self.inbox.people {
                        let mut has = g.members.contains(id);
                        if theme::form_check(ui, name, &mut has, self.colors) {
                            if has {
                                g.members.insert(*id);
                            } else {
                                g.members.remove(id);
                            }
                        }
                    }
                });
                submit =
                    theme::primary(ui, "Создать группу", self.colors, !g.name.trim().is_empty());
                invite = theme::wide_button(ui, "Пригласить по ссылке");
            }
            theme::field(
                ui,
                TextEdit::singleline(&mut g.link)
                    .hint_text(RichText::new("mycel://…").color(self.colors.muted)),
            );
            if theme::wide_button(ui, "Присоединиться")
                && g.link.trim().starts_with("mycel://join/")
            {
                g.joining = true;
                submit = true;
            }
        });
        if invite {
            self.groups.open = false;
            self.adding_contact = true;
            self.send(Action::Invite(
                self.inbox.owner.is_some() && self.inbox.admins.contains(&self.inbox.me),
            ));
            return;
        }
        self.groups.open = open || self.groups.busy;
        if submit && self.can_switch() {
            let g = &mut self.groups;
            g.busy = true;
            let request = Group {
                name: if g.name.trim().is_empty() {
                    "Группа".into()
                } else {
                    g.name.trim().into()
                },
                invite: if g.joining {
                    g.link.trim().into()
                } else {
                    String::new()
                },
                peers: if !g.joining {
                    g.members.iter().copied().collect()
                } else {
                    vec![]
                },
            };
            self.send(Action::Group(request));
        }
    }
}
