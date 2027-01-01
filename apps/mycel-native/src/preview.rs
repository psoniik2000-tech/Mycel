//! Optional screenshot fixture. Uses a new, offline profile and never opens hardware.
use super::*;
use winit::platform::windows::EventLoopBuilderExtWindows;

struct Preview {
    app: App,
    step: usize,
    frames: u32,
    dir: PathBuf,
}
const SHOTS: &[(&str, f32, f32)] = &[
    ("call", 1100., 703.),
    ("inbox", 1100., 703.),
    ("thread", 1100., 703.),
    ("row-menu", 392., 796.),
    ("folders", 392., 796.),
    ("contact", 392., 796.),
    ("create-group", 392., 796.),
    ("poll", 392., 796.),
    ("chat-settings", 392., 796.),
    ("phone", 392., 796.),
    ("strip", 320., 568.),
    ("emoji", 360., 738.),
    ("draft", 360., 532.),
    ("chat-phone", 320., 591.),
    ("call-history", 360., 720.),
    ("light", 1100., 703.),
    ("settings", 1100., 703.),
    ("lobby", 392., 796.),
    ("compact", 820., 475.),
    ("waiting", 1100., 703.),
    ("lost", 1100., 703.),
    ("incoming", 365., 718.),
    ("media", 392., 796.),
    ("photo", 392., 796.),
    ("backup", 392., 796.),
    ("contacts", 1100., 703.),
    ("small", 320., 568.),
    ("search", 360., 540.),
    ("short", 360., 354.),
    ("look-phone", 360., 738.),
    ("threshold", 360., 568.),
    ("voice-small", 360., 716.),
    ("voice-pc", 1160., 810.),
    ("traffic", 392., 740.),
    ("call-more", 340., 566.),
    ("audio-popup", 366., 525.),
    ("privacy", 392., 796.),
    ("profile", 392., 796.),
    ("login-options", 392., 796.),
    ("notifications", 392., 796.),
    ("settings-list", 392., 796.),
    ("settings-pc", 1100., 703.),
    ("reference-home", 1100., 703.),
    ("reference-chat", 1100., 703.),
    ("reference-settings", 1100., 703.),
    ("reference-mobile", 392., 796.),
    ("reference-message", 392., 796.),
    ("reference-contact", 392., 796.),
    ("reference-contact-pc", 1100., 703.),
    ("reference-contact-small", 320., 568.),
    ("welcome", 392., 796.),
    ("login", 1100., 703.),
    ("restore", 392., 796.),
];
impl eframe::App for Preview {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if let Some(image) = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                if let Event::Screenshot { image, .. } = e {
                    Some(image.clone())
                } else {
                    None
                }
            })
        }) {
            let pixels: Vec<_> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            image::save_buffer(
                self.dir.join(format!("{}.png", SHOTS[self.step].0)),
                &pixels,
                image.width() as u32,
                image.height() as u32,
                image::ColorType::Rgba8,
            )
            .unwrap();
            self.frames = 0;
            self.step += 1;
        }
        let Some(&(name, w, h)) = SHOTS.get(self.step) else {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        };
        let app = &mut self.app;
        if self.frames == 0 {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(w, h)));
            app.appearance.set_look(if name == "light" {
                "light blue"
            } else {
                "dark amber"
            });
            app.appearance.animations = true;
            app.selected = Some(Some([2; 32]));
            app.tab = Tab::Chats;
            app.files.close_viewer();
            app.tools.contact = name.starts_with("reference-contact").then_some([3; 32]);
            if let Some(id) = app.tools.contact {
                app.preview_handle(id, "anna_smirnova");
            }
            app.tools.row_menu = None;
            app.tools.message_menu = None;
            app.folders.open = false;
            app.groups.open = false;
            app.show_poll = name == "poll";
            app.tools.chat_settings = name == "chat-settings";
            app.adding_contact = false;
            if matches!(name, "row-menu" | "folders" | "contact" | "create-group") {
                app.selected = None;
                match name {
                    "create-group" => app.group_form(""),
                    "row-menu" => app.tools.row_menu = Some(Some([3; 32])),
                    "folders" => app.folders.choose(None),
                    _ => app.adding_contact = true,
                }
            }
            app.sound = Default::default();
            app.find.clear();
            app.page = None;
            app.extras.picker = name == "emoji";
            if name == "call-history" {
                app.selected = Some(Some([3; 32]));
                let messages = &mut Arc::get_mut(&mut app.inbox).unwrap().rows[1].messages;
                messages[0].call = Some([1; 16]);
                messages[0].text = "Пропущенный вызов".into();
                messages[1].call = Some([2; 16]);
                messages[1].text = "Голосовой звонок  ·  06:12".into();
                messages[2].text =
                    "Ссылка https://github.com/psoniik2000-tech/Mycel/releases/tag/v0.8.3".into();
            }
            if name == "draft" {
                app.drafts.entry(Some([2; 32])).or_default().text = "Первая строка\nВторая строка и ещё несколько слов, чтобы проверить перенос\nГотово".into();
            } else if matches!(name, "thread" | "chat-phone") {
                app.drafts.remove(&Some([2; 32]));
                app.selected = Some(Some([3; 32]));
                if name == "chat-phone" {
                    app.appearance.set_look("light amber");
                }
            }
            if matches!(
                name,
                "call"
                    | "phone"
                    | "strip"
                    | "compact"
                    | "waiting"
                    | "lost"
                    | "small"
                    | "short"
                    | "call-more"
                    | "audio-popup"
            ) {
                app.sound.live = Some(Live {
                    id: [3; 16],
                    chat: Some([2; 32]),
                    stats: vec![mycel_core::LinkStats {
                        peer: [2; 32],
                        rtt_ms: 32,
                        loss: 0.01,
                        relay: false,
                    }],
                    peer: CallPeerState::Joined,
                    changed: Instant::now(),
                    connected: Some(Instant::now() - Duration::from_secs(142)),
                });
                app.sound.video = Some(Video::preview());
                app.sound.collapsed = name == "strip";
                app.sound.more = name == "call-more";
                app.sound.popup = name == "audio-popup";
                app.sound.listed = Some(Instant::now());
                if matches!(name, "waiting" | "lost") {
                    let l = app.sound.live.as_mut().unwrap();
                    l.changed = Instant::now() - Duration::from_secs(17);
                    l.stats.clear();
                    l.connected = None;
                    if name == "waiting" {
                        l.peer = CallPeerState::Waiting;
                    }
                }
            } else if name == "incoming" {
                app.sound.incoming = Some(Incoming {
                    video: false,
                    id: [3; 16],
                    chat: Some([2; 32]),
                    peer: [2; 32],
                    since: Instant::now(),
                });
            } else if name == "inbox" {
                app.navigate(Tab::Chats);
            } else if name == "contacts" {
                app.navigate(Tab::People);
            } else if name == "backup" {
                app.navigate(Tab::Settings);
                app.page = Some(Page::Backup);
            } else if name == "photo" {
                app.preview_photo(ctx);
            } else if name == "media" {
                app.extras.picker = true;
            } else if name.starts_with("reference-") {
                if name == "reference-home" {
                    let data = Arc::get_mut(&mut app.inbox).expect("fixture data");
                    data.profile = "Евгений".into();
                    data.rows.truncate(4);
                    data.people.truncate(4);
                    app.online.clear();
                    for (i, (title, preview, tint, unread, minutes)) in [
                        ("Мама", "Позвони, как будет время", 7, 2, 2),
                        ("Анна Смирнова", "В 8 у метро", 6, 1, 5),
                        ("Олег", "Держи", 4, 0, 100),
                        (
                            "Константин Константинопольский",
                            "Созвон перенесли на четверг, в 15:00 по Москве, ссылка будет позже",
                            2,
                            0,
                            3 * 1440,
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let row = &mut data.rows[i];
                        row.title = title.into();
                        row.unread = unread;
                        row.muted = i == 3;
                        row.lobby = None;
                        let id = row.chat.unwrap();
                        if let Some(p) = data.people.iter_mut().find(|p| p.0 == id) {
                            p.1 = title.into();
                        }
                        data.avatars.insert(id, (String::new(), tint));
                        if i == 1 {
                            app.online.insert(
                                id,
                                mycel_core::Presence {
                                    online: true,
                                    seen: None,
                                    link: Some(false),
                                    hidden: false,
                                },
                            );
                        }
                        row.messages.truncate(if i == 0 { 2 } else { 1 });
                        for (j, m) in row.messages.iter_mut().enumerate() {
                            m.mine = false;
                            m.text = if i == 0 && j == 0 {
                                "Ты поел?"
                            } else {
                                preview
                            }
                            .into();
                            m.ts = now() - (minutes + u64::from(i == 0 && j == 0)) * 60000;
                        }
                    }
                }
                if name.starts_with("reference-contact") {
                    app.tab = Tab::People;
                    let data = Arc::get_mut(&mut app.inbox).unwrap();
                    data.owner = Some(data.me);
                    data.members = data.people.iter().map(|p| p.0).collect();
                    if name == "reference-contact" {
                        data.people.rotate_left(1);
                    }
                    if name == "reference-contact-small" {
                        app.appearance.set_look("light blue");
                        data.people.iter_mut().find(|p| p.0 == [3; 32]).unwrap().1 =
                            "Анна Константинопольская".into();
                    }
                }
                if name == "reference-message" {
                    let r = &app.inbox.rows[0];
                    app.tools.message_menu = Some((r.chat, r.messages[0].id));
                }
                if matches!(name, "reference-chat" | "reference-settings") {
                    Arc::get_mut(&mut app.inbox).unwrap().rows[0].unread = 0;
                }
                app.selected = if matches!(
                    name,
                    "reference-home"
                        | "reference-mobile"
                        | "reference-contact"
                        | "reference-contact-pc"
                        | "reference-contact-small"
                ) {
                    None
                } else {
                    Some(Some([2; 32]))
                };
                if matches!(name, "reference-settings" | "reference-mobile") {
                    app.tab = Tab::Settings;
                }
            } else if matches!(name, "welcome" | "login" | "restore") {
                app.id = None;
                app.list.spaces.clear();
                app.node = None;
                app.auth.form = name == "login";
                if name == "restore" {
                    app.open_restore();
                }
                app.account.credentials.method = account::Method::Password;
            } else if matches!(
                name,
                "voice-small" | "voice-pc" | "traffic" | "settings-list" | "settings-pc"
            ) {
                app.navigate(Tab::Settings);
                app.sound.listed = Some(Instant::now());
                app.page = match name {
                    "traffic" => {
                        let mut t = traffic::Traffic::default();
                        app.net = t.sample(app.node.as_ref().unwrap(), false);
                        Some(Page::Network)
                    }
                    "settings-list" | "settings-pc" => None,
                    _ => Some(Page::Audio),
                };
            } else if matches!(name, "profile" | "login-options") {
                app.navigate(Tab::Settings);
                app.profile = "Евгений".into();
                app.page = Some(if name == "profile" {
                    Page::Profile
                } else {
                    Page::Access
                });
            } else if matches!(name, "notifications" | "privacy") {
                app.navigate(Tab::Settings);
                app.page = Some(if name == "notifications" {
                    Page::Program
                } else {
                    Page::Privacy
                });
            } else if name == "search" {
                app.find.start("план");
            } else if matches!(name, "settings" | "look-phone") {
                app.navigate(Tab::Settings);
                app.page = Some(Page::Look);
            }
        }
        if matches!(name, "settings-pc" | "settings") {
            app.selected = Some(Some([3; 32]));
        }
        if name == "threshold" {
            let state = Arc::new(voice::State::default());
            state.gate_power.store(0.0001_f32.to_bits(), Relaxed);
            app.sound.test = Some(voice::Test {
                state,
                input: true,
                done: Default::default(),
            });
            CentralPanel::default()
                .frame(Frame::new().fill(app.colors.panel).inner_margin(16))
                .show(ctx, |ui| app.sound.voice_parameters(ui));
            app.sound.test = None;
        } else {
            app.draw(ctx);
        }
        self.frames += 1;
        if self.frames == 18 {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
        }
        assert!(self.frames < 180, "No output from renderer");
        ctx.request_repaint();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Opens an isolated window for manual visual review"]
