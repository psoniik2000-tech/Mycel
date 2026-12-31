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
    let fallbacks = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .get_mut(&FontFamily::Name("Semibold".into()))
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
        ctx.set_visuals(v);
    }
}
const THEMES: [(&str, &str); 4] = [
    ("system", "Системная"),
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
    let c = r.center_top() + vec2(0., 16.);
    if selected || response.hovered() {
        p.rect_filled(
            Rect::from_center_size(c, vec2(w.min(56.), 31.)),
            16,
            if selected {
                palette.rail.lerp_to_gamma(palette.accent, 0.2)
            } else {
                palette.selected
            },
        );
    }
    let ink = if selected {
        palette.label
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
    glyph(p, c, name, 22., ink);
    p.text(
        r.center_bottom() - vec2(0., 2.),
        Align2::CENTER_BOTTOM,
        label,
        if selected {
            bold(11.5)
        } else {
            FontId::proportional(11.5)
        },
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
            theme: if cfg!(target_os = "android") { 0 } else { 2 },
            accent: 0,
            light_wall: Wallpaper::Plain,
            wall: Wallpaper::Mycel,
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
        ui.horizontal_wrapped(|ui| {
            for (i, (_, name)) in THEMES.iter().enumerate() {
                ui.selectable_value(&mut self.theme, i, *name);
            }
        });
        ui.label("Цвет акцента");
        ui.horizontal_wrapped(|ui| {
            for (i, (_, name, c)) in ACCENTS.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(33.), Sense::click());
                resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, *name));
                ui.painter().circle_filled(r.center(), 12., *c);
                if i == self.accent {
                    ui.painter()
                        .circle_stroke(r.center(), 15., Stroke::new(2.0_f32, *c));
                }
                if resp.on_hover_text(*name).clicked() {
                    self.accent = i;
                }
            }
        });
        let palette = self.palette(ui.ctx());
        ui.checkbox(&mut self.animations, "Анимации");
        ui.label(format!("Размер сообщений · {} px", self.size));
        ui.add(Slider::new(&mut self.size, 12..=24).show_value(false));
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
        let h = sample[0].size().y + sample[1].size().y + 60.;
        let (r, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
        let current = self.wallpaper(palette.light);
        art.wall(ui.painter(), r, *current, palette);
        let mut y = r.top() + 10.;
        for (i, body) in sample.into_iter().enumerate() {
            let size = body.size() + vec2(22., 16.);
            let x = if i == 0 {
                r.left() + 10.
            } else {
                r.right() - size.x - 10.
            };
            let bubble = Rect::from_min_size(pos2(x, y), size);
            ui.painter().rect_filled(
                bubble,
                12,
                if i == 0 { palette.theirs } else { palette.mine },
            );
            ui.painter()
                .galley(bubble.min + vec2(11., 8.), body, palette.text);
            y += size.y + 8.;
        }
        use Wallpaper::*;
        ui.label(if palette.light {
            "Обои светлой темы"
        } else {
            "Обои тёмной темы"
        });
        ui.horizontal_wrapped(|ui| {
            for (wall, name) in [
                (Mycel, "Грибница"),
                (Plain, "Стандартный"),
                (Sage, "Шалфей"),
                (Sky, "Небо"),
                (Mint, "Мята"),
                (Dawn, "Рассвет"),
                (Lilac, "Сирень"),
                (Dots, "Точки"),
                (Photo, "Фото"),
            ] {
                if wall == Photo && art.photo[palette.light as usize].is_none() {
                    continue;
                }
                let (r, response) = ui.allocate_exact_size(vec2(76., 53.), Sense::click());
                response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
                art.wall(ui.painter(), r, wall, palette);
                ui.painter().rect_stroke(
                    r,
                    3,
                    Stroke::new(
                        1.5_f32,
                        if *current == wall {
                            palette.accent
                        } else {
                            palette.line
                        },
                    ),
                    StrokeKind::Inside,
                );
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    name,
                    FontId::proportional(11.),
                    palette.text,
                );
                if response.clicked() {
                    *current = wall;
                }
            }
        });
    }
}

pub(super) fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Semibold".into()))
}
pub(super) fn glyph(p: &Painter, c: Pos2, name: &str, size: f32, ink: Color32) {
    let ch = match name {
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
