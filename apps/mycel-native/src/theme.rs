use super::*;
pub(super) const RAIL: Color32 = Color32::from_rgb(18, 20, 24);
pub(super) fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    for file in [
        r"C:\Windows\Fonts\segoeui.ttf",
        "/system/fonts/Roboto-Regular.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(file) {
            fonts
                .font_data
                .insert("ui".into(), FontData::from_owned(bytes).into());
            fonts
                .families
                .get_mut(&FontFamily::Proportional)
                .unwrap()
                .insert(0, "ui".into());
            break;
        }
    }
    let mut add = |name: &str, data: &'static [u8], family: FontFamily| {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(data).into());
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.into());
    };
    add(
        "inter-cyrillic-ext-400-normal",
        include_bytes!("../assets/fonts/inter-cyrillic-ext-400-normal.ttf"),
        FontFamily::Proportional,
    );
    add(
        "inter-latin-ext-400-normal",
        include_bytes!("../assets/fonts/inter-latin-ext-400-normal.ttf"),
        FontFamily::Proportional,
    );
    add(
        "inter-cyrillic-400-normal",
        include_bytes!("../assets/fonts/inter-cyrillic-400-normal.ttf"),
        FontFamily::Proportional,
    );
    add(
        "inter-latin-400-normal",
        include_bytes!("../assets/fonts/inter-latin-400-normal.ttf"),
        FontFamily::Proportional,
    );
    add(
        "inter-cyrillic-ext-600-normal",
        include_bytes!("../assets/fonts/inter-cyrillic-ext-600-normal.ttf"),
        FontFamily::Name("Semibold".into()),
    );
    add(
        "inter-latin-ext-600-normal",
        include_bytes!("../assets/fonts/inter-latin-ext-600-normal.ttf"),
        FontFamily::Name("Semibold".into()),
    );
    add(
        "inter-cyrillic-600-normal",
        include_bytes!("../assets/fonts/inter-cyrillic-600-normal.ttf"),
        FontFamily::Name("Semibold".into()),
    );
    add(
        "inter-latin-600-normal",
        include_bytes!("../assets/fonts/inter-latin-600-normal.ttf"),
        FontFamily::Name("Semibold".into()),
    );
    add(
        "lucide",
        include_bytes!("../assets/fonts/lucide.ttf"),
        FontFamily::Name("Lucide".into()),
    );
    for (name, data) in [
        (
            "inter-500-latin",
            include_bytes!("../assets/fonts/inter-latin-500-normal.ttf").as_slice(),
        ),
        (
            "inter-500-cyrillic",
            include_bytes!("../assets/fonts/inter-cyrillic-500-normal.ttf").as_slice(),
        ),
    ] {
        add(name, data, FontFamily::Name("Medium".into()));
    }
    let fallbacks = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .get_mut(&FontFamily::Name("Semibold".into()))
        .unwrap()
        .extend(fallbacks);
    let fallbacks = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .get_mut(&FontFamily::Name("Medium".into()))
        .unwrap()
        .extend(fallbacks);
    ctx.set_fonts(fonts);
    Palette::default().apply(ctx);
    ctx.style_mut(|s| {
        s.spacing.button_padding = vec2(11., 7.);
        s.spacing.item_spacing = vec2(7., 7.);
        s.spacing.interact_size.y = 30.;
        for (k, size) in [
            (TextStyle::Body, 15.),
            (TextStyle::Button, 14.),
            (TextStyle::Heading, 20.),
            (TextStyle::Small, 12.),
        ] {
            s.text_styles.insert(k, FontId::proportional(size));
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Palette {
    pub light: bool,
    pub black: bool,
    pub accent: Color32,
    pub text: Color32,
    pub panel: Color32,
    pub field: Color32,
    pub rail: Color32,
    pub muted: Color32,
    pub line: Color32,
    pub background: Color32,
    pub selected: Color32,
    pub mine: Color32,
    pub theirs: Color32,
    pub label: Color32,
}
impl Default for Palette {
    fn default() -> Self {
        Self::new(false, false, GOLD)
    }
}
impl Palette {
    fn new(light: bool, black: bool, accent: Color32) -> Self {
        let color = |rgb: u32| Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
        let [
            text,
            panel,
            field,
            rail,
            muted,
            line,
            background,
            selected,
            theirs,
        ] = if light {
            [
                0x1d1f24, 0xfffdf9, 0xffffff, 0xefebe3, 0x70737b, 0xe6e1d6, 0xf7f5f0, 0xf1ece2,
                0xffffff,
            ]
        } else if black {
            [
                0xecebe7, 0x0b0b0d, 0x121317, 0x0, 0x8f939c, 0x1c1d22, 0x0, 0x17181c, 0x17181c,
            ]
        } else {
            [
                0xecebe7, 0x1b1e24, 0x22262d, 0x121418, 0x8f939c, 0x2a2e36, 0x16181d, 0x242830,
                0x23272f,
            ]
        }
        .map(color);
        let mine = if accent == GOLD {
            color(if light { 0xf6dcae } else { 0x6b4c1f })
        } else {
            if light {
                panel.lerp_to_gamma(accent, 0.4)
            } else {
                background.lerp_to_gamma(accent, 0.45)
            }
        };
        Self {
            light,
            black,
            accent,
            text,
            panel,
            field,
            rail,
            muted,
            line,
            background,
            selected,
            mine,
            theirs,
            label: text.lerp_to_gamma(accent, 0.4),
        }
    }
    pub fn apply(self, ctx: &Context) {
        let mut v = if self.light {
            Visuals::light()
        } else {
            Visuals::dark()
        };
        v.panel_fill = self.panel;
        v.window_fill = self.panel;
        v.extreme_bg_color = self.field;
        v.override_text_color = Some(self.text);
        v.weak_text_color = Some(self.muted);
        v.selection.bg_fill = self.mine;
        v.selection.stroke = Stroke::new(1.0_f32, self.label);
        v.hyperlink_color = self.label;
        v.window_corner_radius = 18.into();
        v.window_stroke = Stroke::new(1.0_f32, self.line);
        v.widgets.noninteractive.bg_stroke = v.window_stroke;
        for (w, fill) in [
            (&mut v.widgets.inactive, self.field),
            (&mut v.widgets.hovered, self.selected),
            (&mut v.widgets.active, self.mine),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.corner_radius = 10.into();
            w.bg_stroke = Stroke::new(1.0_f32, self.line);
        }
        ctx.style_mut(|style| style.spacing.window_margin = Margin::same(14));
        ctx.set_visuals(v);
    }
}
const THEMES: [(&str, &str); 4] = [
    ("system", "Как в системе"),
    ("light", "Светлая"),
    ("dark", "Тёмная"),
    ("amoled", "Чёрная"),
];
const ACCENTS: [(&str, &str, Color32); 6] = [
    ("amber", "Янтарный", GOLD),
    ("blue", "Синий", Color32::from_rgb(59, 130, 246)),
    ("green", "Зелёный", Color32::from_rgb(47, 168, 106)),
    ("red", "Красный", Color32::from_rgb(224, 82, 63)),
    ("purple", "Фиолетовый", Color32::from_rgb(139, 92, 246)),
    ("pink", "Розовый", Color32::from_rgb(224, 85, 156)),
];
pub(super) struct Art {
    pub photo: [Option<TextureHandle>; 2],
    logo: TextureHandle,
    tile: TextureHandle,
}
impl Art {
    pub fn new(ctx: &Context) -> Self {
        let icon = eframe::icon_data::from_png_bytes(include_bytes!(
            "../../mycel-app/src-tauri/icons/128x128.png"
        ))
        .unwrap();
        let logo = ctx.load_texture(
            "Mycel",
            ColorImage::from_rgba_unmultiplied([128, 128], &icon.rgba),
            TextureOptions::LINEAR,
        );
        // Original 120 pt hyphae pattern from look.tsx, rasterized once at 2x.
        let mut pixels = vec![Color32::TRANSPARENT; 240 * 240];
        let mut dot = |pt: Pos2, r: f32| {
            let x = pt.x * 2.;
            let y = pt.y * 2.;
            for j in y as usize - 6..=y as usize + 6 {
                for i in x as usize - 6..=x as usize + 6 {
                    let d = ((x - i as f32).powi(2) + (y - j as f32).powi(2)).sqrt();
                    let a = ((r * 2. + 0.5 - d).clamp(0., 1.) * 51.) as u8;
                    let pixel = &mut pixels[j * 240 + i];
                    if a > pixel.a() {
                        *pixel = Color32::from_rgba_unmultiplied(168, 224, 184, a);
                    }
                }
            }
        };
        for [x, y, a, b, u, v] in [
            [8., 20., 30., 24., 38., 44.],
            [38., 44., 46., 64., 68., 66.],
            [68., 66., 84., 68., 90., 84.],
            [38., 44., 40., 62., 24., 72.],
            [68., 66., 72., 46., 92., 38.],
            [92., 38., 112., 30., 110., 10.],
            [92., 38., 102., 44., 112., 50.],
            [24., 72., 22., 84., 20., 96.],
            [20., 96., 27., 104., 34., 112.],
            [60., 8., 54., 22., 68., 30.],
        ] {
            for i in 0..=120 {
                let t = i as f32 / 120.;
                let q = 1. - t;
                dot(
                    (vec2(x, y) * q * q + vec2(a, b) * 2. * q * t + vec2(u, v) * t * t).to_pos2(),
                    0.7,
                );
            }
        }
        for (x, y) in [(8., 20.), (90., 84.), (110., 10.), (68., 30.), (34., 112.)] {
            dot(pos2(x, y), 2.5);
        }
        let tile = ctx.load_texture(
            "Грибница",
            ColorImage::new([240, 240], pixels),
            TextureOptions::LINEAR_REPEAT,
        );
        Self {
            logo,
            tile,
            photo: [None, None],
        }
    }
    pub fn brand(&self, ui: &mut Ui, d: f32) {
        ui.add(Image::new((self.logo.id(), Vec2::splat(d))).corner_radius((d * 0.21) as u8));
    }
    pub fn wall(&self, p: &Painter, r: Rect, wall: Wallpaper, palette: Palette) {
        if wall == Wallpaper::Photo
            && let Some(texture) = &self.photo[palette.light as usize]
        {
            let size = texture.size_vec2();
            let scale = (r.width() / size.x).max(r.height() / size.y);
            let uv = Rect::from_center_size(pos2(0.5, 0.5), r.size() / size / scale);
            p.image(texture.id(), r, uv, Color32::WHITE);
            return;
        }
        let colors = if palette.light {
            match wall {
                Wallpaper::Mycel => [
                    [230, 236, 201],
                    [220, 233, 200],
                    [208, 225, 199],
                    [197, 223, 196],
                ],
                Wallpaper::Mint => [
                    [217, 237, 191],
                    [187, 224, 199],
                    [169, 220, 201],
                    [180, 211, 234],
                ],
                Wallpaper::Dawn => [
                    [251, 227, 192],
                    [247, 211, 192],
                    [242, 196, 189],
                    [205, 191, 224],
                ],
                Wallpaper::Lilac => [
                    [227, 212, 242],
                    [210, 209, 246],
                    [200, 211, 245],
                    [243, 211, 228],
                ],
                Wallpaper::Sky => [[207, 223, 234]; 4],
                Wallpaper::Sage => [[213, 224, 205]; 4],
                _ => [[247, 245, 240]; 4],
            }
        } else {
            match wall {
                Wallpaper::Mycel => [[20, 36, 29], [23, 33, 34], [28, 29, 41], [31, 26, 46]],
                Wallpaper::Mint => [[29, 56, 38], [20, 55, 49], [16, 54, 58], [23, 40, 68]],
                Wallpaper::Dawn => [[61, 43, 23], [59, 28, 41], [59, 28, 41], [33, 30, 69]],
                Wallpaper::Lilac => [[51, 35, 78], [26, 39, 80], [26, 39, 80], [60, 27, 46]],
                Wallpaper::Sky => [[20, 39, 57]; 4],
                Wallpaper::Sage => [[26, 42, 31]; 4],
                _ if palette.black => [[0, 0, 0]; 4],
                _ => [[22, 24, 29]; 4],
            }
        };
        if r.width() <= 0. || r.height() <= 0. {
            return;
        }
        let mut mesh = Mesh::default();
        for (pt, [red, green, blue]) in [
            r.left_top(),
            r.right_top(),
            r.left_bottom(),
            r.right_bottom(),
        ]
        .into_iter()
        .zip(colors)
        {
            mesh.colored_vertex(pt, Color32::from_rgb(red, green, blue));
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(2, 1, 3);
        p.add(mesh);
        if wall == Wallpaper::Dots {
            let p = p.with_clip_rect(p.clip_rect().intersect(r));
            for y in 0..=(r.height() / 11.) as usize {
                for x in 0..=(r.width() / 22.) as usize {
                    p.circle_filled(
                        r.min
                            + vec2(
                                5. + 22. * x as f32 + (y % 2) as f32 * 11.,
                                5. + 11. * y as f32,
                            ),
                        1.6,
                        if palette.light {
                            Color32::from_black_alpha(35)
                        } else {
                            Color32::from_white_alpha(42)
                        },
                    );
                }
            }
        }
        if wall != Wallpaper::Mycel {
            return;
        }
        p.image(
            self.tile.id(),
            r,
            Rect::from_min_size(Pos2::ZERO, r.size() / 120.),
            if palette.light {
                Color32::from_rgb(68, 99, 70)
            } else {
                Color32::WHITE
            },
        );
    }
}
pub(super) fn nav(
    ui: &mut Ui,
    tab: Tab,
    selected: bool,
    label: &str,
    w: f32,
    h: f32,
    palette: Palette,
) -> bool {
    let (r, response) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    let p = ui.painter();
    let c = r.center_top() + vec2(0., 23.);
    let progress = transition(ui, ("nav-press", label), selected, 0.28);
    let scale = if selected {
        0.75 + 0.25 * bezier(progress, [0.2, 0.9, 0.3, 1.2])
    } else {
        1.
    };
    if selected {
        p.rect_filled(
            Rect::from_center_size(c, vec2(w.min(54.), 30.) * scale),
            16,
            if selected {
                if ui.ctx().screen_rect().width() < 900. {
                    palette.panel
                } else {
                    palette.rail
                }
                .lerp_to_gamma(palette.accent, 0.18)
            } else {
                palette.selected
            },
        );
    }
    let ink = if selected {
        palette.label
    } else if response.hovered() {
        palette.text
    } else {
        palette.muted
    };
    let name = match tab {
        Tab::Chats => "chat",
        Tab::People => "people",
        Tab::Groups => "groups",
        Tab::Calls => "phone",
        Tab::Settings => "gear",
        Tab::Archive => "archive",
    };
    glyph(p, c, name, 22. * scale, ink);
    p.text(
        r.center_top() + vec2(0., 49.5),
        Align2::CENTER_CENTER,
        label,
        if selected { bold(11.5) } else { medium(11.5) },
        ink,
    );
    response.clicked()
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum Wallpaper {
    Mycel,
    Plain,
    Sage,
    Sky,
    Mint,
    Dawn,
    Lilac,
    Dots,
    Photo,
}
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Appearance {
    theme: usize,
    accent: usize,
    light_wall: Wallpaper,
    pub wall: Wallpaper,
    pub size: u8,
    pub animations: bool,
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: 0,
            accent: 0,
            light_wall: Wallpaper::Plain,
            wall: Wallpaper::Plain,
            size: 16,
            animations: true,
        }
    }
}
impl Appearance {
    pub fn set_look(&mut self, look: &str) {
        if let Some((a, b)) = look.split_once(' ')
            && let Some(i) = THEMES.iter().position(|v| v.0 == a)
            && let Some(j) = ACCENTS.iter().position(|v| v.0 == b)
        {
            self.theme = i;
            self.accent = j;
        }
    }
    pub fn look(self) -> String {
        format!(
            "{} {}",
            THEMES.get(self.theme).unwrap_or(&THEMES[2]).0,
            ACCENTS.get(self.accent).unwrap_or(&ACCENTS[0]).0
        )
    }
    pub fn palette(self, ctx: &Context) -> Palette {
        Palette::new(
            self.theme == 1 || self.theme == 0 && ctx.system_theme() == Some(Theme::Light),
            self.theme == 3,
            ACCENTS.get(self.accent).unwrap_or(&ACCENTS[0]).2,
        )
    }
    pub fn wallpaper(&mut self, light: bool) -> &mut Wallpaper {
        if light {
            &mut self.light_wall
        } else {
            &mut self.wall
        }
    }
    pub fn choose(&mut self, ui: &mut Ui, art: &Art) {
        let themes = THEMES.map(|v| v.1);
        let accents = ACCENTS.map(|v| v.1);
        choice(ui, "Тема", &mut self.theme, &themes);
        choice(ui, "Цвет акцента", &mut self.accent, &accents);
        let palette = self.palette(ui.ctx());
        toggle(ui, "Анимации", &mut self.animations, palette);
        section(ui, "Размер текста", palette.muted);
        let width = ui.available_width();
        let size = FontId::proportional(self.size as f32);
        let sample = ["Как тебе новые обои?", "Отлично, и читать удобно!"].map(|text| {
            ui.painter().layout(
                text.into(),
                size.clone(),
                palette.text,
                (width - 54.).max(40.),
            )
        });
        let h = sample[0].size().y + sample[1].size().y + 72.;
        let (r, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
        let current = self.wallpaper(palette.light);
        if *current == Wallpaper::Plain {
            ui.painter().rect_filled(r, 14, palette.background);
        } else {
            art.wall(ui.painter(), r, *current, palette);
        }
        let mut y = r.top() + 12.;
        for (i, body) in sample.into_iter().enumerate() {
            let size = body.size() + vec2(22., 20.);
            let x = if i == 0 {
                r.left() + 12.
            } else {
                r.right() - size.x - 12.
            };
            let bubble = Rect::from_min_size(pos2(x, y), size);
            ui.painter().rect_filled(
                bubble,
                12,
                if i == 0 {
                    palette.panel
                } else {
                    palette.panel.lerp_to_gamma(palette.accent, 0.25)
                },
            );
            ui.painter()
                .galley(bubble.min + vec2(11., 10.), body, palette.text);
            y += size.y + 8.;
        }
        let mut wall = *current;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 9.;
            ui.label(RichText::new(format!("Размер сообщений · {} px", self.size)).size(14.));
            let (r, resp) = ui.allocate_exact_size(vec2(width, 44.), Sense::click_and_drag());
            let track = r.shrink2(vec2(3., 18.));
            if let Some(pos) = resp.interact_pointer_pos() {
                self.size =
                    remap_clamp(pos.x, track.left() + 7.5..=track.right() - 7.5, 12.0..=24.0)
                        .round() as u8;
                resp.request_focus();
            }
            if resp.has_focus() {
                let delta = ui.input(|i| {
                    i.key_pressed(Key::ArrowRight) as i32 - i.key_pressed(Key::ArrowLeft) as i32
                });
                self.size = (self.size as i32 + delta).clamp(12, 24) as u8;
            }
            let x = remap_clamp(
                self.size as f32,
                12.0..=24.0,
                track.left() + 7.5..=track.right() - 7.5,
            );
            let p = ui.painter();
            p.rect(
                track,
                4,
                Color32::from_gray(if palette.light { 230 } else { 59 }),
                Stroke::new(1.0_f32, palette.muted),
                StrokeKind::Inside,
            );
            p.rect_filled(
                Rect::from_min_max(track.min, pos2(x, track.bottom())),
                4,
                palette.accent,
            );
            p.circle_filled(pos2(x, r.center().y), 7.5, palette.accent);
            resp.widget_info(|| WidgetInfo::slider(true, self.size as f64, "Размер сообщений"));
        });
        use Wallpaper::*;
        section(
            ui,
            if palette.light {
                "Обои светлой темы"
            } else {
                "Обои тёмной темы"
            },
            palette.muted,
        );
        let walls = [Plain, Sage, Sky, Dawn, Mint, Lilac, Dots, Mycel, Photo];
        let labels = [
            "Стандартные",
            "Шалфей",
            "Небо",
            "Рассвет",
            "Мята",
            "Сирень",
            "Точки",
            "Грибница",
            "Фото",
        ];
        let len = if art.photo[palette.light as usize].is_some() {
            9
        } else {
            8
        };
        let mut index = walls
            .iter()
            .position(|v| *v == wall)
            .unwrap_or_default()
            .min(len - 1);
        choice(ui, "Фон чата", &mut index, &labels[..len]);
        wall = walls[index];
        *self.wallpaper(palette.light) = wall;
    }
}

pub(super) fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Semibold".into()))
}
pub(super) fn glyph(p: &Painter, c: Pos2, name: &str, size: f32, ink: Color32) {
    let ch = match name {
        "circle-user-round" => '\u{e462}',
        "trash-2" => '\u{e18e}',
        "smartphone" => '\u{e163}',
        "shield-check" => '\u{e1ff}',
        "layers" => '\u{e529}',
        "database" => '\u{e0ad}',

        "chat" => '\u{e116}',
        "people" => '\u{e1a4}',
        "groups" => '\u{e40d}',
        "phone" => '\u{e133}',
        "gear" => '\u{e154}',
        "bell" => '\u{e059}',
        "palette" => '\u{e1dd}',
        "shield" => '\u{e158}',
        "lock" => '\u{e10b}',
        "wifi" => '\u{e1ae}',
        "devices" => '\u{e3a2}',
        "archive" => '\u{e041}',
        "camera" => '\u{e1a5}',
        "camera-off" => '\u{e1a6}',
        "screen" => '\u{e422}',
        "folder" => '\u{e0d7}',
        "profile" => '\u{e461}',
        "back" => '\u{e048}',
        "smile" => '\u{e164}',
        "clip" => '\u{e12d}',
        "link" => '\u{e102}',
        "hash" => '\u{e0ef}',
        "attach" => '\u{e13d}',
        "send" => '\u{e4f2}',
        "mic" => '\u{e118}',
        "audio" => '\u{e0f1}',
        "down" => '\u{e06d}',
        "expand" => '\u{e112}',
        "more" => '\u{e0b6}',
        "vertical" => '\u{e0b7}',
        "next" => '\u{e06f}',
        "close" => '\u{e1b2}',
        "check" => '\u{e06c}',
        "checks" => '\u{e38e}',
        "pin" => '\u{e259}',
        "muted" => '\u{e05a}',
        _ => {
            p.text(
                c,
                Align2::CENTER_CENTER,
                name,
                FontId::proportional(size),
                ink,
            );
            return;
        }
    };
    p.text(
        c,
        Align2::CENTER_CENTER,
        ch,
        FontId::new(size, FontFamily::Name("Lucide".into())),
        ink,
    );
}

pub(super) fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Medium".into()))
}