async fn render_fixture() {
    let dir = PathBuf::from(
        std::env::var_os("MYCEL_PREVIEW_DIR").expect("output directory for screenshots"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (node, _rx) = Node::open(
        &tmp.path().join("offline"),
        "preview",
        &mycel_core::Opts::default(),
    )
    .await
    .unwrap();
    node.create_space().unwrap();
    let demo = node.clone();
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1100., 703.])
            .with_active(false),
        event_loop_builder: Some(Box::new(|b| {
            b.with_any_thread(true);
        })),
        ..Default::default()
    };
    eframe::run_native(
        "Mycel · Проверка макета",
        opts,
        Box::new(move |cc| {
            cc.egui_ctx.set_pixels_per_point(1.);
            let mut app = App::new(tmp.path().join("profiles"), &cc.egui_ctx);
            app.node = Some(demo);
            app.id = Some("preview".to_owned());
            app.list.spaces.push(
                serde_json::from_value(serde_json::json!({"id":"preview","name":"Личные чаты"}))
                    .unwrap(),
            );
            app.unlocked = true;
            let mut data = Inbox {
                profile: "Андрей".into(),
                me: [1; 32],
                name: "Личные чаты".into(),
                ..Default::default()
            };
            data.avatars.insert(data.me, ("А".into(), 3));
            for (i, name) in [
                "Мария",
                "Никита",
                "Ирина",
                "Дмитрий",
                "Сергей",
                "Лиза",
                "Анастасия",
            ]
            .iter()
            .enumerate()
            {
                let id = [2 + i as u8; 32];
                let mut messages = vec![];
                for (j, text) in [
                    "Привет! 👋 Есть минутка?",
                    "Да, давай созвонимся 📞",
                    "Я отправила обновлённый план, посмотри, пожалуйста.",
                    "Сейчас открою, спасибо!",
                ]
                .into_iter()
                .enumerate()
                {
                    messages.push(Message {
                        media: None,
                        id: [i as u8 * 10 + j as u8; 32],
                        author: name.to_string(),
                        author_id: id,
                        mine: j % 2 == 1,
                        ts: now() - (6 - j as u64) * 60500,
                        text: text.into(),
                        status: 2,
                        quote: None,
                        reply: None,
                        forwarded: None,
                        sticker: None,
                        link: None,
                        edited: false,
                        video_call: false,
                        attachment: None,
                        transcript: None,
                        editable: true,
                        reactions: Vec::new(),
                        options: vec![],
                        choices: vec![],
                        multi: false,
                        anonymous: false,
                        closed: false,
                        pinned: false,
                        call: None,
                        expires: None,
                    });
                }
                data.people.push((id, name.to_string()));
                data.avatars.insert(id, (String::new(), (i as u8 + 1) % 8));
                if i % 2 == 0 {
                    app.online.insert(
                        id,
                        mycel_core::Presence {
                            online: true,
                            seen: None,
                            link: Some(false),
                            hidden: false,
                        },
                    );
                }
                data.rows.push(Row {
                    chat: Some(id),
                    title: name.to_string(),
                    unread: i % 3,
                    timer: 0,
                    muted: false,
                    archived: false,
                    pin: None,
                    readonly: false,
                    messages,
                    lobby: (i == 0).then_some(Lobby {
                        id: [3; 16],
                        peers: vec![id],
                        until: now() + 120000,
                    }),
                });
            }
            app.inbox = Arc::new(data);
            Ok(Box::new(Preview {
                app,
                dir,
                step: if std::env::var_os("MYCEL_PREVIEW_REFERENCE_ONLY").is_some() {
                    SHOTS
                        .iter()
                        .position(|shot| shot.0 == "reference-home")
                        .unwrap()
                } else {
                    0
                },
                frames: 0,
            }))
        }),
    )
    .unwrap();
    node.close().await;
}
