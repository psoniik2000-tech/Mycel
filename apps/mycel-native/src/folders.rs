use super::*;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Folder {
    pub title: String,
    pub chats: Vec<Chat>,
}
#[derive(Default)]
pub(super) struct Folders {
    items: Vec<Folder>,
    pub open: bool,
    pub edit: Option<Chat>,
    active: Option<usize>,
    unread: bool,
    name: String,
    delete: Option<usize>,
    pub dirty: Option<Instant>,
}
impl Folders {
    pub fn passes(&self, r: &Row) -> bool {
        if self.unread {
            return r.unread > 0;
        }
        self.active
            .and_then(|i| self.items.get(i))
            .is_none_or(|f| f.chats.contains(&r.chat))
    }
    pub fn reset(&mut self) {
        self.active = None;
        self.unread = false;
    }
    pub fn choose(&mut self, c: Option<Chat>) {
        self.edit = c;
        self.open = true;
        self.delete = None;
        self.name.clear();
    }
    pub fn changed(&mut self) {
        self.dirty = Some(Instant::now());
    }
}
impl App {
    pub(super) fn restore_folders(&mut self, n: &Node) {
        self.folders = Folders::default();
        self.folders.items = n
            .local_get("native-folders")
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.drafts = n
            .local_get("native-drafts")
            .and_then(|b| serde_json::from_slice::<Vec<(Chat, Draft)>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .collect();
    }
    pub(super) fn save_drafts(&self) -> anyhow::Result<()> {
        if let Some(n) = &self.node {
            let drafts: Vec<_> = self
                .drafts
                .iter()
                .filter(|(_, d)| d.edit.is_none() && (!d.text.is_empty() || d.reply.is_some()))
                .collect();
            n.local_set("native-drafts", &serde_json::to_vec(&drafts)?)?;
        }
        Ok(())
    }
    pub(super) fn write_drafts(&mut self, ctx: &Context) {
        if let Some(t) = self.folders.dirty {
            let remaining = Duration::from_millis(650).saturating_sub(t.elapsed());
            if !remaining.is_zero() {
                ctx.request_repaint_after(remaining);
                return;
            }
            if let Err(e) = self.save_drafts() {
                self.error = true;
                self.notice = format!("Не удалось сохранить черновик · {e}");
            }
            self.folders.dirty = None;
        }
    }
    pub(super) fn folder_bar(&mut self, ui: &mut Ui) {
        let title = if self.folders.unread {
            Some("Непрочитанные")
        } else {
            self.folders
                .active
                .and_then(|i| self.folders.items.get(i))
                .map(|f| f.title.as_str())
        };
        if let Some(title) = title
            && ui
                .add(Button::new(format!("Все чаты   /   {title}    ×")).truncate())
                .clicked()
        {
            self.folders.reset();
        }
    }
    pub(super) fn folder_window(&mut self, ctx: &Context) {
        if !self.folders.open {
            return;
        }
        let mut open = true;
        let mut save = false;
        let mut archive = false;
        let mut close = false;
        let f = &mut self.folders;
        let title = if f.edit.is_some() {
            "Добавить в папку"
        } else {
            "Папки и архив"
        };
        Window::new(title)
            .open(&mut open)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 60.).clamp(220., 370.));
                if f.edit.is_none() {
                    for (name, key) in [("Все чаты", 0), ("Непрочитанные", 1), ("Архив", 2)]
                    {
                        let n = self
                            .inbox
                            .rows
                            .iter()
                            .filter(|r| r.archived == (key == 2) && (key != 1 || r.unread > 0))
                            .count();
                        if ui
                            .add_sized(
                                [ui.available_width(), 34.],
                                Button::new(format!("{name}  ·  {n}")),
                            )
                            .clicked()
                        {
                            f.reset();
                            f.unread = key == 1;
                            archive = key == 2;
                            close = true;
                        }
                    }
                    ui.separator();
                }
                ScrollArea::vertical()
                    .max_height(ctx.screen_rect().height() * 0.32)
                    .show(ui, |ui| {
                        for (i, folder) in f.items.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                if let Some(chat) = f.edit {
                                    let mut has = folder.chats.contains(&chat);
                                    if ui.checkbox(&mut has, &folder.title).changed() {
                                        if has {
                                            folder.chats.push(chat);
                                        } else {
                                            folder.chats.retain(|c| *c != chat);
                                        }
                                        save = true;
                                    }
                                } else {
                                    if ui
                                        .add_sized(
                                            [ui.available_width() - 42., 33.],
                                            Button::new(format!(
                                                "{}    {}",
                                                folder.title,
                                                folder.chats.len()
                                            ))
                                            .truncate(),
                                        )
                                        .clicked()
                                    {
                                        f.active = Some(i);
                                        f.unread = false;
                                        close = true;
                                    }
                                    if ui.button("×").on_hover_text("Удалить папку").clicked()
                                    {
                                        f.delete = Some(i);
                                    }
                                }
                            });
                        }
                    });
                if let Some(i) = f.delete {
                    ui.label("Удалить папку? Переписки останутся.");
                    ui.horizontal(|ui| {
                        if btn(ui, "Удалить", RED) {
                            f.items.remove(i);
                            f.reset();
                            f.delete = None;
                            save = true;
                        }
                        if ui.button("Отмена").clicked() {
                            f.delete = None;
                        }
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        TextEdit::singleline(&mut f.name)
                            .char_limit(48)
                            .hint_text("Новая папка")
                            .desired_width(ui.available_width() - 89.),
                    );
                    let title = f.name.trim();
                    let allowed = !title.is_empty()
                        && !f
                            .items
                            .iter()
                            .any(|existing| existing.title.to_lowercase() == title.to_lowercase());
                    if (ui.add_enabled(allowed, Button::new("Создать")).clicked()
                        || (edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))))
                        && allowed
                    {
                        f.items.push(Folder {
                            title: title.into(),
                            chats: f.edit.into_iter().collect(),
                        });
                        f.name.clear();
                        save = true;
                    }
                });
                if f.edit.is_some() && btn(ui, "Готово", self.colors.accent) {
                    close = true;
                }
            });
        if save
            && let Some(n) = &self.node
            && let Err(e) = n.local_set("native-folders", &serde_json::to_vec(&f.items).unwrap())
        {
            self.notice = format!("Не удалось сохранить папки · {e}");
            self.error = true;
        }
        f.open = open && !close && !ctx.input(|i| i.key_pressed(Key::Escape));
        if archive {
            self.navigate(Tab::Archive);
        }
    }
}