// CSS cubic-bezier uses x for elapsed time, not the curve parameter.
fn bezier(x: f32, [x1, y1, x2, y2]: [f32; 4]) -> f32 {
    if x <= 0. || x >= 1. {
        return x;
    }
    let sample = |t: f32, a: f32, b: f32| {
        let v = 1. - t;
        3. * v * v * t * a + 3. * v * t * t * b + t * t * t
    };
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..12 {
        let t = (lo + hi) * 0.5;
        if sample(t, x1, x2) < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    sample((lo + hi) * 0.5, y1, y2)
}

fn transition(
    ui: &Ui,
    key: impl std::hash::Hash,
    state: impl std::hash::Hash,
    seconds: f32,
) -> f32 {
    let id = ui.make_persistent_id(key);
    let state = egui::Id::new(state);
    let now = ui.input(|i| i.time);
    let enabled = ui.style().animation_time > 0.;
    let start = ui.data_mut(|d| {
        let previous = d.get_temp_mut_or_insert_with(id, || (state, now - 1.));
        if previous.0 != state {
            *previous = (state, now);
        }
        if !enabled {
            previous.1 = now - 1.;
        }
        previous.1
    });
    let t = ((now - start) as f32 / seconds).clamp(0., 1.);
    if t < 1. {
        ui.ctx().request_repaint();
    }
    t
}

pub(super) fn screen(
    ui: &mut Ui,
    state: impl std::hash::Hash,
    dx: f32,
    duration: f32,
    draw: impl FnOnce(&mut Ui),
) {
    let t = transition(ui, "screen", state, duration);
    let k = if dx == 0. {
        bezier(t, [0., 0., 0.58, 1.])
    } else {
        bezier(t, [0.2, 0.8, 0.2, 1.])
    };
    let rect = ui.available_rect_before_wrap();
    let mut child =
        ui.new_child(UiBuilder::new().max_rect(rect.translate(vec2(dx * (1. - k), 0.))));
    child.set_clip_rect(ui.clip_rect().intersect(rect.expand(10.)));
    child.set_opacity(if dx < 0. { 0.4 + 0.6 * k } else { k });
    draw(&mut child);
}

pub(super) fn wide_button(ui: &mut Ui, label: &str) -> bool {
    ui.add_sized(
        [ui.available_width(), 44.],
        Button::new(RichText::new(label).font(medium(15.))).corner_radius(12),
    )
    .clicked()
}

pub(super) fn section(ui: &mut Ui, label: &str, ink: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::hover());
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_uppercase(), medium(12.5), ink);
    job.sections[0].format.extra_letter_spacing = 0.65;
    let g = ui.painter().layout_job(job);
    ui.painter()
        .galley(r.min + vec2(2., 35. - g.size().y * 0.5), g, ink);
}

