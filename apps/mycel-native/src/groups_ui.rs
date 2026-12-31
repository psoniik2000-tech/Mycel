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
        let q = self.search.to_lowercase();
        let other: Vec<_> = self
            .list
            .spaces
            .iter()
            .filter(|s| Some(&s.id) != self.id.as_ref() && s.name.to_lowercase().contains(&q))
            .cloned()
            .collect();
        if !other.is_empty() {
            ScrollArea::vertical()
                .id_salt("others")
                .max_height((ui.available_height() - 132.).max(60.))
                .show(ui, |ui| {
                    for s in other {
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::click());
                        let p = ui.painter();
                        if resp.hovered() {
                            p.rect_filled(rect, 14, self.colors.selected);
                        }
                        theme::glyph(
                            p,
                            rect.left_center() + vec2(23., 0.),
                            "people",
                            20.,
                            self.colors.muted,
                        );
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            s.name.clone(),
                            theme::bold(15.),
                            self.colors.text,
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(
                            (rect.width() - 51.).max(10.),
                        );
                        let text = p.layout_job(job);
                        p.galley(
                            rect.left_center() + vec2(48., -text.size().y * 0.5),
                            text,
                            self.colors.text,
                        );
                        if resp.clicked() {
                            self.switch_to(
                                Created {
                                    id: s.id,
                                    password: Zeroizing::default(),
                                    warning: None,
                                },
                                true,
                            );
                        }
                    }
                });
            ui.separator();
        }
        if self.inbox.owner.is_some()
            && self.inbox.admins.contains(&self.inbox.me)
            && ui.button("Пригласить в текущую группу").clicked()
        {
            self.send(Action::Invite(true));
            self.navigate(Tab::People);
        }
    }
    pub(super) fn group_windows(&mut self, ctx: &Context) {
        let width = (ctx.screen_rect().width() - 60.).clamp(210., 410.);
        let height = (ctx.screen_rect().height() * 0.4).max(85.);
        if self.groups.switcher {
            let mut open = true;
            let mut target = None;
            let mut add = false;
            Window::new(if self.groups.spaces_mode {
                "Пространства"
            } else {
                "Группы и профили"
            })
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(width);
                ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    for space in &self.list.spaces {
                        let current = self.id.as_ref() == Some(&space.id);
                        let title = space_label(&self.list, space);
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
                add = ui.button("+  Добавить профиль").clicked();
            });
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
            let mut open = true;
            let mut save = false;
            Window::new("Название группы")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_width(width);
                    ui.add(TextEdit::singleline(title).char_limit(96));
                    save = ui
                        .add_enabled(!title.trim().is_empty(), Button::new("Сохранить"))
                        .clicked();
                });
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
        let mut open = true;
        let mut submit = false;
        Window::new("Группа")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(width);
                if g.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Открываем группу…");
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut g.joining, false, "Создать");
                    ui.selectable_value(&mut g.joining, true, "Вступить");
                });
                ui.add(
                    TextEdit::singleline(&mut g.name)
                        .desired_width(f32::INFINITY)
                        .char_limit(96)
                        .hint_text("Название группы"),
                );
                if !g.joining {
                    ui.strong("Пригласить участников");
                    ScrollArea::vertical().max_height(height).show(ui, |ui| {
                        for (id, name) in &self.inbox.people {
                            let mut has = g.members.contains(id);
                            if ui.checkbox(&mut has, name).changed() {
                                if has {
                                    g.members.insert(*id);
                                } else {
                                    g.members.remove(id);
                                }
                            }
                        }
                    });
                    let text = if g.members.is_empty() {
                        "Создать группу".into()
                    } else {
                        format!("Создать и пригласить ({})", g.members.len())
                    };
                    submit = ui
                        .add_enabled(
                            !g.name.trim().is_empty(),
                            Button::new(text).min_size(vec2(180., 40.)),
                        )
                        .clicked();
                } else {
                    ui.add(
                        TextEdit::singleline(&mut g.link)
                            .desired_width(f32::INFINITY)
                            .hint_text("Ссылка mycel://join/…"),
                    );
                    submit = ui
                        .add_enabled(
                            g.link.trim().starts_with("mycel://join/"),
                            Button::new("Вступить в группу").min_size(vec2(180., 40.)),
                        )
                        .clicked();
                }
            });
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