pub(super) fn form_check(ui: &mut Ui, label: &str, value: &mut bool, c: Palette) -> bool {
    let width = ui.available_width();
    let text = ui.painter().layout(
        label.to_owned(),
        FontId::proportional(14.),
        c.text,
        (width - 38.).max(40.),
    );
    let (r, mut response) =
        ui.allocate_exact_size(vec2(width, (text.size().y + 8.).max(36.)), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }

    let box_rect = Rect::from_center_size(r.left_center() + vec2(12., 0.), Vec2::splat(18.));
    ui.painter().galley(
        r.left_center() + vec2(34., -text.size().y * 0.5),
        text,
        c.text,
    );
    ui.painter().rect_filled(
        box_rect,
        2,
        if *value {
            c.accent
        } else {
            c.field.lerp_to_gamma(c.muted, 0.22)
        },
    );
    if *value {
        glyph(ui.painter(), box_rect.center(), "check", 13., RAIL);
    } else {
        ui.painter().rect_stroke(
            box_rect,
            2,
            Stroke::new(1.0_f32, c.muted),
            StrokeKind::Inside,
        );
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, *value, label));
    response.changed()
}

pub(super) fn toggle(ui: &mut Ui, label: &str, value: &mut bool, c: Palette) -> bool {
    let w = ui.available_width();
    let text = ui.painter().layout(
        label.to_owned(),
        FontId::proportional(14.),
        c.text,
        (w - 40.).max(60.),
    );
    let (r, mut resp) =
        ui.allocate_exact_size(vec2(w, 40.0_f32.max(text.size().y)), Sense::click());
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }
    ui.painter().galley(
        r.left_center() - vec2(0., text.size().y * 0.5),
        text,
        c.text,
    );
    let box_rect = Rect::from_center_size(r.right_center() - vec2(13., 0.), Vec2::splat(19.));
    if *value {
        ui.painter().rect_filled(box_rect, 2, c.accent);
        glyph(ui.painter(), box_rect.center(), "check", 18., RAIL);
    } else {
        ui.painter()
            .rect_filled(box_rect, 2, c.field.lerp_to_gamma(c.muted, 0.22));
        ui.painter().rect_stroke(
            box_rect,
            2,
            Stroke::new(1.0_f32, c.muted),
            StrokeKind::Inside,
        );
    }
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, *value, label));
    resp.changed()
}

pub(super) fn choice(ui: &mut Ui, label: &str, index: &mut usize, labels: &[&str]) {
    let mobile = ui.ctx().screen_rect().width() < 900.;
    ui.scope(|ui| {
        let w = ui.available_width();
        ui.spacing_mut().item_spacing.y = 6.;
        ui.label(RichText::new(label).size(14.));
        ui.spacing_mut().button_padding = vec2(12., 6.);
        ui.spacing_mut().interact_size.y = if mobile { 44. } else { 38. };
        let font = FontId::proportional(15.);
        ComboBox::from_id_salt(label)
            .width(w)
            .truncate()
            .selected_text(RichText::new(labels[*index]).font(font))
            .show_ui(ui, |ui| {
                for (i, name) in labels.iter().enumerate() {
                    ui.selectable_value(index, i, *name);
                }
            });
    });
}

pub(super) fn field(ui: &mut Ui, edit: TextEdit<'_>) -> Response {
    ui.add(
        edit.desired_width(f32::INFINITY)
            .font(FontId::proportional(16.))
            .margin(Margin::symmetric(14, 13)),
    )
}
pub(super) fn primary(ui: &mut Ui, label: &str, c: Palette, enabled: bool) -> bool {
    let ink = if c.accent == GOLD { RAIL } else { WHITE };
    let (r, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), 42.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let shadow = epaint::Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 0,
        color: c.accent.gamma_multiply(0.30),
    };
    ui.painter().add(shadow.as_shape(r, CornerRadius::same(12)));
    let bg = if resp.hovered() && enabled {
        c.accent.lerp_to_gamma(WHITE, 0.12)
    } else {
        c.accent
    };
    ui.painter().rect_filled(r, 12, bg);
    ui.painter()
        .text(r.center(), Align2::CENTER_CENTER, label, medium(14.), ink);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    enabled && resp.clicked()
}
pub(super) fn hint(ui: &mut Ui, label: &str, c: Palette) {
    ui.label(RichText::new(label).size(13.).color(c.muted));
}

// The backdrop and panel have independent timings in 0.6.3.
pub(super) fn dialog(
    ctx: &Context,
    key: &'static str,
    title: &str,
    c: Palette,
    draw: impl FnOnce(&mut Ui),
) -> bool {
    let id = egui::Id::new(key);
    let time = ctx.input(|i| i.time);
    let frame = ctx.cumulative_frame_nr();
    let animate = ctx.style().animation_time > 0.;
    let elapsed = ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_insert_with(id.with("opened"), || (time, frame));
        if state.1 + 1 < frame {
            state.0 = time;
        }
        state.1 = frame;
        if !animate {
            1.
        } else {
            (time - state.0) as f32
        }
    });
    let opacity = bezier((elapsed / 0.18).clamp(0., 1.), [0., 0., 0.58, 1.]);
    let progress = bezier((elapsed / 0.22).clamp(0., 1.), [0.2, 0.9, 0.3, 1.]);
    if progress < 1. {
        ctx.request_repaint();
    }
    let mut close = false;
    if opacity > 0. {
        ctx.layer_painter(LayerId::background()).add(PaintCallback {
            rect: ctx.screen_rect(),
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(blur_backdrop)),
        });
    }
    let screen = ctx.screen_rect();
    let width = (screen.width() - 32.).clamp(160., 440.);
    let pad = if width < 340. { 14 } else { 20 };
    let height = (screen.height() - 32.).min(screen.height() * 0.9).max(100.);
    let response = Modal::new(id)
        .backdrop_color(Color32::from_rgba_unmultiplied(
            10,
            10,
            16,
            (opacity * 107.) as u8,
        ))
        .frame(
            Frame::new()
                .inner_margin(Margin {
                    left: pad,
                    right: pad,
                    top: 8,
                    bottom: pad,
                })
                .fill(c.panel.gamma_multiply(progress))
                .stroke(Stroke::new(1.0_f32, c.line.gamma_multiply(progress)))
                .corner_radius(20)
                .shadow(ctx.style().visuals.window_shadow),
        )
        .show(ctx, |ui| {
            ui.set_opacity(progress);
            let body_height = (height - pad as f32 - 64.).max(36.);
            ui.set_max_height(body_height + 54.);
            ui.set_width(width - 2. * pad as f32 - 2.);
            ui.spacing_mut().item_spacing.y = 10.;
            let (header, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
            let x = Rect::from_center_size(header.right_center() - vec2(13., 0.), Vec2::splat(42.));
            let hit = ui
                .interact(x, id.with("close"), Sense::click())
                .on_hover_text("Закрыть");
            if hit.hovered() {
                ui.painter().circle_filled(x.center(), 16., c.field);
            }
            glyph(ui.painter(), x.center(), "close", 18., c.muted);
            close = hit.clicked();
            let mut job = egui::text::LayoutJob::simple_singleline(title.into(), bold(17.), c.text);
            job.wrap = egui::text::TextWrapping::truncate_at_width((header.width() - 42.).max(40.));
            let text = ui.painter().layout_job(job);
            ui.painter().galley(
                header.left_center() - vec2(0., text.size().y * 0.5),
                text,
                c.text,
            );
            ScrollArea::vertical()
                .id_salt(key)
                .max_height(body_height)
                .show(ui, draw);
        });
    if progress < 1. {
        let scale = 0.94 + 0.06 * progress;
        ctx.transform_layer_shapes(
            response.response.layer_id,
            egui::emath::TSTransform::new(
                response.response.rect.center().to_vec2() * (1. - scale),
                scale,
            ),
        );
    }
    !close && !response.should_close()
}

// Only while a modal is visible. Downsample on the GPU, then interpolate back.
// No desktop capture, CPU pixel copies or texture state shared between contexts.
fn blur_backdrop(info: egui::PaintCallbackInfo, painter: &eframe::egui_glow::Painter) {
    use eframe::glow::{self, HasContext};
    let gl = painter.gl();
    let [w, h] = info.screen_size_px.map(|v| v as i32);
    if w < 32 || h < 32 || gl.version().major < 3 {
        return;
    }
    let original = painter.intermediate_fbo();
    // SAFETY: egui calls this on its render thread with the current GL context.
    // Keep the original framebuffer bound on exit, even if an allocation fails.
    unsafe {
        if gl.get_parameter_i32(glow::SAMPLES) > 1 {
            return;
        }
        let mut buffers = Vec::new();
        gl.disable(glow::SCISSOR_TEST);
        let mut previous = (original, w, h);
        let levels = if info.pixels_per_point > 1.8 { 4 } else { 3 };
        for level in 1..=levels {
            let Ok(fb) = gl.create_framebuffer() else {
                break;
            };
            let Ok(rb) = gl.create_renderbuffer() else {
                gl.delete_framebuffer(fb);
                break;
            };
            buffers.push((fb, rb));
            let (x, y) = (w >> level, h >> level);
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, x, y);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fb));
            gl.framebuffer_renderbuffer(
                glow::DRAW_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(rb),
            );
            if gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                break;
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, previous.0);
            gl.blit_framebuffer(
                0,
                0,
                previous.1,
                previous.2,
                0,
                0,
                x,
                y,
                glow::COLOR_BUFFER_BIT,
                glow::LINEAR,
            );
            previous = (Some(fb), x, y);
        }
        if previous.0 != original {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, previous.0);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, original);
            gl.blit_framebuffer(
                0,
                0,
                previous.1,
                previous.2,
                0,
                0,
                w,
                h,
                glow::COLOR_BUFFER_BIT,
                glow::LINEAR,
            );
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, original);
        gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        gl.enable(glow::SCISSOR_TEST);
        for (fb, rb) in buffers {
            gl.delete_framebuffer(fb);
            gl.delete_renderbuffer(rb);
        }
    }
}

#[test]
fn legacy_motion_stops_and_respects_disabled_setting() {
    let ctx = Context::default();
    let draw = |time: f64, selected: bool| {
        let mut result = 0.;
        let _ = ctx.run(
            RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    result = transition(ui, "tab", selected, 0.28);
                });
            },
        );
        result
    };
    assert_eq!(draw(0., false), 1.);
    assert_eq!(draw(0.1, true), 0.);
    assert!((draw(0.24, true) - 0.5).abs() < 0.001);
    assert_eq!(draw(0.4, true), 1.);
    ctx.style_mut(|s| s.animation_time = 0.);
    assert_eq!(draw(0.5, false), 1.);
    assert_eq!(bezier(1., [0.2, 0.8, 0.2, 1.]), 1.);
}

#[test]
fn form_check_wraps_and_toggles_once_on_small_screens() {
    let ctx = Context::default();
    install(&ctx);
    let mut value = false;
    let mut rect = Rect::NOTHING;
    for frame in 0..4 {
        let pos = rect.center();
        let events = if frame == 1 || frame == 2 {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: frame == 1,
                    modifiers: Modifiers::NONE,
                },
            ]
        } else {
            vec![]
        };
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 568.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let c = Appearance::default().palette(ctx);
                    let out = ui.scope(|ui| {
                        form_check(ui, "Константин Константинопольский", &mut value, c)
                    });
                    rect = out.response.rect;
                    assert!(rect.right() <= ui.max_rect().right() + 1.);
                    assert!(rect.height() > 22.);
                });
            },
        );
        assert_eq!(value, frame >= 2);
    }
}
