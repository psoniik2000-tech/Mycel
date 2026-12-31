use crate::{
    model::Id,
    video::{Cmd, Video},
};
use crate::{model::*, voice};
use eframe::egui::{self, Frame, *};
use mycel_core::{CallPeerState, Chat, Node};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use zeroize::Zeroizing;
#[path = "account_ui.rs"]
mod account_ui;
#[path = "archive_ui.rs"]
mod archive_ui;
#[path = "audio_ui.rs"]
mod audio_ui;
#[path = "auth_ui.rs"]
mod auth_ui;
#[path = "call_ui.rs"]
mod call_ui;
#[path = "chat_tools.rs"]
mod chat_tools;
#[path = "emoji.rs"]
mod emoji;
#[path = "folders.rs"]
mod folders;
#[path = "groups_ui.rs"]
mod groups_ui;
#[path = "legacy.rs"]
pub(crate) mod legacy;
#[path = "media_ui.rs"]
mod media_ui;
#[path = "message_extras.rs"]
mod message_extras;
#[cfg(all(test, windows))]
#[path = "preview.rs"]
mod preview;
#[path = "program.rs"]
mod program;
#[path = "settings.rs"]
mod settings;
#[path = "speech_ui.rs"]
mod speech_ui;
use settings::Page;
#[path = "theme.rs"]
mod theme;
use theme::*;

const PANEL: Color32 = Color32::from_rgb(27, 30, 36);

const DIM: Color32 = Color32::from_rgb(153, 158, 169);
const WHITE: Color32 = Color32::from_rgb(236, 235, 231);
const GREEN: Color32 = Color32::from_rgb(67, 205, 136);
const RED: Color32 = Color32::from_rgb(207, 45, 63);
const BLUE: Color32 = Color32::from_rgb(92, 100, 230);
const GOLD: Color32 = Color32::from_rgb(232, 163, 61);
fn boxy(color: Color32, pad: i8) -> Frame {
    Frame::new().fill(color).inner_margin(pad).corner_radius(10)
}
fn btn(ui: &mut Ui, label: &str, color: Color32) -> bool {
    ui.add(
        Button::new(
            RichText::new(label)
                .color(if color == GOLD { RAIL } else { WHITE })
                .strong(),
        )
        .min_size(vec2(0., 35.))
        .fill(color)
        .corner_radius(9),
    )
    .clicked()
}
fn avatar(p: &Painter, c: Pos2, r: f32, name: &str, online: bool) {
    let palette = [
        BLUE,
        Color32::from_rgb(90, 118, 153),
        Color32::from_rgb(148, 78, 162),
        Color32::from_rgb(34, 136, 127),
        Color32::from_rgb(189, 98, 63),
    ];
    let ix = name
        .bytes()
        .fold(0usize, |i, b| i.wrapping_mul(31).wrapping_add(b as usize));
    p.circle_filled(c, r, palette[ix % palette.len()]);
    let initial = name
        .trim()
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    p.text(
        c,
        Align2::CENTER_CENTER,
        initial,
        FontId::proportional(r * 1.03),
        WHITE,
    );
    if online {
        let d = c + vec2(r * 0.72, r * 0.72);
        p.circle_filled(d, r * 0.34, PANEL);
        p.circle_filled(d, r * 0.24, GREEN);
    }
}
fn icon_button(ui: &mut Ui, icon: &str, label: &str, off: bool, color: Color32, w: f32) -> bool {
    let (r, resp) = ui.allocate_exact_size(
        vec2(w, if icon == "end" && w > 60. { 50. } else { 42. }),
        Sense::click(),
    );
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    let p = ui.painter();
    let c = r.center();
    p.rect_filled(
        r,
        10,
        if resp.hovered() {
            color.gamma_multiply(1.45)
        } else {
            color
        },
    );
    let fg = if color == GOLD {
        RAIL
    } else if icon == "camera-off" {
        DIM
    } else if off {
        Color32::from_rgb(249, 116, 124)
    } else if color.r() > 196 && color.g() > 196 && color.b() > 196 {
        RAIL
    } else {
        WHITE
    };
    draw_icon(p, c, icon, fg, color, off);
    resp.on_hover_text(label).clicked()
}
fn draw_icon(p: &Painter, c: Pos2, icon: &str, fg: Color32, color: Color32, off: bool) {
    let stroke = Stroke::new(1.8_f32, fg);
    let line = |a: f32, b: f32, x: f32, y: f32| {
        p.line_segment([c + vec2(a, b), c + vec2(x, y)], stroke);
    };
    let arc = |a: f32, b: f32, r: f32, y: f32| {
        p.add(Shape::line(
            (0..=24)
                .map(|i| {
                    let t = a + (b - a) * i as f32 / 24.;
                    c + vec2(t.cos() * r, y + t.sin() * r)
                })
                .collect(),
            stroke,
        ));
    };
    match icon {
        "bell" => {
            arc(std::f32::consts::PI, std::f32::consts::TAU, 6., -2.);
            line(-6., -2., -8., 6.);
            line(6., -2., 8., 6.);
            line(-8., 6., 8., 6.);
            line(-1., 9., 1., 9.);
        }
        "palette" => {
            p.circle_stroke(c - vec2(1., 0.), 9., stroke);
            for (x, y) in [(-6., -1.), (-3., -5.), (2., -5.), (4., 0.)] {
                p.circle_filled(c + vec2(x, y), 1.4, fg);
            }
            p.circle_filled(c + vec2(5., 6.), 4., color);
            arc(2.4, 5.1, 3., 6.);
        }
        "shield" => {
            let pts = [
                (0., -10.),
                (8., -7.),
                (8., 0.),
                (6., 5.),
                (0., 10.),
                (-6., 5.),
                (-8., 0.),
                (-8., -7.),
                (0., -10.),
            ];
            p.add(Shape::line(
                pts.into_iter().map(|(x, y)| c + vec2(x, y)).collect(),
                stroke,
            ));
            line(-3., -1., -1., 2.);
            line(-1., 2., 4., -3.);
        }
        "lock" => {
            p.rect_stroke(
                Rect::from_center_size(c + vec2(0., 4.), vec2(15., 12.)),
                3,
                stroke,
                StrokeKind::Inside,
            );
            arc(std::f32::consts::PI, std::f32::consts::TAU, 5., -4.);
            line(-5., -4., -5., -1.);
            line(5., -4., 5., -1.);
            line(0., 3., 0., 5.);
        }
        "wifi" => {
            for radius in [6., 11., 16.] {
                arc(3.98, 5.45, radius, 9.);
            }
            p.circle_filled(c + vec2(0., 8.), 1.8, fg);
        }
        "devices" => {
            p.rect_stroke(
                Rect::from_center_size(c - vec2(2., 2.), vec2(18., 13.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
            line(-2., 4., -2., 8.);
            line(-7., 8., 1., 8.);
            p.rect_filled(
                Rect::from_center_size(c + vec2(7., 3.), vec2(10., 16.)),
                2,
                color,
            );
            p.rect_stroke(
                Rect::from_center_size(c + vec2(7., 3.), vec2(8., 14.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
        }
        "people" => {
            p.circle_stroke(c - vec2(2., 5.), 4., stroke);
            arc(std::f32::consts::PI, std::f32::consts::TAU, 8., 9.);
            line(7., -4., 10., -4.);
            line(8.5, -5.5, 8.5, -2.5);
        }
        "archive" => {
            p.rect_stroke(
                Rect::from_center_size(c + vec2(0., 2.), vec2(17., 14.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
            p.rect_stroke(
                Rect::from_center_size(c - vec2(0., 6.), vec2(20., 5.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
            line(-2., 0., 2., 0.);
        }
        "camera" | "camera-off" => {
            p.rect_filled(
                Rect::from_center_size(c - vec2(3., 0.), vec2(14., 13.)),
                3,
                fg,
            );
            p.add(Shape::convex_polygon(
                vec![
                    c + vec2(5., -2.),
                    c + vec2(11., -6.),
                    c + vec2(11., 6.),
                    c + vec2(5., 2.),
                ],
                fg,
                Stroke::NONE,
            ));
        }
        "screen" => {
            p.rect_stroke(
                Rect::from_center_size(c - vec2(0., 2.), vec2(21., 15.)),
                3,
                stroke,
                StrokeKind::Inside,
            );
            line(-5., 9., 5., 9.);
            line(0., 5., 0., 9.);
            line(0., 2., 0., -5.);
            line(-3., -2., 0., -5.);
            line(3., -2., 0., -5.);
        }
        "folder" => {
            let st = Stroke::new(1.8_f32, DIM);
            p.add(Shape::line(
                [
                    (-9., -7.),
                    (-3., -7.),
                    (0., -4.),
                    (8., -4.),
                    (9., -3.),
                    (9., 6.),
                    (8., 7.),
                    (-8., 7.),
                    (-9., 6.),
                    (-9., -7.),
                ]
                .into_iter()
                .map(|(x, y)| c + vec2(x, y))
                .collect(),
                st,
            ));
        }
        "profile" => {
            let st = Stroke::new(1.8_f32, DIM);
            p.circle_stroke(c, 9., st);
            p.circle_stroke(c - vec2(0., 2.), 3., st);
            p.add(Shape::line(
                vec![
                    c + vec2(-6., 6.),
                    c + vec2(-3., 3.5),
                    c + vec2(3., 3.5),
                    c + vec2(6., 6.),
                ],
                st,
            ));
        }
        "back" => {
            line(-9., 0., 9., 0.);
            line(-9., 0., -2., -7.);
            line(-9., 0., -2., 7.);
        }
        "smile" => {
            p.circle_stroke(c, 9.5, stroke);
            for x in [-3.5, 3.5] {
                p.circle_filled(c + vec2(x, -2.5), 1.25, fg);
            }
            p.add(Shape::line(
                vec![
                    c + vec2(-4., 2.),
                    c + vec2(-2., 4.),
                    c + vec2(2., 4.),
                    c + vec2(4., 2.),
                ],
                stroke,
            ));
        }
        "link" | "clip" => {
            let from = if icon == "clip" { -9. } else { -5. };
            let curve = |d: f32, points: &[(f32, f32)]| {
                p.add(Shape::line(
                    points
                        .iter()
                        .map(|(x, y)| c + vec2(d * (x + y) * 0.707, d * (y - x) * 0.707))
                        .collect(),
                    stroke,
                ));
            };
            curve(
                1.,
                &[
                    (from, -4.),
                    (8., -4.),
                    (10., -3.),
                    (11., -1.),
                    (11., 1.),
                    (10., 3.),
                    (8., 4.),
                    (-1., 4.),
                ],
            );
            if icon == "clip" {
                curve(
                    1.,
                    &[
                        (-4., 7.),
                        (-8., 7.),
                        (-11., 6.),
                        (-13., 3.),
                        (-13., 0.),
                        (-12., -2.),
                        (-9., -4.),
                    ],
                );
                curve(
                    1.,
                    &[
                        (-1., 4.),
                        (-4., 4.),
                        (-6., 3.),
                        (-6., 1.),
                        (-4., 0.),
                        (5., 0.),
                    ],
                );
            } else {
                curve(
                    -1.,
                    &[
                        (-1., -4.),
                        (8., -4.),
                        (10., -3.),
                        (11., -1.),
                        (11., 1.),
                        (10., 3.),
                        (8., 4.),
                        (1., 4.),
                    ],
                );
                line(-3., 3., 3., -3.);
            }
        }
        "hash" => {
            for y in [-3.5, 3.5] {
                line(-8., y, 8., y);
                line(y - 1.8, 8., y + 1.8, -8.);
            }
        }
        "attach" => {
            line(-8., 0., 8., 0.);
            line(0., -8., 0., 8.);
        }
        "send" => {
            for y in [-9., 9.] {
                line(-9., y, 10., 0.);
                line(-9., y, -5., 0.);
            }
            line(-5., 0., 10., 0.);
        }
        "mic" => {
            p.rect_filled(
                Rect::from_center_size(c - vec2(0., 3.), vec2(7., 13.)),
                4,
                fg,
            );
            arc(0., std::f32::consts::PI, 7., -1.);
            line(0., 6., 0., 10.);
            line(-4., 10., 4., 10.);
        }
        "audio" => {
            arc(std::f32::consts::PI, std::f32::consts::TAU, 9., 0.);
            for x in [-8., 8.] {
                p.rect_filled(
                    Rect::from_center_size(c + vec2(x, 4.), vec2(5., 10.)),
                    2,
                    fg,
                );
            }
        }
        "phone" => {
            p.add(Shape::line(
                [
                    (-9., -9.),
                    (-4., -9.),
                    (-2., -4.),
                    (-5., -2.),
                    (-3., 1.),
                    (1., 5.),
                    (3., 2.),
                    (9., 4.),
                    (9., 9.),
                    (4., 9.),
                    (-2., 7.),
                    (-7., 2.),
                    (-9., -4.),
                    (-9., -9.),
                ]
                .map(|(x, y)| c + vec2(x, y))
                .to_vec(),
                stroke,
            ));
        }
        "end" => {
            arc(3.7, 5.72, 13., 9.);
            for x in [-9., 9.] {
                p.rect_filled(Rect::from_center_size(c + vec2(x, 1.), vec2(6., 8.)), 2, fg);
            }
        }
        "groups" => {
            for y in [-7., -1., 5.] {
                line(-9., y, 0., y + 4.);
                line(0., y + 4., 9., y);
            }
            line(-9., -7., 0., -11.);
            line(0., -11., 9., -7.);
        }
        "down" => {
            line(-5., -2., 0., 3.);
            line(0., 3., 5., -2.);
        }
        "gear" => {
            p.circle_stroke(c, 7., stroke);
            p.circle_stroke(c, 2.4, stroke);
            for i in 0..8 {
                let v = Vec2::angled(std::f32::consts::TAU * i as f32 / 8.);
                p.line_segment([c + v * 7., c + v * 9.4], Stroke::new(3.2_f32, fg));
            }
        }
        "expand" => {
            for k in [-1., 1.] {
                line(9. * k, 3. * k, 9. * k, 9. * k);
                line(9. * k, 9. * k, 3. * k, 9. * k);
            }
        }
        "more" => {
            for x in [-7., 0., 7.] {
                p.circle_filled(c + vec2(x, 0.), 2., fg);
            }
        }
        _ => {
            p.text(
                c,
                Align2::CENTER_CENTER,
                icon,
                FontId::proportional(20.),
                fg,
            );
        }
    }
    if off || icon == "camera-off" {
        p.line_segment(
            [c + vec2(-10., 10.), c + vec2(10., -10.)],
            Stroke::new(4.5_f32, color),
        );
        line(-10., 10., 10., -10.);
    }
}
#[derive(Clone, Copy, PartialEq, Default)]
enum Tab {
    #[default]
    Chats,
    People,
    Groups,
    Calls,
    Settings,
    Archive,
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Draft {
    mentions: Vec<(String, Id)>,
    text: String,
    reply: Option<Id>,
    edit: Option<Id>,
    #[serde(skip)]
    sent: Option<String>,
}
struct Live {
    id: Call,
    chat: Chat,
    stats: Vec<mycel_core::LinkStats>,
    peer: CallPeerState,
    changed: Instant,
    connected: Option<Instant>,
}
struct Incoming {
    video: bool,
    id: Call,
    chat: Chat,
    peer: Id,
    since: Instant,
}
#[derive(Default)]
struct Sound {
    pending: bool,
    listed: Option<Instant>,
    test: Option<voice::Test>,
    focus: Option<Id>,
    audio: Option<voice::Audio>,
    live: Option<Live>,
    incoming: Option<Incoming>,
    seq: Arc<AtomicU64>,
    mic: String,
    out: String,
    tuning: voice::Tuning,
    tuning_dirty: bool,
    call_start_bytes: [u64; 4],
    weak_until: Option<Instant>,
    camera: Option<crate::video::Camera>,
    cameras: Vec<crate::video::Camera>,
    listing_cameras: Option<crate::video::Cameras>,
    mute: bool,
    deaf: bool,
    inputs: Vec<String>,
    outputs: Vec<String>,
    invite_open: bool,
    more: bool,
    popup: bool,
    expanded: bool,
    collapsed: bool,
    video: Option<Video>,
}
impl Sound {
    fn restart(&mut self, node: &Arc<Node>, ctx: &Context) {
        self.test = None;
        let levels = self
            .audio
            .as_ref()
            .map(|a| a.state.volumes.lock().unwrap().clone());
        self.audio = None;
        if self.live.is_none() && self.incoming.is_none() {
            return;
        }
        self.audio = Some(voice::Audio::start(
            ctx.clone(),
            self.live.as_ref().map(|l| (node.clone(), l.id)),
            voice::Settings {
                mic: self.mic.clone(),
                out: self.out.clone(),
                mute: self.mute || self.deaf,
                deaf: self.deaf && self.live.is_some(),
                tuning: self.tuning,
            },
            self.seq.clone(),
            self.video.as_ref().map(|v| v.tx.clone()),
        ));
        if let (Some(a), Some(levels)) = (&self.audio, levels) {
            *a.state.volumes.lock().unwrap() = levels;
        }
    }
    fn clear_live(&mut self) {
        self.focus = None;
        self.video = None;
        #[cfg(target_os = "android")]
        crate::android::call_service(None);
        self.invite_open = false;
        self.more = false;
        self.live = None;
        self.expanded = false;
        self.collapsed = false;
    }
    fn sent_chime(&self, enabled: bool) {
        if enabled
            && self.live.is_none()
            && self.incoming.is_none()
            && self.test.is_none()
            && !self.deaf
        {
            voice::sent_chime(self.out.clone());
        }
    }
    fn devices(&mut self) {
        self.listed = None;
        self.popup = true;
    }
    fn status(&self) -> (Color32, String) {
        let Some(l) = &self.live else {
            return (GREEN, "Входящий звонок".into());
        };
        let seconds = l.changed.elapsed().as_secs();
        if let Some(a) = &self.audio {
            let error = a.state.error.lock().unwrap();
            if !error.is_empty() {
                return (Color32::LIGHT_RED, error.clone());
            }
            if a.state.missing_output.load(Relaxed) {
                return (Color32::LIGHT_RED, "Устройство вывода не отвечает".into());
            }
            if !self.mute && !self.deaf && a.state.missing_mic.load(Relaxed) {
                return (Color32::LIGHT_RED, "Микрофон не отвечает".into());
            }
        }
        if l.stats.is_empty() {
            return match l.peer {
                CallPeerState::Waiting => (GOLD, "Ожидание ответа…".into()),
                CallPeerState::Declined => (DIM, "Вызов отклонён".into()),
                CallPeerState::Left => (DIM, "Собеседник вышел".into()),
                CallPeerState::Joined if seconds >= 8 => {
                    (Color32::LIGHT_RED, "Нет голосового маршрута".into())
                }
                CallPeerState::Joined if l.connected.is_some() => {
                    (GOLD, "Восстановление связи…".into())
                }
                CallPeerState::Joined => (GOLD, "Подключение голоса…".into()),
            };
        }
        if !self.deaf
            && seconds >= 9
            && let Some(a) = &self.audio
        {
            if l.stats.len() == 1
                && let Some((mic, _)) = a
                    .state
                    .remote_mics
                    .lock()
                    .unwrap()
                    .values()
                    .find(|(_, at)| at.elapsed() < Duration::from_secs(6))
            {
                return match mic {
                    voice::Mic::Muted => (DIM, "Микрофон собеседника выключен".into()),
                    voice::Mic::Missing => (GOLD, "Микрофон собеседника недоступен".into()),
                };
            }
            let heard = a.state.heard.load(Relaxed);
            if a.since.elapsed().as_millis() as u64 > heard + 8500 {
                return (GOLD, "Нет входящего звука".into());
            }
        }
        let ms = l.stats.iter().map(|s| s.rtt_ms).max().unwrap_or(0);
        if self.bars() <= 2 {
            (GOLD, format!("Нестабильная связь   {ms} мс"))
        } else {
            (GREEN, format!("Связь установлена   {ms} мс"))
        }
    }
    fn controls(&mut self, ui: &mut Ui, tx: &UnboundedSender<Action>, small: bool) {
        let Some(id) = self.live.as_ref().map(|l| l.id) else {
            return;
        };
        let w = if small {
            ((ui.available_width() - 35.) / 6.).clamp(23., 37.)
        } else {
            46.
        };
        let group = Color32::from_rgb(15, 15, 18);
        let frame = Frame::new()
            .fill(group)
            .inner_margin(3)
            .corner_radius(14)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 43, 49)));
        ui.spacing_mut().item_spacing.x = if small { 2. } else { 10. };
        let audio = |ui: &mut Ui, this: &mut Self| {
            ui.spacing_mut().item_spacing.x = 1.;
            if icon_button(
                ui,
                "mic",
                if this.mute {
                    "Включить микрофон"
                } else {
                    "Выключить микрофон"
                },
                this.mute,
                group,
                w,
            ) {
                this.mute = !this.mute;
                #[cfg(target_os = "android")]
                if !this.mute {
                    crate::android::microphone();
                }
            }
            if !small && icon_button(ui, "down", "Устройства", false, group, 25.) {
                this.devices();
            }
            if icon_button(ui, "audio", "Наушники", this.deaf, group, w) {
                this.deaf = !this.deaf;
            }
            if let Some(a) = &this.audio {
                a.state.muted.store(this.mute || this.deaf, Relaxed);
                a.state.deaf.store(this.deaf, Relaxed);
            }
        };
        if small {
            audio(ui, self);
        } else {
            frame.show(ui, |ui| {
                ui.horizontal(|ui| audio(ui, self));
            });
        }
        let media = |ui: &mut Ui, this: &mut Self| {
            ui.spacing_mut().item_spacing.x = 1.;
            if let Some(v) = &this.video {
                let showing = v.view.lock().unwrap().showing;
                for (screen, icon, label) in [
                    (false, "camera", "Камера"),
                    (true, "screen", "Демонстрация экрана"),
                ] {
                    let enabled = showing == Some(screen);
                    if icon_button(
                        ui,
                        if !screen && !enabled {
                            "camera-off"
                        } else {
                            icon
                        },
                        label,
                        false,
                        if enabled {
                            Color32::from_rgb(28, 131, 84)
                        } else {
                            group
                        },
                        w,
                    ) {
                        if enabled {
                            v.command(Cmd::Set(None));
                            #[cfg(target_os = "android")]
                            if screen {
                                crate::android::stop_projection();
                            }
                        } else {
                            #[cfg(not(target_os = "android"))]
                            v.command(Cmd::List(screen));
                            #[cfg(target_os = "android")]
                            crate::android::request_video(screen, v.tx.clone());
                        }
                    }
                }
            }
            if !small && icon_button(ui, "people", "Пригласить в звонок", false, group, w)
            {
                this.invite_open = true;
            }
            if !small && icon_button(ui, "expand", "Развернуть или свернуть", false, group, w)
            {
                this.expanded = !this.expanded
            }
            if icon_button(ui, "more", "Ещё", false, group, w) {
                this.more = !this.more;
            }
        };
        if small {
            media(ui, self);
        } else {
            frame.show(ui, |ui| {
                ui.horizontal(|ui| media(ui, self));
            });
        }
        if icon_button(ui, "end", "Покинуть звонок", false, RED, w + 18.) {
            let _ = tx.send(Action::Hang(id));
        }
    }
}
#[path = "search.rs"]
mod search;

pub struct App {
    #[cfg(windows)]
    shell: Option<crate::shell::Shell>,
    incoming_link: Option<String>,
    groups: groups_ui::Groups,
    extras: message_extras::Extras,
    tools: chat_tools::Tools,
    speech: speech_ui::Speech,
    account: account_ui::Account,
    notifications: crate::notices::Preferences,
    program: program::Program,
    page: Option<Page>,
    colors: Palette,
    art: Art,
    appearance: Appearance,
    auth: auth_ui::Auth,
    backup: archive_ui::Backup,
    note: Option<voice::Note>,
    files: media_ui::Files,
    folders: folders::Folders,
    root: PathBuf,
    list: crate::spaces::List,
    id: Option<String>,
    password: Zeroizing<String>,
    name: String,
    remember: bool,
    invite: String,
    busy: bool,
    notice: String,
    error: bool,
    node: Option<Arc<Node>>,
    tx: UnboundedSender<Action>,
    rx: UnboundedReceiver<Update>,
    task: Option<tokio::task::JoinHandle<()>>,
    inbox: Arc<Inbox>,
    photos: HashMap<Id, (u64, Option<TextureHandle>)>,
    limit: usize,
    online: HashMap<Id, mycel_core::Presence>,
    net: String,
    tab: Tab,
    selected: Option<Chat>,
    search: String,
    find: search::Search,
    drafts: HashMap<Chat, Draft>,
    profile: String,
    link: String,
    sound: Sound,
    focus: bool,
    last_input: Option<Instant>,
    poll: String,
    show_poll: bool,
    confirm: Option<(Id, bool)>,
    unlocked: bool,
    last_read: Option<(Chat, Id)>,
}
impl App {
    #[cfg(windows)]
    pub(crate) fn attach_shell(&mut self, shell: crate::shell::Shell) {
        self.shell = Some(shell);
    }
    pub fn new(root: PathBuf, ctx: &Context) -> Self {
        theme::install(ctx);
        let (tx, _) = mpsc::unbounded_channel();
        let (_, rx) = mpsc::unbounded_channel();
        let mut a = Self {
            #[cfg(windows)]
            shell: None,
            incoming_link: None,
            groups: Default::default(),
            extras: Default::default(),
            tools: Default::default(),
            speech: Default::default(),
            account: Default::default(),
            notifications: Default::default(),
            program: Default::default(),
            page: None,
            colors: Palette::default(),
            art: Art::new(ctx),
            appearance: Appearance::default(),
            auth: Default::default(),
            backup: Default::default(),
            note: None,
            files: Default::default(),
            folders: Default::default(),
            root,
            list: Default::default(),
            id: None,
            password: Zeroizing::default(),
            name: String::new(),
            remember: true,
            invite: String::new(),
            busy: false,
            notice: String::new(),
            error: false,
            node: None,
            tx,
            rx,
            task: None,
            inbox: Default::default(),
            photos: Default::default(),
            limit: 100,
            online: Default::default(),
            net: String::new(),
            tab: Tab::Chats,
            selected: None,
            search: String::new(),
            find: Default::default(),
            drafts: Default::default(),
            profile: String::new(),
            link: String::new(),
            sound: Default::default(),
            focus: false,
            last_input: None,
            poll: String::new(),
            show_poll: false,
            confirm: None,
            unlocked: false,
            last_read: None,
        };
        a.reload();
        if a.id.is_some() {
            a.login(ctx)
        }
        a
    }
    fn reload(&mut self) {
        match list(&self.root) {
            Ok(l) => {
                self.id = l
                    .last
                    .clone()
                    .filter(|id| l.space(id).is_some())
                    .or_else(|| l.spaces.first().map(|s| s.id.clone()));
                if !l.spaces.is_empty() {
                    self.account.net = account::Network::from_list(&l);
                }
                self.list = l;
            }
            Err(e) => {
                self.notice = e.to_string();
                self.error = true
            }
        }
    }
    fn login(&mut self, ctx: &Context) {
        let (tx, actions) = mpsc::unbounded_channel();
        let (updates, rx) = mpsc::unbounded_channel();
        self.busy = true;
        self.tx = tx;
        self.rx = rx;
        self.notice.clear();
        let login = Login {
            credentials: account::Credentials {
                method: self.account.credentials.method,
                space_name: self.account.credentials.space_name.clone(),
                directory: self.account.credentials.directory.clone(),
                phrase: std::mem::take(&mut self.account.credentials.phrase),
            },
            network: Some(self.account.net.clone()),
            root: self.root.clone(),
            id: self.id.clone(),
            name: self.name.clone(),
            password: std::mem::take(&mut self.password),
            remember: self.remember,
            invite: self.invite.clone(),
        };
        self.task = Some(tokio::spawn(serve(
            login,
            Pipe {
                tx: updates,
                ctx: ctx.clone(),
            },
            actions,
        )));
    }
    fn send(&self, a: Action) {
        if matches!(a, Action::Lock) && self.folders.dirty.is_some() {
            let _ = self.save_drafts();
        }
        let _ = self.tx.send(a);
    }
    fn clear_notices(&self, c: Chat) {
        let key = crate::notices::chat_id(&c);
        #[cfg(windows)]
        crate::win_popup::dismiss(Some(key), None);
        #[cfg(target_os = "android")]
        if let Some(space) = &self.id {
            crate::notices::push::clear_chat_notifications(space, &key);
        }
    }
    fn select(&mut self, c: Chat) {
        self.clear_notices(c);
        self.extras.picker = false;
        self.files.close_viewer();
        self.tools.scheduled = false;
        self.tools.pin = None;
        self.selected = Some(c);
        self.limit = 100;
        self.find.clear();
        if self.tab == Tab::Settings {
            self.tab = Tab::Chats;
        }
        self.sound.expanded = false;
        self.last_read = None;
        self.show_poll = false;
        self.poll.clear();
    }
    fn begin_call(&mut self, a: Action) {
        if !self.sound.pending && self.tx.send(a).is_ok() {
            self.sound.pending = true;
        }
    }
    fn accept(&mut self, id: Call) {
        self.begin_call(Action::Accept(id));
    }
    fn incoming_buttons(&mut self, ui: &mut Ui, id: Call, chat: Chat) {
        if self.sound.pending {
            ui.spinner();
            ui.label("Подключаемся…");
            return;
        }
        let live = self.sound.live.as_ref().map(|l| l.id);
        ui.spacing_mut().item_spacing.x = 9.;
        if ui
            .add_sized(
                [100., 41.],
                Button::new(
                    RichText::new(if live.is_some() {
                        "Перейти"
                    } else {
                        "Принять"
                    })
                    .strong()
                    .color(WHITE),
                )
                .fill(Color32::from_rgb(24, 128, 78))
                .corner_radius(12),
            )
            .clicked()
        {
            if let Some(old) = live {
                self.send(Action::Hang(old));
            }
            self.accept(id);
        }
        if ui
            .add_sized(
                [106., 41.],
                Button::new(RichText::new("Отклонить").strong().color(WHITE))
                    .fill(RED)
                    .corner_radius(12),
            )
            .clicked()
        {
            self.send(Action::Reject(id));
            self.sound.incoming = None;
            if self.sound.live.is_none() {
                self.sound.audio = None;
            }
            self.select(chat);
        }
    }
    fn poll_updates(&mut self, ctx: &Context) {
        while let Ok(u) = self.rx.try_recv() {
            match u {
                Update::Open(n) => {
                    self.sound.tuning = voice::Tuning::from_local(&n);
                    self.sound.tuning_dirty = false;
                    self.sound.camera = n
                        .local_get("native-camera")
                        .and_then(|b| serde_json::from_slice(&b).ok());
                    self.sound.cameras.clear();
                    self.sound.listing_cameras = None;
                    self.sound.mic.clear();
                    self.sound.out.clear();
                    if let Some(raw) = n.local_get("native-audio")
                        && let Ok((mic, out)) = serde_json::from_slice::<(String, String)>(&raw)
                    {
                        self.sound.mic = mic;
                        self.sound.out = out;
                    }

                    self.appearance = n
                        .local_get("native-appearance")
                        .and_then(|b| serde_json::from_slice(&b).ok())
                        .unwrap_or_default();
                    self.appearance.size = self.appearance.size.clamp(12, 24);
                    if let Some(raw) = n.setting("look")
                        && let Ok(v) = std::str::from_utf8(&raw)
                    {
                        self.appearance.set_look(v);
                    }
                    self.art.photo = WALL_KEYS.map(|key| {
                        n.local_get(key)
                            .and_then(|bytes| wallpaper_image(&bytes).ok())
                            .map(|im| ctx.load_texture(key, im, TextureOptions::LINEAR))
                    });
                    // The first native version shared one photo between both themes.
                    if *self.appearance.wallpaper(true) == Wallpaper::Photo
                        && self.art.photo[1].is_none()
                        && let Some(raw) = n.local_get(WALL_KEYS[0])
                        && n.local_set(WALL_KEYS[1], &raw).is_ok()
                    {
                        self.art.photo[1] = self.art.photo[0].clone();
                    }
                    self.load_speech(&n);
                    self.restore_folders(&n);
                    self.notifications = crate::notices::Preferences::load(&n);
                    self.reload();
                    self.account.init(&n, &self.list);
                    self.groups.spaces_mode = n.local_get("native-spaces-mode").map_or_else(
                        || {
                            self.id
                                .as_ref()
                                .and_then(|id| self.list.space(id))
                                .is_some_and(|s| s.name != "Личные чаты")
                        },
                        |v| v.as_slice() == [1],
                    );
                    #[cfg(windows)]
                    if let Some(id) = &self.id {
                        self.account.anchor =
                            anchor::Config::load(&crate::spaces::dir(&self.root, id))
                                .unwrap_or_default();
                    }
                    self.extras.emoji.load(&n);
                    self.node = Some(n);
                    self.name.clear();
                    self.auth = Default::default();
                    self.unlocked = true;
                    self.busy = false;
                    self.invite.clear();
                    self.focus = false;
                    self.last_input = None;
                    self.notice.clear();
                    if self.groups.open_group {
                        self.groups.open_group = false;
                        self.select(None);
                    }
                    if let Some(w) = self.groups.warning.take() {
                        self.notice = w;
                        self.error = true;
                    }
                }
                Update::Locked => {
                    #[cfg(windows)]
                    crate::win_popup::dismiss(None, None);
                    self.node = None;
                    self.busy = false;
                    if self.unlocked {
                        self.unlocked = false;
                        self.inbox = Default::default();
                        self.art.photo = [None, None];
                        self.photos.clear();
                        self.backup = Default::default();
                        self.note = None;
                        self.files = Default::default();
                        self.online.clear();
                        #[cfg(target_os = "android")]
                        crate::android::call_service(None);
                        self.sound = Default::default();
                        self.drafts.clear();
                        self.folders = Default::default();
                        self.tab = Tab::Chats;
                        self.selected = None;
                        self.notice.clear();
                        self.search.clear();
                        self.profile.clear();
                        self.tools = Default::default();
                        self.extras = Default::default();
                        self.speech = Default::default();
                        self.account = Default::default();
                        self.page = None;
                        self.link.clear();
                        self.find.clear();
                        self.poll.clear();
                        self.confirm = None;
                        self.invite.clear();
                        self.reload();
                        self.after_lock(ctx);
                    }
                }
                Update::Records(result) => self.records_result(result),
                Update::Reopen(target) => self.switch_to(target, false),
                Update::Group(result) => self.group_result(result),
                #[cfg(windows)]
                Update::Notice(note) => {
                    if note.call || self.selected != Some(note.chat) || !ctx.input(|i| i.focused) {
                        crate::notices::show(ctx, note, self.notifications, self.tx.clone());
                    }
                }
                #[cfg(windows)]
                Update::RemoveNotice(id) => {
                    crate::win_popup::dismiss(None, Some(crate::notices::key(&id)))
                }
                Update::Account(r) => self.account_result(r),
                Update::Speech(v) => self.speech_progress(v),
                #[cfg(target_os = "android")]
                Update::Picked(chat, files) => self.pick_sources(chat, files),
                Update::Progress(id, percent) => self.progress(id, percent),
                Update::Loaded(id, mode, result) => self.loaded(ctx, id, mode, result),
                Update::Uploaded(batch, result) => {
                    self.files.sending = false;
                    match result {
                        Ok(()) => self.sound.sent_chime(self.notifications.sent),
                        Err(e) => {
                            self.notice = format!(
                                "Отправка остановлена · {e:#}. Осталось файлов · {}",
                                batch.files.len()
                            );
                            self.error = true;
                            self.files.batch = Some(batch);
                        }
                    }
                }
                Update::Info(t) => {
                    self.notice = t;
                    self.error = false
                }
                Update::Error(e) => {
                    self.notice = e;
                    self.error = true;
                }
                Update::Select(c) => self.select(c),
                Update::Presence(online, net) => {
                    self.online = online;
                    self.net = net
                }
                Update::DeviceLink(link) => self.qr(ctx, "Привязка устройства", link),
                Update::Typing(t) => {
                    self.tools
                        .typing
                        .insert(t.chat, (t.from, t.voice, Instant::now()));
                    ctx.request_repaint_after(Duration::from_secs(5));
                }
                Update::Link(link) => {
                    self.link = link;
                    self.tab = Tab::People;
                    self.selected = None;
                }
                Update::Chime => self.sound.sent_chime(self.notifications.sent),
                Update::DraftFailed(c) => {
                    if let Some(d) = self.drafts.get_mut(&c) {
                        d.sent = None;
                    }
                }
                Update::DraftSent(c) => {
                    if let Some(d) = self.drafts.get_mut(&c)
                        && d.sent.take().as_ref() == Some(&d.text)
                    {
                        *d = Draft::default();
                        self.folders.changed();
                    }
                }
                Update::Wallpaper(image, light) => {
                    let i = light as usize;
                    self.art.photo[i] =
                        Some(ctx.load_texture(WALL_KEYS[i], image, TextureOptions::LINEAR));
                    *self.appearance.wallpaper(light) = Wallpaper::Photo;
                    self.save_appearance();
                }
                Update::Inbox(i) => {
                    if let Some(look) = &i.look
                        && self.tools.look.as_ref() != Some(look)
                    {
                        self.appearance.set_look(look);
                        self.tools.look = Some(look.clone());
                    }

                    if self.profile.is_empty() {
                        self.profile = i.profile.clone();
                        if let Some((avatar, color)) = i.avatars.get(&i.me) {
                            self.account.avatar = avatar.clone();
                            self.account.color = *color;
                        }
                    }
                    self.photos.retain(|id, _| i.photos.contains_key(id));
                    for (id, (ts, image)) in &i.photos {
                        if self.photos.get(id).is_none_or(|(prev, _)| prev != ts) {
                            let tex = image.as_deref().and_then(|b| portrait(ctx, b));
                            self.photos.insert(*id, (*ts, tex));
                        }
                    }
                    self.find.dirty = true;
                    self.inbox = i;
                }
                Update::Stats(id, state, v) => {
                    if let Some(l) = self.sound.live.as_mut().filter(|l| l.id == id) {
                        if state != l.peer || v.is_empty() != l.stats.is_empty() {
                            l.changed = Instant::now();
                        }
                        if !v.is_empty() {
                            l.connected.get_or_insert_with(Instant::now);
                        }
                        if v.iter().any(|s| s.loss > 0.06 || s.rtt_ms > 460) {
                            self.sound.weak_until = Some(Instant::now() + Duration::from_secs(8));
                        }
                        let weak = self.sound.weak_until.is_some_and(|t| t > Instant::now());
                        if let Some(a) = &self.sound.audio {
                            a.state.weak_link.store(weak, Relaxed);
                        }
                        if let Some(video) = &self.sound.video {
                            let _ = video.tx.try_send(Cmd::Limit(weak));
                        }
                        l.peer = state;
                        l.stats = v;
                    }
                }
                Update::Ring(id, chat, peer, video, sent) => {
                    let age = now().saturating_sub(sent);
                    if age >= 45_000 {
                        continue;
                    }
                    // A redial may replace the old lobby between two stats ticks.
                    if self
                        .sound
                        .live
                        .as_ref()
                        .is_some_and(|l| self.node.as_ref().and_then(|n| n.call_id()) != Some(l.id))
                    {
                        self.sound.clear_live();
                        self.sound.restart(self.node.as_ref().unwrap(), ctx);
                    }
                    if self.sound.live.as_ref().is_some_and(|l| l.id == id)
                        || self.sound.incoming.as_ref().is_some_and(|r| r.id == id)
                    {
                        continue;
                    }
                    self.sound.incoming = Some(Incoming {
                        video,
                        id,
                        chat,
                        peer,
                        since: Instant::now() - Duration::from_millis(age),
                    });
                    if self.sound.live.is_none() {
                        self.sound.restart(self.node.as_ref().unwrap(), ctx);
                    }
                    ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                        egui::UserAttentionType::Critical,
                    ));
                }
                Update::Stop(id) => {
                    if self.sound.incoming.as_ref().is_some_and(|i| i.id == id) {
                        #[cfg(target_os = "android")]
                        crate::notices::push::call_finished();
                        self.sound.incoming = None;
                        if self.sound.live.is_none() {
                            self.sound.audio = None;
                        }
                    }
                    if self.sound.live.as_ref().is_some_and(|l| l.id == id) {
                        self.sound.clear_live();
                        self.sound.restart(self.node.as_ref().unwrap(), ctx);
                    }
                }
                Update::CallError(e) => {
                    self.sound.pending = false;
                    self.notice = e;
                    self.error = true;
                }
                Update::Live(id, chat, camera) => {
                    self.sound.pending = false;
                    #[cfg(target_os = "android")]
                    {
                        crate::notices::push::call_finished();
                        crate::android::call_service(Some((id, self.tx.clone())));
                    }
                    self.note = None;
                    self.files.clip = None;
                    self.sound.incoming = None;
                    self.sound.video = Some(Video::start(
                        ctx.clone(),
                        self.node.as_ref().unwrap().clone(),
                        id,
                    ));
                    if camera && let Some(v) = &self.sound.video {
                        #[cfg(not(target_os = "android"))]
                        v.command(Cmd::List(false));
                        #[cfg(target_os = "android")]
                        crate::android::request_video(false, v.tx.clone());
                    }
                    self.sound.weak_until = None;
                    self.sound.call_start_bytes = self.node.as_ref().unwrap().call_traffic();
                    self.sound.collapsed = false;
                    self.sound.live = Some(Live {
                        id,
                        chat,
                        stats: vec![],
                        peer: CallPeerState::Waiting,
                        changed: Instant::now(),
                        connected: None,
                    });
                    self.sound.restart(self.node.as_ref().unwrap(), ctx);
                    self.select(chat);
                }
            }
        }
        if self
            .sound
            .incoming
            .as_ref()
            .is_some_and(|r| r.since.elapsed() > Duration::from_secs(45))
        {
            self.sound.incoming = None;
            if self.sound.live.is_none() {
                self.sound.audio = None;
            }
        }
        if let Some(a) = &self.sound.audio {
            a.state.waiting.store(
                self.sound.incoming.is_some() && self.sound.live.is_some(),
                Relaxed,
            );
        }
        #[cfg(target_os = "android")]
        if let (Some(n), Some(id)) = (&self.node, &self.id)
            && let Some(chat) = crate::notices::push::route(id, n)
        {
            self.send(Action::Go(chat));
        }
        if self.node.is_some() {
            let (focus, input) = ctx.input(|i| {
                (
                    i.focused,
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::Key { pressed: true, .. }
                                | Event::PointerButton { pressed: true, .. }
                                | Event::MouseWheel { .. }
                                | Event::Touch {
                                    phase: TouchPhase::Start,
                                    ..
                                }
                                | Event::Text(_)
                                | Event::Ime(ImeEvent::Commit(_))
                                | Event::WindowFocused(true)
                        )
                    }),
                )
            });
            let active = present(
                &mut self.last_input,
                Instant::now(),
                focus,
                input,
                self.sound.live.is_some(),
            );
            if self.focus != active {
                self.focus = active;
                self.send(Action::Active(active));
            }
            if focus
                && let Some(chat) = self.selected
                && let Some(r) = self
                    .inbox
                    .rows
                    .iter()
                    .find(|r| r.chat == chat && !r.readonly && r.unread > 0)
                && let Some(m) = r.messages.last()
                && self.last_read != Some((chat, m.id))
            {
                self.last_read = Some((chat, m.id));
                self.clear_notices(chat);
                self.send(Action::Read(chat));
            }
        }
    }
    fn go_back(&mut self, ctx: &Context) -> bool {
        if egui::Popup::is_any_open(ctx) {
            egui::Popup::close_all(ctx);
        } else if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        } else if self.tools.scanner.take().is_some()
            || self.tools.qr.take().is_some()
            || self.files.dismiss_viewer()
            || self.files.attach.take().is_some()
            || self.confirm.take().is_some()
            || self.tools.delete.take().is_some()
            || self.tools.admin.take().is_some()
            || self.tools.unlink.take().is_some()
        {
            return true;
        } else if self.sound.popup {
            self.sound.popup = false;
            self.sound.test = None;
        } else if self.sound.more {
            self.sound.more = false;
        } else if self.sound.invite_open {
            self.sound.invite_open = false;
        } else if self.sound.expanded {
            self.sound.expanded = false;
        } else if self.extras.picker {
            self.extras.picker = false;
        } else if self.folders.open {
            self.folders.open = false;
        } else if self.groups.switcher {
            self.groups.switcher = false;
        } else if self.groups.open && !self.groups.busy {
            self.groups.open = false;
        } else if self.tools.scheduled {
            self.tools.scheduled = false;
        } else if !self.tools.forward.is_empty() {
            self.tools.forward.clear();
        } else if self.show_poll {
            self.show_poll = false;
        } else if self.backup.restore && !self.backup.busy {
            self.backup = Default::default();
        } else if self.node.is_none() {
            if self.busy || self.backup.busy {
                return true;
            }
            if self.auth.form || self.id.is_some() {
                self.auth_back(self.id.is_some());
            } else {
                return false;
            }
        } else if self.find.open {
            self.find.clear();
        } else if self.selected.is_some() {
            self.selected = None;
        } else if self.page.take().is_some() {
            self.sound.test = None;
        } else if !self.search.is_empty() {
            self.search.clear();
        } else if self.tab != Tab::Chats {
            self.navigate(Tab::Chats);
        } else {
            return false;
        }
        true
    }
    fn navigate(&mut self, tab: Tab) {
        self.tab = tab;
        self.sound.test = None;
        self.page = None;
        self.selected = None;
        self.search.clear();
    }
    fn navigation(&mut self, ui: &mut Ui, vertical: bool) {
        ui.spacing_mut().item_spacing = if vertical { vec2(0., 19.) } else { Vec2::ZERO };
        let w = ui.available_width() / if vertical { 1. } else { 5. };
        if vertical {
            ui.add_space(9.);
            self.art.brand(ui, 40.);
            ui.add_space(4.);
        }
        for (tab, label) in [
            (Tab::Chats, "Чаты"),
            (Tab::People, "Контакты"),
            (Tab::Groups, "Группы"),
            (Tab::Calls, "Звонки"),
            (Tab::Settings, "Настройки"),
        ] {
            if nav(
                ui,
                tab,
                self.tab == tab || (tab == Tab::Chats && self.tab == Tab::Archive),
                label,
                w,
                54.,
                self.colors,
            ) {
                self.navigate(tab);
            }
        }
    }
    fn sidebar(&mut self, ui: &mut Ui) {
        let data = self.inbox.clone();
        ui.horizontal(|ui| {
            ui.set_height(42.);
            if self.tab == Tab::Archive
                && icon_button(ui, "back", "Назад", false, self.colors.panel, 32.)
            {
                self.navigate(Tab::Chats);
            }
            ui.heading(
                RichText::new(match self.tab {
                    Tab::Chats => "Чаты",
                    Tab::People => "Контакты",
                    Tab::Groups => "Группы",
                    Tab::Calls => "Звонки",
                    Tab::Archive => "Архив",
                    Tab::Settings => "Настройки",
                })
                .strong()
                .size(21.),
            );
            if self.tab == Tab::Chats {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 3.;
                    if icon_button(ui, "profile", "Профиль", false, self.colors.panel, 39.) {
                        self.navigate(Tab::Settings);
                    }
                    if icon_button(
                        ui,
                        "attach",
                        "Добавить контакт",
                        false,
                        self.colors.panel,
                        39.,
                    ) {
                        self.navigate(Tab::People);
                    }
                    if icon_button(ui, "folder", "Папки и архив", false, self.colors.panel, 39.)
                    {
                        self.folders.choose(None);
                    }
                });
            }
        });
        ui.separator();
        if self.tab == Tab::Settings {
            self.settings_index(ui);
            return;
        }
        boxy(self.colors.field, 0)
            .corner_radius(23)
            .stroke(Stroke::new(1.0_f32, self.colors.line))
            .inner_margin(Margin::symmetric(13, 10))
            .show(ui, |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .frame(false)
                        .vertical_align(Align::Center)
                        .desired_width(f32::INFINITY)
                        .hint_text("Поиск по чатам и сообщениям"),
                );
            });
        if self.tab == Tab::Chats {
            self.folder_bar(ui);
        }
        if self.tab == Tab::Groups {
            self.group_sidebar(ui);
        }
        let q = self.search.trim().to_lowercase();
        if self.tab == Tab::People {
            ui.horizontal_wrapped(|ui| {
                if btn(ui, "+ Контакт", self.colors.accent) {
                    self.send(Action::Invite(false));
                }
                if ui.button("Создать группу").clicked() {
                    self.group_form("");
                }
                self.scan_button(ui);
            });
            if !self.link.is_empty() {
                ui.label("Одноразовое приглашение");
                if ui.button("Показать QR-код").clicked() {
                    self.qr(ui.ctx(), "Приглашение", self.link.clone());
                }
                if ui.button("Копировать ссылку").clicked() {
                    copy(ui.ctx(), self.link.clone())
                }
                ui.add(TextEdit::singleline(&mut self.link).desired_width(f32::INFINITY));
            }
            ui.add(TextEdit::singleline(&mut self.invite).hint_text("Ссылка контакта"));
            if self.invite.trim().starts_with("mycel://device/") {
                if ui.button("Открыть привязку другого профиля").clicked() && self.can_switch()
                {
                    self.groups.add_profile = true;
                    self.incoming_link = Some(self.invite.trim().into());
                    self.busy = true;
                    self.send(Action::Lock);
                }
            } else if ui.button("Добавить по ссылке").clicked() {
                if self.invite.trim().starts_with("mycel://join/") {
                    let link = self.invite.trim().to_owned();
                    self.group_form(&link);
                } else {
                    self.send(Action::Join(self.invite.clone()));
                }
            }
            ScrollArea::vertical().show(ui, |ui| {
                self.people_directory(ui);
                for (id, name) in &data.people {
                    if name.to_lowercase().contains(&q)
                        && self.row(
                            ui,
                            name,
                            &presence_label(self.online.get(id), now()),
                            Some(*id),
                            false,
                            (0, None),
                        )
                    {
                        self.send(Action::Dm(*id));
                    }
                }
            });
            return;
        }
        if data.skipped > 0 {
            ui.colored_label(
                self.colors.accent,
                format!(
                    "Не удалось прочитать {} записей. Данные не удалены.",
                    data.skipped
                ),
            );
        }
        ScrollArea::vertical()
            .id_salt("threads")
            .max_height(ui.available_height().max(0.))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut count = 0;
                if self.tab == Tab::Calls {
                    let mut history: Vec<_> = data
                        .rows
                        .iter()
                        .filter(|r| r.title.to_lowercase().contains(&q))
                        .flat_map(|r| {
                            r.messages
                                .iter()
                                .filter(|m| m.call.is_some())
                                .map(move |m| (r, m))
                        })
                        .collect();
                    history.sort_by_key(|(_, m)| std::cmp::Reverse(m.ts));
                    count = history.len();
                    for (r, m) in history {
                        if self.row(
                            ui,
                            &r.title,
                            &format!("{}  ·  {}", m.text, time(m.ts)),
                            r.chat,
                            false,
                            (0, None),
                        ) {
                            self.select(r.chat);
                            self.tools.pin = Some(m.id);
                            self.limit = r.messages.len();
                        }
                    }
                }
                for r in &data.rows {
                    if self.tab == Tab::Calls {
                        break;
                    }
                    if (self.tab == Tab::Chats && !self.folders.passes(r))
                        || (self.tab == Tab::Groups && r.chat.is_some())
                        || r.archived != (self.tab == Tab::Archive)
                    {
                        continue;
                    }
                    let by_title = q.is_empty() || r.title.to_lowercase().contains(&q);
                    let last = if by_title {
                        r.messages.last()
                    } else {
                        let Some(m) = r.messages.iter().rev().find(|m| search::matches(m, &q))
                        else {
                            continue;
                        };
                        Some(m)
                    };
                    let active = r.lobby.as_ref().is_some_and(|l| l.until > now());
                    let draft;
                    let preview = if self
                        .sound
                        .incoming
                        .as_ref()
                        .is_some_and(|i| i.chat == r.chat)
                    {
                        "●  Входящий звонок"
                    } else if let Some(l) = self.sound.live.as_ref().filter(|l| l.chat == r.chat) {
                        if self.sound.bars() == 0 {
                            "⚠  Нет голосового маршрута"
                        } else if l.peer == CallPeerState::Waiting {
                            "Ожидание ответа…"
                        } else if l.peer == CallPeerState::Left {
                            "Собеседник вышел"
                        } else if l.peer == CallPeerState::Declined {
                            "Вызов отклонён"
                        } else if l.stats.is_empty() {
                            "Подключение голоса…"
                        } else {
                            "●  В звонке"
                        }
                    } else if active {
                        "●  В звонке"
                    } else if let Some(d) = self
                        .drafts
                        .get(&r.chat)
                        .filter(|d| d.edit.is_none() && !d.text.is_empty() && q.is_empty())
                    {
                        draft =
                            format!("Черновик · {}", d.text.chars().take(72).collect::<String>());
                        &draft
                    } else {
                        last.map_or("Нет сообщений", |m| m.text.as_str())
                    };
                    let title = if r.pin.is_some() {
                        format!("◆  {}", r.title)
                    } else {
                        r.title.clone()
                    };

                    if self.row(
                        ui,
                        &title,
                        preview,
                        r.chat,
                        self.selected == Some(r.chat),
                        (r.unread, last.map(|m| m.ts)),
                    ) {
                        self.select(r.chat);
                        if !by_title {
                            self.find.start(&self.search);
                        }
                    }
                    count += 1;
                }
                if count == 0 {
                    ui.add_space(32.);
                    ui.weak(if q.is_empty() {
                        if self.tab == Tab::Chats {
                            "Здесь пока нет чатов"
                        } else {
                            "Здесь пока пусто"
                        }
                    } else {
                        "Ничего не найдено"
                    });
                }
            });
    }
    fn dock(&mut self, ui: &mut Ui) {
        let data = self.inbox.clone();
        let card = boxy(self.colors.rail, 7).corner_radius(13);
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            if self.sound.live.is_some() {
                self.mini(ui);
                ui.separator();
            }
            ui.horizontal(|ui| {
                ui.set_height(46.);
                let (r, resp) = ui.allocate_exact_size(vec2(40., 42.), Sense::click());
                self.face(
                    ui.painter(),
                    r.center(),
                    18.,
                    &data.profile,
                    Some(data.me),
                    true,
                );
                if resp.on_hover_text("Профиль").clicked() {
                    self.navigate(Tab::Settings);
                }
                let w = (ui.available_width() - if self.sound.live.is_some() { 104. } else { 42. })
                    .max(45.);
                ui.allocate_ui_with_layout(vec2(w, 42.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing.y = 1.;
                    ui.add(Label::new(RichText::new(&data.profile).strong()).truncate());
                    let handle = if self.account.directory.username.is_empty() {
                        data.name.clone()
                    } else {
                        format!("@{}", self.account.directory.username)
                    };
                    ui.add(
                        Label::new(RichText::new(handle).size(12.).color(self.colors.muted))
                            .truncate(),
                    );
                });
                ui.spacing_mut().item_spacing.x = 2.;
                if self.sound.live.is_some() {
                    if icon_button(
                        ui,
                        "mic",
                        "Микрофон",
                        self.sound.mute,
                        self.colors.rail,
                        31.,
                    ) {
                        self.sound.mute = !self.sound.mute;
                    }
                    if icon_button(
                        ui,
                        "audio",
                        "Наушники",
                        self.sound.deaf,
                        self.colors.rail,
                        31.,
                    ) {
                        self.sound.deaf = !self.sound.deaf;
                    }
                    if let Some(a) = &self.sound.audio {
                        a.state
                            .muted
                            .store(self.sound.mute || self.sound.deaf, Relaxed);
                        a.state.deaf.store(self.sound.deaf, Relaxed);
                    }
                }
                if icon_button(ui, "gear", "Настройки звука", false, self.colors.rail, 30.)
                {
                    self.sound.devices();
                }
            });
        });
    }
    fn face(&self, p: &Painter, c: Pos2, r: f32, name: &str, id: Chat, online: bool) {
        if let Some((_, Some(photo))) = id.and_then(|k| self.photos.get(&k)) {
            p.image(
                photo.id(),
                Rect::from_center_size(c, Vec2::splat(2. * r)),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        } else {
            if let Some((a, color)) = id.and_then(|k| self.inbox.avatars.get(&k)) {
                let initial = if a.is_empty() {
                    name.trim()
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string()
                } else {
                    a.clone()
                };
                p.circle_filled(c, r, account_ui::TINTS[*color as usize % 8]);
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    initial,
                    FontId::proportional(r * 1.03),
                    WHITE,
                );
            } else {
                avatar(p, c, r, name, false);
            }
        }
        if online {
            let d = c + vec2(r * 0.71, r * 0.71);
            p.circle_filled(d, 7.5, self.colors.panel);
            p.circle_filled(d, 5.5, GREEN);
        }
    }
    fn row(
        &self,
        ui: &mut Ui,
        title: &str,
        preview: &str,
        account: Chat,
        on: bool,
        (count, ts): (usize, Option<u64>),
    ) -> bool {
        let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::click());
        if ui.is_rect_visible(r) {
            let p = ui.painter();
            if on || res.hovered() {
                p.rect_filled(
                    r,
                    14,
                    if on {
                        self.colors.selected
                    } else {
                        self.colors.field
                    },
                );
            }
            self.face(
                p,
                r.left_center() + vec2(35., 0.),
                26.,
                title.trim_start_matches("◆  "),
                account,
                account.is_some_and(|id| self.online.get(&id).is_some_and(|p| p.online)),
            );
            let line = |text: &str, y: f32, size: f32, color: Color32, right: f32| {
                let mut job = egui::text::LayoutJob::simple_singleline(
                    text.lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(100)
                        .collect(),
                    FontId::proportional(size),
                    color,
                );
                job.wrap =
                    egui::text::TextWrapping::truncate_at_width((r.width() - 73. - right).max(5.));
                let g = p.layout_job(job);
                p.galley(r.left_center() + vec2(73., y - g.size().y * 0.5), g, color);
            };
            if let Some(ts) = ts.and_then(|ts| chrono::DateTime::from_timestamp_millis(ts as i64)) {
                let local = ts.with_timezone(&chrono::Local);
                let pattern = if local.date_naive() == chrono::Local::now().date_naive() {
                    "%H:%M"
                } else {
                    "%d.%m"
                };
                p.text(
                    r.right_center() - vec2(9., 11.),
                    Align2::RIGHT_CENTER,
                    local.format(pattern),
                    FontId::proportional(12.),
                    if count > 0 {
                        self.colors.label
                    } else {
                        self.colors.muted
                    },
                );
            }
            line(
                title,
                -11.,
                16.,
                self.colors.text,
                if ts.is_some() { 53. } else { 9. },
            );
            line(
                preview,
                12.,
                14.,
                if preview.starts_with('⚠') {
                    Color32::LIGHT_RED
                } else if preview.starts_with('●') {
                    GREEN
                } else if count > 0 {
                    self.colors.text
                } else {
                    self.colors.muted
                },
                if count > 0 { 38. } else { 9. },
            );
            if count > 0 {
                let c = r.right_center() + vec2(-19., 13.);
                p.circle_filled(c, 12., self.colors.accent);
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    count.min(99),
                    FontId::proportional(13.),
                    if self.colors.accent == GOLD {
                        RAIL
                    } else {
                        WHITE
                    },
                );
            }
        }
        res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
        res.clicked()
    }
    fn save_appearance(&mut self) {
        if let Some(n) = &self.node
            && let Ok(v) = serde_json::to_vec(&self.appearance)
            && let Err(e) = n.local_set("native-appearance", &v)
        {
            self.error = true;
            self.notice = e.to_string();
        }
    }
    fn mini(&mut self, ui: &mut Ui) {
        let Some(chat) = self.sound.live.as_ref().map(|l| l.chat) else {
            return;
        };
        let (col, status) = self.sound.status();
        let title = self
            .inbox
            .rows
            .iter()
            .find(|r| r.chat == chat)
            .map(|r| r.title.clone())
            .unwrap_or_default();
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (icon, _) = ui.allocate_exact_size(vec2(17., 21.), Sense::hover());
                call_ui::signal(
                    ui.painter(),
                    icon.left_center() + vec2(1., 0.),
                    col,
                    self.sound.bars(),
                );
                if ui
                    .add(
                        Button::new(RichText::new(&status).color(col).strong())
                            .frame(false)
                            .truncate(),
                    )
                    .on_hover_text(status)
                    .clicked()
                {
                    self.select(chat);
                }
            });
            ui.add(Label::new(RichText::new(title).color(self.colors.muted).size(13.)).truncate());
            if ui.ctx().screen_rect().width() < 700. {
                ui.horizontal(|ui| self.sound.controls(ui, &self.tx, true));
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    let w = ((ui.available_width() - 32.) / 5.).clamp(26., 66.);
                    if let Some(v) = &self.sound.video {
                        let showing = v.view.lock().unwrap().showing;
                        for (screen, icon, label) in [
                            (false, "camera", "Камера"),
                            (true, "screen", "Демонстрация экрана"),
                        ] {
                            let on = showing == Some(screen);
                            if icon_button(
                                ui,
                                if !screen && !on { "camera-off" } else { icon },
                                label,
                                false,
                                if on { GREEN } else { self.colors.field },
                                w,
                            ) {
                                if on {
                                    v.command(Cmd::Set(None));
                                    #[cfg(target_os = "android")]
                                    if screen {
                                        crate::android::stop_projection();
                                    }
                                } else {
                                    #[cfg(not(target_os = "android"))]
                                    v.command(Cmd::List(screen));
                                    #[cfg(target_os = "android")]
                                    crate::android::request_video(screen, v.tx.clone());
                                }
                            }
                        }
                    }
                    if icon_button(ui, "people", "Пригласить", false, self.colors.field, w)
                    {
                        self.sound.invite_open = true;
                    }
                    if icon_button(ui, "expand", "Развернуть", false, self.colors.field, w)
                    {
                        self.select(chat);
                        self.sound.expanded = true;
                        self.sound.collapsed = false;
                    }
                    if icon_button(ui, "end", "Покинуть звонок", false, RED, w + 12.)
                        && let Some(l) = &self.sound.live
                    {
                        self.send(Action::Hang(l.id));
                    }
                });
            }
        });
    }
    fn stage(&mut self, ui: &mut Ui, r: &Row) {
        let live = self.sound.live.as_ref().filter(|l| l.chat == r.chat);
        let lobby = r
            .lobby
            .as_ref()
            .filter(|l| l.until > now() && live.is_none_or(|v| v.id == l.id));
        if live.is_none() && lobby.is_none() {
            return;
        }
        let local = live.is_some();
        let ringing = self
            .sound
            .incoming
            .as_ref()
            .filter(|i| !local && lobby.is_some_and(|l| l.id == i.id))
            .map(|i| (i.id, i.chat, i.video));
        let mobile = ui.available_width() < 474.;
        let available = ui.available_height();
        if local && self.sound.collapsed {
            self.sound.call_strip(ui, &self.tx);
            return;
        }
        let h = if local && self.sound.expanded {
            available - 6.
        } else if available < 340. {
            100.
        } else {
            (available * 0.43).clamp(196., 382.)
        };
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), h.max(96.)), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect.expand2(vec2(10., 0.)), 0, Color32::BLACK);
        let area = Rect::from_min_max(rect.min + vec2(6., 33.), rect.max - vec2(6., 72.));
        if area.height() > 25. {
            self.call_people(ui, area, r, local, lobby);
        }
        let p = ui.painter();
        let (col, mut status) = if local {
            self.sound.status()
        } else if let Some((_, _, video)) = ringing {
            (
                GREEN,
                if video {
                    "Входящий видеозвонок"
                } else {
                    "Входящий звонок"
                }
                .into(),
            )
        } else {
            (GREEN, "Всё ещё в звонке".into())
        };
        if let Some(start) = self
            .sound
            .live
            .as_ref()
            .filter(|l| l.chat == r.chat)
            .and_then(|l| l.connected)
        {
            let t = start.elapsed().as_secs();
            status.push_str(&format!("    {:02}:{:02}", t / 60, t % 60));
        }
        let corner = rect.left_top() + vec2(15., 18.);
        let bars = if local { self.sound.bars() } else { 4 };
        call_ui::signal(p, corner, col, bars);
        let right = if local {
            let arrow = Rect::from_min_size(rect.right_top() - vec2(34., 0.), vec2(34., 35.));
            if self.sound.collapse_button(ui, arrow) {
                self.sound.expanded = false;
                self.sound.collapsed = true;
            }
            34.
        } else {
            0.
        };
        let talk = if local && self.sound.tuning.hold {
            let w = if cfg!(windows) { 110. } else { 87. };
            self.sound.talk_button(
                ui,
                Rect::from_min_size(rect.right_top() + vec2(-w - right - 4., 4.), vec2(w, 28.)),
            );
            w + 6.
        } else {
            0.
        };
        let status_rect = Rect::from_min_max(
            rect.left_top() + vec2(37., 5.),
            rect.right_top() + vec2(-4. - right - talk, 31.),
        );
        let text = p.layout(
            status.clone(),
            FontId::proportional(13.),
            col,
            f32::INFINITY,
        );
        let scale = (status_rect.width() / text.size().x.max(1.)).min(1.);
        p.with_clip_rect(status_rect).text(
            status_rect.left_center(),
            Align2::LEFT_CENTER,
            &status,
            FontId::proportional((13. * scale).max(10.)),
            col,
        );
        if local
            && ui
                .interact(status_rect, ui.id().with("voice-status"), Sense::click())
                .on_hover_text(format!("{status} · Подробнее"))
                .clicked()
        {
            self.sound.more = true;
        }
        let area = Rect::from_center_size(
            rect.center_bottom() - vec2(0., 38.),
            vec2(rect.width(), 52.),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(area)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let width = if local {
                    if mobile { area.width().min(255.) } else { 453. }
                } else if ringing.is_some() {
                    218.
                } else {
                    166.
                };
                ui.add_space(((area.width() - width) * 0.5).max(0.));
                if local {
                    self.sound.controls(ui, &self.tx, mobile)
                } else if let Some((id, chat, _)) = ringing {
                    self.incoming_buttons(ui, id, chat);
                } else if let Some(l) = lobby {
                    if self.sound.pending {
                        ui.spinner();
                        ui.label("Подключаемся…");
                    } else if self.sound.live.is_none() {
                        if btn(ui, "   Присоединиться   ", Color32::from_rgb(24, 128, 78))
                        {
                            self.accept(l.id);
                        }
                    } else {
                        ui.weak("Вы в другом звонке");
                    }
                }
            },
        );
    }
    fn thread(&mut self, ui: &mut Ui, r: &Row, mobile: bool) {
        let can_call = !r.readonly
            && self.sound.live.is_none()
            && self.sound.incoming.is_none()
            && !self.sound.pending
            && r.lobby.as_ref().is_none_or(|l| l.until <= now());
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.find.start("");
        }
        ui.horizontal(|ui| {
            if mobile {
                ui.spacing_mut().item_spacing.x = 2.;
            }
            if mobile && icon_button(ui, "back", "Назад", false, self.colors.panel, 26.) {
                self.selected = None;
                self.sound.expanded = false;
            }
            let (a, _) = ui.allocate_exact_size(vec2(43., 44.), Sense::hover());
            self.face(
                ui.painter(),
                a.center(),
                20.,
                &r.title,
                r.chat,
                r.chat
                    .is_some_and(|d| self.online.get(&d).is_some_and(|p| p.online)),
            );
            let reserve = if can_call {
                if mobile { 124. } else { 158. }
            } else {
                52.
            };
            let max_title = (ui.available_width() - reserve).max(52.);
            ui.vertical(|ui| {
                ui.set_max_width(max_title);
                ui.add(
                    Label::new(
                        RichText::new(&r.title)
                            .size(if mobile { 16. } else { 17. })
                            .strong(),
                    )
                    .truncate(),
                )
                .on_hover_text(&r.title);
                if let Some((from, voice, at)) = self.tools.typing.get(&r.chat)
                    && at.elapsed() < Duration::from_secs(5)
                {
                    let name = self
                        .inbox
                        .people
                        .iter()
                        .find(|p| p.0 == *from)
                        .map_or("", |p| p.1.as_str());
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            if r.chat.is_none() { name } else { "" },
                            if *voice {
                                "записывает голосовое…"
                            } else {
                                "печатает…"
                            }
                        ))
                        .size(12.)
                        .color(self.colors.label),
                    );
                } else if let Some(id) = r.chat {
                    let status = presence_label(self.online.get(&id), now());
                    ui.label(RichText::new(status).size(12.).color(
                        if self.online.get(&id).is_some_and(|p| p.online) {
                            self.colors.label
                        } else {
                            self.colors.muted
                        },
                    ));
                } else {
                    let n = self.inbox.members.len();
                    let suffix = match (n % 100, n % 10) {
                        (11..=14, _) => "участников",
                        (_, 1) => "участник",
                        (_, 2..=4) => "участника",
                        _ => "участников",
                    };
                    ui.add(
                        Label::new(
                            RichText::new(format!("{n} {suffix}"))
                                .size(12.)
                                .color(self.colors.muted),
                        )
                        .truncate(),
                    );
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("•••", |ui| {
                    if ui.button("Поиск по чату").clicked() {
                        self.find.start("");
                        ui.close();
                    }
                    if ui.button("Папки чата").clicked() {
                        self.folders.choose(Some(r.chat));
                        ui.close();
                    }
                    if r.chat.is_none()
                        && !r.readonly
                        && self.inbox.admins.contains(&self.inbox.me)
                        && ui.button("Изменить название").clicked()
                    {
                        self.groups.rename = Some(r.title.clone());
                        ui.close();
                    }
                    self.chat_tools(ui, r);
                    if ui
                        .button(if r.pin.is_none() {
                            "Закрепить"
                        } else {
                            "Открепить"
                        })
                        .clicked()
                    {
                        self.send(Action::Pin(r.chat, r.pin.is_none()));
                        ui.close();
                    }
                    if ui
                        .button(if r.archived {
                            "Вернуть из архива"
                        } else {
                            "В архив"
                        })
                        .clicked()
                    {
                        self.send(Action::Archive(r.chat, !r.archived));
                        self.selected = None;
                        ui.close();
                    }
                    if mobile
                        && !r.readonly
                        && self.sound.live.is_none()
                        && self.sound.incoming.is_none()
                        && !self.sound.pending
                        && r.lobby.as_ref().is_none_or(|l| l.until <= now())
                        && ui.button("Видеозвонок").clicked()
                    {
                        self.begin_call(Action::Start(r.chat, true));
                        ui.close();
                    }
                    if !r.readonly && ui.button("Создать опрос").clicked() {
                        self.show_poll = true;
                        ui.close();
                    }
                    if ui.button("Обновить").clicked() {
                        self.send(Action::Reload);
                        ui.close();
                    }
                });
                if can_call {
                    let bg = if mobile {
                        self.colors.panel
                    } else {
                        self.colors.field
                    };
                    let side = if mobile { 34. } else { 40. };
                    if icon_button(ui, "camera", "Видеозвонок", false, bg, side) {
                        self.begin_call(Action::Start(r.chat, true));
                    }
                    if icon_button(ui, "phone", "Позвонить", false, bg, side) {
                        self.begin_call(Action::Start(r.chat, false));
                    }
                }
                if !mobile
                    && ui.available_width() > 164.
                    && ui
                        .add_sized(
                            [150., 34.],
                            Button::new(RichText::new("Поиск по чату").color(self.colors.muted))
                                .fill(self.colors.field)
                                .corner_radius(10),
                        )
                        .on_hover_text("Ctrl+F")
                        .clicked()
                {
                    if self.find.open {
                        self.find.clear();
                    } else {
                        self.find.start("");
                    }
                }
            });
        });
        let hit = self.find.bar(ui, r, &mut self.tools.pin);
        if !self.find.open
            && let Some(mark) = r.messages.iter().rev().find(|m| m.pinned)
            && ui
                .add(Button::new(format!("Закреплено  ·  {}", mark.text)).truncate())
                .clicked()
        {
            self.tools.pin = Some(mark.id);
            self.limit = r.messages.len();
            self.find.clear();
        }
        self.stage(ui, r);
        if self.sound.expanded && self.sound.live.as_ref().is_some_and(|l| l.chat == r.chat) {
            return;
        }
        let searching = !self.find.is_empty();
        let replying = self
            .drafts
            .get(&r.chat)
            .is_some_and(|d| d.reply.is_some() || d.edit.is_some());
        let width = (ui.available_width() - 138.).max(40.);
        let font = TextStyle::Body.resolve(ui.style());
        let rows_height = self
            .drafts
            .get(&r.chat)
            .filter(|d| !d.text.is_empty())
            .map_or(20., |d| {
                ui.fonts(|f| {
                    f.layout(d.text.clone(), font.clone(), self.colors.text, width)
                        .size()
                        .y
                        .ceil()
                })
            });
        let field_height = rows_height.clamp(20., (ui.available_height() * 0.36).clamp(42., 132.));
        let reserve = if r.readonly {
            30.
        } else {
            field_height.max(42.) + if replying { 57. } else { 20. }
        };
        let h = (ui.available_height() - reserve).max(30.);
        let mut wall = ui.available_rect_before_wrap().expand2(vec2(10., 0.));
        wall.max.y = wall.min.y + h;
        self.art.wall(
            ui.painter(),
            wall,
            *self.appearance.wallpaper(self.colors.light),
            self.colors,
        );
        ScrollArea::vertical()
            .id_salt(("feed", r.chat, searching))
            .auto_shrink([false, false])
            .max_height(h)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add_space(6.);
                let mut day = String::new();
                if r.messages.is_empty() {
                    ui.add_space((h / 2. - 24.).max(0.));
                    ui.vertical_centered(|ui| {
                        boxy(self.colors.panel, 7).corner_radius(15).show(ui, |ui| {
                            ui.small("Здесь пока нет сообщений");
                        });
                    });
                }
                let (start, end) = if let Some(i) = hit {
                    (i.saturating_sub(30), (i + 31).min(r.messages.len()))
                } else {
                    (
                        r.messages.len().saturating_sub(self.limit),
                        r.messages.len(),
                    )
                };
                if !searching && start > 0 && ui.button("Загрузить предыдущие сообщения").clicked()
                {
                    self.limit += 100;
                }
                for (offset, m) in r.messages[start..end].iter().enumerate() {
                    let matched = hit == Some(start + offset);
                    if !matched
                        && self.tools.pin != Some(m.id)
                        && m.reactions.is_empty()
                        && let Some(head) = m.media.as_ref().and_then(|v| v.head)
                        && head >= start
                        && r.messages[head].expires.is_none_or(|t| t > now())
                    {
                        continue;
                    }
                    if m.expires.is_some_and(|t| t <= now()) {
                        continue;
                    }
                    let stamp = time(m.ts);
                    let (date, hour) = stamp.split_once("  ").unwrap_or(("", &stamp));
                    if date != day {
                        day = date.to_owned();
                        let (bar, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
                        ui.painter().rect_filled(
                            Rect::from_center_size(bar.center(), vec2(102., 26.)),
                            13,
                            Color32::from_black_alpha(100),
                        );
                        ui.painter().text(
                            bar.center(),
                            Align2::CENTER_CENTER,
                            date,
                            FontId::proportional(12.),
                            self.colors.text,
                        );
                    }
                    let bubble = ui.push_id(m.id, |ui| {
                        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                            let available = ui.available_width() - 12.;
                            let mut w = (available * 0.8).min(560.);
                            if m.mine {
                                let simple = m.attachment.is_none()
                                    && m.sticker.is_none()
                                    && m.link.is_none()
                                    && m.forwarded.is_none()
                                    && m.call.is_none()
                                    && m.quote.is_none()
                                    && m.options.is_empty()
                                    && m.reactions.is_empty();
                                if simple && m.text.len() < 1024 {
                                    let size = ui
                                        .painter()
                                        .layout_no_wrap(
                                            m.text.clone(),
                                            FontId::proportional(self.appearance.size as f32),
                                            self.colors.text,
                                        )
                                        .size();
                                    w = w.min((size.x.ceil() + 24.).max(128.));
                                }
                                ui.add_space((available - w).max(0.));
                            } else {
                                ui.add_space(4.);
                            }
                            let color = if m.mine {
                                self.colors.mine
                            } else {
                                self.colors.theirs
                            };
                            let mut radius = CornerRadius::same(16);
                            if m.mine {
                                radius.se = 4;
                            } else {
                                radius.sw = 4;
                            }
                            boxy(color, 0)
                                .stroke(if matched {
                                    Stroke::new(2.0_f32, self.colors.accent)
                                } else {
                                    Stroke::NONE
                                })
                                .corner_radius(radius)
                                .inner_margin(Margin::symmetric(11, 7))
                                .show(ui, |ui| {
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.set_max_width((w - 22.).max(60.));
                                        if m.mine {
                                            ui.set_min_width((w - 22.).max(60.));
                                        }
                                        ui.spacing_mut().item_spacing.y = 3.;
                                        if !m.mine && r.chat.is_none() {
                                            ui.label(
                                                RichText::new(&m.author)
                                                    .strong()
                                                    .color(self.colors.label),
                                            );
                                        }
                                        self.message_body(ui, m, r);
                                        if !m.options.is_empty() {
                                            ui.small(format!(
                                                "{}{}{}",
                                                if m.multi {
                                                    "Несколько вариантов"
                                                } else {
                                                    "Один вариант"
                                                },
                                                if m.anonymous {
                                                    " · Анонимно"
                                                } else {
                                                    ""
                                                },
                                                if m.closed { " · Завершён" } else { "" }
                                            ));
                                            for (i, (opt, n)) in m.options.iter().enumerate() {
                                                let index = i as u8;
                                                let chosen = m.choices.contains(&index);
                                                if ui
                                                    .add_enabled(
                                                        !r.readonly && !m.closed,
                                                        Button::new(format!("{opt}   ·   {n}"))
                                                            .selected(chosen),
                                                    )
                                                    .clicked()
                                                {
                                                    let mut choices = if m.multi {
                                                        m.choices.clone()
                                                    } else {
                                                        vec![]
                                                    };
                                                    if chosen {
                                                        choices.retain(|v| *v != index);
                                                    } else {
                                                        choices.push(index);
                                                    }
                                                    self.send(Action::Vote(m.id, choices));
                                                }
                                            }
                                            if !m.closed
                                                && m.mine
                                                && !r.readonly
                                                && ui.button("Завершить опрос").clicked()
                                            {
                                                self.send(Action::ClosePoll(m.id));
                                            }
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().interact_size.y = 16.;
                                            ui.spacing_mut().button_padding = vec2(4., 1.);
                                            ui.visuals_mut().widgets.inactive.weak_bg_fill =
                                                Color32::TRANSPARENT;
                                            ui.visuals_mut().widgets.inactive.bg_stroke =
                                                Stroke::NONE;
                                            ui.label(RichText::new(hour).size(12.).color(
                                                if m.mine {
                                                    self.colors.label
                                                } else {
                                                    self.colors.muted
                                                },
                                            ));
                                            if m.mine {
                                                let (mark, _) = ui.allocate_exact_size(
                                                    vec2(17., 14.),
                                                    Sense::hover(),
                                                );
                                                let c = mark.center();
                                                let st = Stroke::new(1.4_f32, self.colors.label);
                                                if m.status == 0 {
                                                    ui.painter().circle_stroke(c, 4., st);
                                                    ui.painter()
                                                        .line_segment([c, c - vec2(0., 3.)], st);
                                                } else {
                                                    for k in 0..m.status.min(2) {
                                                        let v = c + vec2(k as f32 * 4. - 3., 0.);
                                                        ui.painter().add(Shape::line(
                                                            vec![
                                                                v - vec2(5., 0.),
                                                                v + vec2(-2., 3.),
                                                                v + vec2(5., -4.),
                                                            ],
                                                            st,
                                                        ));
                                                    }
                                                }
                                            }
                                            ui.menu_button("···", |ui| {
                                                if ui.button("Копировать").clicked() {
                                                    copy(ui.ctx(), m.text.clone());
                                                    ui.close();
                                                }
                                                if !r.readonly {
                                                    if ui.button("Ответить").clicked() {
                                                        let d =
                                                            self.drafts.entry(r.chat).or_default();
                                                        d.reply = Some(m.id);
                                                        self.folders.changed();
                                                        d.edit = None;
                                                        ui.close();
                                                    }
                                                    if m.mine
                                                        && m.editable
                                                        && ui.button("Изменить").clicked()
                                                    {
                                                        let d =
                                                            self.drafts.entry(r.chat).or_default();
                                                        d.edit = Some(m.id);
                                                        d.reply = None;
                                                        d.text = m.text.clone();
                                                        ui.close();
                                                    }
                                                    if ui.button("Переслать").clicked() {
                                                        self.tools.forward = vec![m.id];
                                                        ui.close();
                                                    }
                                                    if ui
                                                        .button(if m.pinned {
                                                            "Открепить сообщение"
                                                        } else {
                                                            "Закрепить сообщение"
                                                        })
                                                        .clicked()
                                                    {
                                                        self.send(Action::Mark(m.id, !m.pinned));
                                                        ui.close();
                                                    }
                                                    ui.menu_button("Реакция", |ui| {
                                                        for (label, emoji) in [
                                                            ("Нравится", "❤"),
                                                            ("Отлично", "👍"),
                                                            ("Смешно", "😂"),
                                                            ("Удивление", "😮"),
                                                            ("Грустно", "😢"),
                                                            ("Огонь", "🔥"),
                                                        ] {
                                                            if ui.button(label).clicked() {
                                                                self.send(Action::React(
                                                                    m.id,
                                                                    emoji.into(),
                                                                ));
                                                                ui.close();
                                                            }
                                                        }
                                                    });
                                                    if ui.button("Удалить у меня").clicked()
                                                    {
                                                        self.confirm = Some((m.id, false));
                                                        ui.close();
                                                    }
                                                    if m.mine
                                                        && ui.button("Удалить у всех").clicked()
                                                    {
                                                        self.confirm = Some((m.id, true));
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        });
                                    });
                                });
                        });
                    });
                    if self.tools.pin == Some(m.id) {
                        bubble.response.scroll_to_me(Some(Align::Center));
                        self.tools.pin = None;
                    }
                }
            });
        if r.readonly {
            ui.weak("Архив · Только чтение");
            return;
        }
        let d = self.drafts.entry(r.chat).or_default();
        if replying {
            ui.horizontal(|ui| {
                if ui.button("×").clicked() {
                    if d.edit.is_some() {
                        d.text.clear()
                    }
                    d.reply = None;
                    d.edit = None;
                    self.folders.changed();
                }
                if d.edit.is_some() {
                    ui.label("Редактирование");
                } else if let Some(m) = r.messages.iter().find(|m| Some(m.id) == d.reply) {
                    ui.add(
                        Label::new(format!(
                            "Ответ  ·  {}",
                            m.text.lines().next().unwrap_or_default()
                        ))
                        .truncate(),
                    );
                }
            });
        }
        let mut upload = false;
        let mut record = false;
        let bg = if mobile {
            self.colors.panel
        } else {
            self.colors.field
        };
        boxy(bg, 5).corner_radius(24).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                upload = icon_button(ui, "clip", "Прикрепить файл", false, bg, 39.);
                if icon_button(ui, "smile", "Эмодзи и стикеры", false, bg, 38.) {
                    self.extras.picker = !self.extras.picker;
                }
                let input = ui
                    .allocate_ui_with_layout(
                        vec2(width, field_height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ScrollArea::vertical()
                                .id_salt(("draft-scroll", r.chat))
                                .max_height(field_height)
                                .scroll_bar_visibility(
                                    scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .show(ui, |ui| {
                                    let mut edit = TextEdit::multiline(&mut d.text)
                                        .id(egui::Id::new(("draft-input", r.chat)))
                                        .hint_text("Сообщение")
                                        .font(font)
                                        .margin(Margin::ZERO)
                                        .frame(false)
                                        .desired_width(width)
                                        .desired_rows(1);
                                    if !cfg!(target_os = "android") {
                                        edit = edit.return_key(KeyboardShortcut::new(
                                            Modifiers::SHIFT,
                                            Key::Enter,
                                        ));
                                    }
                                    ui.add(edit)
                                })
                                .inner
                        },
                    )
                    .inner;
                message_extras::mention_picker(ui, &input, d, &self.inbox, r.chat);
                if input.changed() {
                    self.folders.changed();
                }
                if input.changed() && !d.text.is_empty() {
                    let _ = self.tx.send(Action::Typing(r.chat, false));
                }
                let enter = !cfg!(target_os = "android")
                    && input.has_focus()
                    && ui.input_mut(|i| {
                        i.events.iter().any(|e| {
                            matches!(e, Event::Key {
                            key: Key::Enter, pressed: true, repeat: false, modifiers, ..
                        } if modifiers.is_none())
                        }) && i.consume_key(Modifiers::NONE, Key::Enter)
                    });
                if d.text.is_empty()
                    && self.sound.live.is_none()
                    && self.note.is_none()
                    && self.files.clip.is_none()
                {
                    record = icon_button(ui, "mic", "Записать голосовое", false, bg, 39.);
                } else if (icon_button(ui, "send", "Отправить", false, self.colors.accent, 39.)
                    || enter)
                    && d.sent.is_none()
                    && !d.text.trim().is_empty()
                {
                    d.sent = Some(d.text.clone());
                    let _ = self.tx.send(Action::Text(
                        r.chat,
                        d.text.clone(),
                        d.reply,
                        d.edit,
                        message_extras::mentioned(d),
                    ));
                    input.request_focus();
                }
            });
        });
        if record {
            self.send(Action::Typing(r.chat, true));
            self.note = Some(voice::Note::record(
                r.chat,
                self.sound.mic.clone(),
                self.root.join("tmp"),
            ));
        }
        if upload {
            self.files.attach = Some(r.chat);
        }
    }

    fn pick_file(&mut self, c: Chat) {
        #[cfg(not(target_os = "android"))]
        if let Some(paths) = rfd::FileDialog::new().pick_files() {
            self.pick_sources(
                c,
                paths.into_iter().map(attachments::Source::file).collect(),
            )
        }
        #[cfg(target_os = "android")]
        if let Err(e) = crate::android::pick(self.tx.clone(), c) {
            self.notice = e;
            self.error = true
        }
    }
    fn save_file(&mut self, id: Id) {
        #[cfg(not(target_os = "android"))]
        if let Some(path) = {
            let name = self
                .inbox
                .rows
                .iter()
                .flat_map(|r| &r.messages)
                .find(|m| m.id == id)
                .and_then(|m| m.media.as_ref())
                .and_then(|m| std::path::Path::new(&m.name).file_name())
                .map(|s| s.to_string_lossy().replace([':', '/', '\\'], "_"))
                .unwrap_or_else(|| "Mycel".to_string());
            rfd::FileDialog::new().set_file_name(name).save_file()
        } {
            self.send(Action::Download(id, path))
        }
        #[cfg(target_os = "android")]
        if let Err(e) = crate::android::save(self.tx.clone(), id) {
            self.notice = e;
            self.error = true
        }
    }
    fn popups(&mut self, ctx: &Context) {
        self.tool_windows(ctx);
        self.folder_window(ctx);
        self.group_windows(ctx);
        self.sticker_window(ctx);
        self.file_windows(ctx);
        if let Some(v) = &self.sound.video {
            let mut state = v.view.lock().unwrap();
            if !state.error.is_empty() || !state.choices.is_empty() {
                let mut open = true;
                let mut choice = self.sound.camera.as_ref().and_then(|(id, _)| {
                    state.choices.iter().find_map(|(_, src)| {
                        matches!(src,crate::video::Source::Camera(key) if key==id)
                            .then(|| src.clone())
                    })
                });
                if choice.is_none() {
                    Window::new("Источник видео")
                        .open(&mut open)
                        .resizable(true)
                        .default_width(345.)
                        .show(ctx, |ui| {
                            if !state.error.is_empty() {
                                ui.colored_label(Color32::LIGHT_RED, &state.error);
                            }
                            ScrollArea::vertical().max_height(380.).show(ui, |ui| {
                                for (name, src) in &state.choices {
                                    if ui.button(name).clicked() {
                                        choice = Some(src.clone());
                                    }
                                }
                            });
                        });
                }
                if !open || choice.is_some() {
                    state.error.clear();
                    state.choices.clear();
                }
                drop(state);
                if let Some(src) = choice {
                    v.command(Cmd::Set(Some(src)));
                }
            }
        }
        if let Some((id, all)) = self.confirm {
            Window::new("Удалить сообщение?")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(if all {
                        "Сообщение исчезнет у всех участников."
                    } else {
                        "Сообщение исчезнет у вас."
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Отмена").clicked() {
                            self.confirm = None;
                        }
                        if btn(ui, "Удалить", RED) {
                            self.send(Action::Delete(id, all));
                            self.confirm = None;
                        }
                    });
                });
        }
        if self.show_poll
            && let Some(c) = self.selected
        {
            Window::new("Опрос")
                .open(&mut self.show_poll)
                .show(ctx, |ui| {
                    ui.label("Первая строка — вопрос. Каждый вариант с новой строки.");
                    ui.text_edit_multiline(&mut self.poll);
                    ui.checkbox(&mut self.tools.multi, "Несколько ответов");
                    ui.checkbox(&mut self.tools.anonymous, "Анонимный опрос");
                    if btn(ui, "Опубликовать", self.colors.accent) {
                        let mut lines = self.poll.lines().map(str::trim).filter(|s| !s.is_empty());
                        if let Some(q) = lines.next() {
                            let _ = self.tx.send(Action::Poll(
                                c,
                                q.into(),
                                lines.map(str::to_owned).collect(),
                                self.tools.multi,
                                self.tools.anonymous,
                            ));
                            self.poll.clear();
                        }
                    }
                });
        }
        let s = &mut self.sound;
        if s.more && s.live.is_some() {
            let mut open = true;
            Window::new("Звонок")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(278.)
                .max_height((ctx.screen_rect().height() - 88.).max(124.))
                .vscroll(true)
                .show(ctx, |ui| {
                    ui.set_max_width((ctx.screen_rect().width() - 56.).min(380.));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Устройства").clicked() {
                            s.devices();
                            s.more = false;
                        }
                        if let Some(video) = s
                            .video
                            .as_ref()
                            .filter(|v| v.view.lock().unwrap().showing == Some(false))
                            && ui.button("Сменить камеру").clicked()
                        {
                            video.command(Cmd::Flip);
                            s.more = false;
                        }
                        if ui.button("Пригласить").clicked() {
                            s.invite_open = true;
                            s.more = false;
                        }
                        if ui
                            .button(if s.expanded {
                                "Свернуть"
                            } else {
                                "Развернуть"
                            })
                            .clicked()
                        {
                            s.expanded = !s.expanded;
                            s.collapsed = false;
                            s.more = false;
                        }
                    });
                    ui.separator();
                    ui.strong("Качество соединения");
                    if let Some(l) = &s.live {
                        if l.stats.is_empty() {
                            ui.label(s.status().1);
                        }
                        for stat in &l.stats {
                            let account = self
                                .node
                                .as_ref()
                                .map_or(stat.peer, |n| n.account_of(&stat.peer));
                            let name = self
                                .inbox
                                .people
                                .iter()
                                .find(|p| p.0 == account)
                                .map_or_else(|| short(&account), |p| p.1.clone());
                            ui.strong(name);
                            ui.label(format!(
                                "{} · {} мс · потери {:.1}%",
                                if stat.relay {
                                    "Реле"
                                } else {
                                    "Напрямую"
                                },
                                stat.rtt_ms,
                                100. * stat.loss
                            ));
                            if let Some(a) = &s.audio {
                                let mut volumes = a.state.volumes.lock().unwrap();
                                let volume = volumes.entry(account).or_insert(100);
                                ui.add(Slider::new(volume, 0..=200).suffix("%").text("Громкость"));
                            }
                        }
                        if let Some(n) = &self.node {
                            ui.separator();
                            ui.strong("Трафик за этот звонок");
                            let data = n.call_traffic();
                            let bytes: [u64; 4] = std::array::from_fn(|i| {
                                data[i].saturating_sub(s.call_start_bytes[i])
                            });
                            for (name, pair) in
                                ["Голос", "Видео"].into_iter().zip(bytes.as_chunks::<2>().0)
                            {
                                ui.label(format!(
                                    "{name}    ↓ {}   ↑ {}",
                                    traffic::bytes(pair[0]),
                                    traffic::bytes(pair[1])
                                ));
                            }
                            if n.data_saver() || s.weak_until.is_some_and(|t| t > Instant::now()) {
                                ui.small(if n.data_saver() {
                                    "Включена экономия трафика"
                                } else {
                                    "Битрейт снижен из-за потерь или задержки"
                                });
                            }
                        }
                        if ui.button("Повторить подключение").clicked()
                            && let Some(n) = &self.node
                        {
                            n.retry_voice(l.id);
                            s.restart(n, ctx);
                        }
                    }
                });
            s.more &= open;
        }
        if s.popup {
            let mut open = true;
            Window::new("Устройства звонка")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(310.)
                .show(ctx, |ui| {
                    ui.set_width((ctx.screen_rect().width() - 55.).clamp(205., 345.));
                    ScrollArea::vertical()
                        .max_height((ctx.screen_rect().height() - 110.).max(122.))
                        .show(ui, |ui| {
                            if let Err(e) = s.audio_page(ui, self.node.as_ref()) {
                                self.notice = e;
                                self.error = true;
                            }
                        });
                });
            s.popup = open;
            if !open {
                s.test = None;
            }
        }
        if s.tuning_dirty
            && !ctx.input(|i| i.pointer.any_down())
            && let Some(n) = self.node.as_ref()
        {
            s.tuning_dirty = false;
            if let Err(e) = n.local_set("native-voice", &serde_json::to_vec(&s.tuning).unwrap()) {
                self.notice = format!("Не удалось сохранить параметры голоса · {e}");
                self.error = true;
            }
        }
        if !s.popup && !(self.tab == Tab::Settings && self.page == Some(Page::Audio)) {
            s.test = None;
        }
    }
}
// As in the original UI, redraws, pointer movement and incoming messages are
// not user activity. A live call keeps presence active even in the tray.
fn present(last: &mut Option<Instant>, now: Instant, focus: bool, input: bool, call: bool) -> bool {
    if !focus {
        *last = None;
    } else if input || last.is_none() {
        *last = Some(now);
    }
    call || last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(300))
}

#[test]
fn presence_observes_idle_focus_and_live_call() {
    let now = Instant::now();
    let later = now + Duration::from_secs(300);
    let mut last = None;
    assert!(present(&mut last, now, true, false, false));
    assert!(!present(&mut last, later, true, false, false));
    assert!(present(&mut last, later, true, true, false));
    assert!(!present(&mut last, later, false, true, false));
    assert!(present(&mut last, later, false, false, true));
    assert!(present(&mut last, later, true, false, false));
}

fn presence_label(p: Option<&mycel_core::Presence>, now: u64) -> String {
    let Some(p) = p.filter(|p| !p.hidden) else {
        return String::new();
    };
    if p.online {
        return "В сети".into();
    }
    let Some(t) = p.seen.filter(|t| *t > 0) else {
        return "Не в сети".into();
    };
    match now.saturating_sub(t) / 60_000 {
        0 => "Был(а) только что".into(),
        m @ 1..=59 => format!("Был(а) {m} мин назад"),
        m @ 60..=1439 => format!("Был(а) {} ч назад", m / 60),
        _ => format!("Был(а) {}", time(t)),
    }
}
#[test]
fn presence_does_not_infer_status_from_transport() {
    let mut p = mycel_core::Presence {
        online: false,
        seen: Some(10),
        hidden: false,
        link: Some(false),
    };
    assert_eq!(presence_label(Some(&p), 180010), "Был(а) 3 мин назад");
    p.hidden = true;
    assert!(presence_label(Some(&p), 180010).is_empty());
    assert!(presence_label(None, 0).is_empty());
}

fn now() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}
fn time(ts: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ts as i64)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%d.%m.%Y  %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
impl App {
    fn draw(&mut self, ctx: &Context) {
        self.poll_updates(ctx);
        self.write_drafts(ctx);
        #[cfg(windows)]
        self.imports(ctx);
        #[cfg(target_os = "android")]
        if let Some(link) = crate::notices::push::invite() {
            self.incoming_link = Some(link);
        }
        #[cfg(windows)]
        if let Some(shell) = self.shell.as_mut()
            && let Some(link) = shell.poll(ctx)
        {
            self.incoming_link = Some(link);
        }
        if !self.busy
            && let Some(link) = self.incoming_link.take()
        {
            if self.node.is_some() {
                self.navigate(Tab::People);
            } else {
                self.id = None;
                self.password = Zeroizing::default();
                self.auth.form = true;
                self.auth.join = true;
                self.account.credentials.method = if link.starts_with("mycel://device/") {
                    account::Method::Device
                } else {
                    account::Method::Local
                };
            }
            self.invite = link;
            self.notice = "Проверьте ссылку и подтвердите присоединение".into();
            self.error = false;
        }
        let animate = self.appearance.animations;
        if (ctx.style().animation_time > 0.) != animate {
            ctx.style_mut(|s| s.animation_time = if animate { 0.12 } else { 0. });
        }
        let colors = self.appearance.palette(ctx);
        if self.colors != colors {
            self.colors = colors;
            colors.apply(ctx);
            ctx.request_repaint();
        }
        if self.note.as_ref().is_some_and(|v| v.done()) {
            let note = self.note.take().unwrap();
            let chat = note.chat;
            let approved = note.approved();
            match note.finish() {
                Ok(Some(recording)) => {
                    if let Some(c) = chat {
                        let reply = self.drafts.get_mut(&c).and_then(|d| d.reply.take());
                        if approved {
                            self.send(Action::Note(c, recording, reply));
                        } else {
                            self.files.recording = Some((c, recording, reply));
                        }
                    }
                }
                Err(e) => {
                    self.notice = e.to_string();
                    self.error = true;
                }
                _ => {}
            }
        }
        if let Some(note) = &self.note {
            if let Some(p) = &note.player
                && p.position.load(Relaxed) > 0
                && !p.acknowledged.swap(true, Relaxed)
            {
                self.send(Action::Played(p.id));
            }
            ctx.request_repaint_after(Duration::from_millis(150));
            let cancel = TopBottomPanel::bottom("recording")
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let recording = note.chat.is_some();
                        ui.label(format!(
                            "{}   {} с",
                            if recording {
                                "Запись"
                            } else {
                                "Воспроизведение"
                            },
                            note.player.as_ref().map_or_else(
                                || note.started.elapsed().as_secs(),
                                |p| p.position.load(Relaxed) / 1000
                            )
                        ));
                        if recording && btn(ui, "Отправить", self.colors.accent) {
                            note.stop();
                        }
                        ui.button(if recording {
                            "Отмена"
                        } else {
                            "Стоп"
                        })
                        .clicked()
                    })
                    .inner
                })
                .inner;
            if cancel {
                self.note = None;
            }
        }
        let mobile = ctx.screen_rect().width() < 700.;
        if !self.notice.is_empty() {
            TopBottomPanel::top("error").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("×").clicked() {
                        self.notice.clear();
                    }
                    ui.colored_label(
                        if self.error {
                            Color32::LIGHT_RED
                        } else {
                            GREEN
                        },
                        &self.notice,
                    );
                    if self.error
                        && self.node.is_some()
                        && ui.button("Повторить загрузку").clicked()
                    {
                        self.notice.clear();
                        self.send(Action::Reload);
                    }
                });
            });
        }
        if self.node.is_none() {
            CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(if ctx.screen_rect().width() <= 460. {
                            self.colors.panel
                        } else {
                            self.colors.background
                        })
                        .inner_margin(12),
                )
                .show(ctx, |ui| {
                    ScrollArea::vertical().show(ui, |ui| self.login_screen(ui));
                });
            return;
        }
        if let Some(i) = &self.sound.incoming
            && !(self.selected == Some(i.chat)
                && self.sound.live.as_ref().is_none_or(|l| l.chat != i.chat)
                && self.inbox.rows.iter().any(|r| {
                    r.chat == i.chat
                        && r.lobby
                            .as_ref()
                            .is_some_and(|l| l.id == i.id && l.until > now())
                }))
        {
            let (id, chat, peer, video) = (i.id, i.chat, i.peer, i.video);
            let account = self.inbox.accounts.get(&peer).copied().unwrap_or(peer);
            let name = self
                .inbox
                .people
                .iter()
                .find(|x| x.0 == account)
                .map(|x| x.1.clone())
                .or_else(|| {
                    self.inbox
                        .rows
                        .iter()
                        .find(|r| r.chat == chat)
                        .map(|r| r.title.clone())
                })
                .unwrap_or_else(|| short(&peer));
            TopBottomPanel::top("incoming")
                .frame(boxy(self.colors.rail, 10))
                .show(ctx, |ui| {
                    let compact = ui.available_width() < 510.;
                    let width = if compact {
                        ui.available_width()
                    } else {
                        (ui.available_width() - 230.).min(480.)
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.;
                        if !compact {
                            ui.add_space(((ui.available_width() - width - 235.) * 0.5).max(0.));
                        }
                        let (r, resp) = ui.allocate_exact_size(vec2(width, 46.), Sense::click());
                        self.face(
                            ui.painter(),
                            r.left_center() + vec2(23., 0.),
                            20.,
                            &name,
                            Some(account),
                            false,
                        );
                        let p = ui.painter().with_clip_rect(r);
                        p.text(
                            r.left_center() + vec2(54., -10.),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(16.),
                            self.colors.text,
                        );
                        p.text(
                            r.left_center() + vec2(54., 11.),
                            Align2::LEFT_CENTER,
                            if video {
                                "Входящий видеозвонок"
                            } else {
                                "Входящий звонок"
                            },
                            FontId::proportional(13.),
                            GREEN,
                        );
                        if resp.clicked() {
                            self.select(chat);
                        }
                        if !compact {
                            self.incoming_buttons(ui, id, chat);
                        }
                    });
                    if compact {
                        ui.horizontal(|ui| {
                            ui.add_space(((ui.available_width() - 218.) * 0.5).max(0.));
                            self.incoming_buttons(ui, id, chat);
                        });
                    }
                });
        }
        if !mobile {
            SidePanel::left("rail")
                .exact_width(76.)
                .resizable(false)
                .frame(
                    Frame::new()
                        .fill(self.colors.rail)
                        .inner_margin(Margin::symmetric(4, 6)),
                )
                .show(ctx, |ui| {
                    ui.vertical_centered(|ui| self.navigation(ui, true));
                });
            SidePanel::left("sidebar")
                .default_width(340.)
                .width_range(268.0..=425.0)
                .frame(Frame::new().fill(self.colors.panel).inner_margin(10))
                .show(ctx, |ui| {
                    TopBottomPanel::bottom("profile-dock")
                        .frame(
                            Frame::new()
                                .fill(self.colors.panel)
                                .inner_margin(Margin::symmetric(0, 5)),
                        )
                        .show_inside(ui, |ui| self.dock(ui));
                    self.sidebar(ui);
                });
        } else {
            if self.selected.is_none() {
                TopBottomPanel::bottom("navigation")
                    .frame(
                        Frame::new()
                            .fill(self.colors.rail)
                            .inner_margin(Margin::symmetric(0, 6)),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| self.navigation(ui, false));
                    });
            }
            if self
                .sound
                .live
                .as_ref()
                .is_some_and(|l| Some(l.chat) != self.selected)
            {
                TopBottomPanel::bottom("mini").show(ctx, |ui| self.mini(ui));
            }
        }
        let inbox = self.inbox.clone();
        CentralPanel::default()
            .frame(Frame::new().fill(self.colors.panel).inner_margin(10))
            .show(ctx, |ui| {
                if let Some(row) = inbox.rows.iter().find(|r| Some(r.chat) == self.selected) {
                    self.thread(ui, row, mobile);
                } else if self.tab == Tab::Settings && (self.page.is_some() || !mobile) {
                    self.settings_body(ui, mobile);
                } else if mobile {
                    self.sidebar(ui);
                } else {
                    self.art.wall(
                        ui.painter(),
                        ui.max_rect().expand(10.),
                        *self.appearance.wallpaper(self.colors.light),
                        self.colors,
                    );
                    ui.vertical_centered(|ui| {
                        ui.add_space(((ui.available_height() - 136.) * 0.5).max(0.));
                        self.art.brand(ui, 64.);
                        ui.label(RichText::new("Mycel").strong().size(20.));
                        ui.label(
                            RichText::new("Выберите чат, чтобы начать общение")
                                .color(self.colors.muted)
                                .size(16.),
                        );
                    });
                }
            });
        self.popups(ctx);
    }
}
impl eframe::App for App {
    #[cfg(target_os = "android")]
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut RawInput) {
        crate::android::text_input(ctx, raw);
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        #[cfg(target_os = "android")]
        if crate::android::back() && !self.go_back(ctx) {
            crate::android::minimize();
        }
        #[cfg(not(target_os = "android"))]
        if ctx.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ctx) {
            self.go_back(ctx);
        }
        self.draw(ctx);
        self.scan_window(ctx);
        #[cfg(target_os = "android")]
        crate::android::keyboard(ctx.output(|o| o.ime.is_some()));
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        #[cfg(target_os = "android")]
        crate::android::attach(None);
        #[cfg(target_os = "android")]
        crate::android::call_service(None);
        self.sound.audio = None;
        self.sound.video = None;
        self.send(Action::Lock);
        if let Some(task) = self.task.take() {
            let _ = tokio::runtime::Handle::current()
                .block_on(async { tokio::time::timeout(Duration::from_secs(5), task).await });
        }
    }
}
fn portrait(ctx: &Context, data: &[u8]) -> Option<TextureHandle> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(8 << 20);
    reader.limits(limits);
    let mut rgba = reader
        .decode()
        .ok()?
        .resize_to_fill(128, 128, image::imageops::FilterType::Triangle)
        .into_rgba8();
    for (x, y, p) in rgba.enumerate_pixels_mut() {
        let d = ((x as f32 - 63.5).powi(2) + (y as f32 - 63.5).powi(2)).sqrt();
        p[3] = (p[3] as f32 * (64. - d).clamp(0., 1.)) as u8;
    }
    Some(ctx.load_texture(
        "avatar",
        ColorImage::from_rgba_unmultiplied([128, 128], rgba.as_raw()),
        TextureOptions::LINEAR,
    ))
}
#[tokio::test]
async fn phone_and_desktop_show_rejoin_without_ringing() {
    let root = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = App::new(root.path().to_owned(), &ctx);
    let s = Login {
        credentials: Default::default(),
        network: None,
        root: root.path().to_owned(),
        id: None,
        name: "Группа".into(),
        password: Zeroizing::new("test".into()),
        remember: false,
        invite: String::new(),
    }
    .open()
    .await
    .unwrap();
    let l = list(root.path()).unwrap();
    s.node.send_text(&None, "История сохранена", None).unwrap();
    let mut i = inbox(&s.node, l.space(&s.id).unwrap(), false).unwrap();
    i.rows[0].lobby = Some(Lobby {
        id: [3; 16],
        peers: vec![[2; 32]],
        until: now() + 120000,
    });
    app.inbox = Arc::new(i);
    app.node = Some(s.node.clone());
    app.select(None);
    fn labels(s: &egui::epaint::Shape, text: &mut String) {
        match s {
            egui::epaint::Shape::Text(t) => text.push_str(t.galley.text()),
            egui::epaint::Shape::Vec(shapes) => {
                for shape in shapes {
                    labels(shape, text)
                }
            }
            _ => {}
        }
    }
    for size in [vec2(360., 720.), vec2(1200., 800.)] {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut text = String::new();
        let output = ctx.run(input, |ctx| app.draw(ctx));
        for s in output.shapes {
            labels(&s.shape, &mut text);
        }
        assert!(
            text.contains("Присоединиться") && text.contains("История сохранена"),
            "{text}"
        );
        assert!(app.sound.audio.is_none());
    }
    app.sound.live = Some(Live {
        id: [3; 16],
        chat: None,
        stats: vec![],
        peer: CallPeerState::Waiting,
        changed: Instant::now() - Duration::from_secs(17),
        connected: None,
    });
    assert_eq!(app.sound.status().1, "Ожидание ответа…");
    app.sound.live.as_mut().unwrap().peer = CallPeerState::Joined;
    assert_eq!(app.sound.status().1, "Нет голосового маршрута");
    app.sound.live.as_mut().unwrap().peer = CallPeerState::Left;
    assert_eq!(app.sound.status().1, "Собеседник вышел");
    for size in [vec2(1100., 703.), vec2(820., 475.), vec2(1280., 720.)] {
        let screen = Rect::from_min_size(Pos2::ZERO, size);
        let mut found = false;
        for _ in 0..3 {
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.draw(ctx),
            );
            found=out.shapes.iter().any(|s|matches!(&s.shape,Shape::Circle(c) if c.radius==18. && c.center.x<400. && c.center.y>screen.bottom()-90. && screen.contains(c.center+vec2(0.,19.)) && s.clip_rect.contains(c.center+vec2(0.,18.))));
        }
        assert!(found, "Profile clipped: {size:?}");
    }
    // Inject only keyboard events into the local UI and collect actions without
    // running a sender. Shift+Enter edits; a held Enter cannot submit twice.
    #[cfg(not(target_os = "android"))]
    {
        app.sound.clear_live();
        let (tx, mut actions) = mpsc::unbounded_channel();
        app.tx = tx;
        let editor = egui::Id::new(("draft-input", None::<Id>));
        app.drafts.entry(None).or_default().text = "Первая".into();
        ctx.memory_mut(|m| m.request_focus(editor));
        let key = |modifiers, pressed, repeat| RawInput {
            modifiers,
            events: vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed,
                repeat,
                modifiers,
            }],
            ..Default::default()
        };
        let _ = ctx.run(key(Modifiers::SHIFT, true, false), |ctx| app.draw(ctx));
        let _ = ctx.run(key(Modifiers::SHIFT, false, false), |ctx| app.draw(ctx));
        assert_eq!(app.drafts[&None].text, "Первая\n");
        assert!(app.drafts[&None].sent.is_none());
        let _ = ctx.run(
            RawInput {
                events: vec![Event::Text("Вторая".into())],
                ..Default::default()
            },
            |ctx| app.draw(ctx),
        );
        for repeat in [false, true] {
            let _ = ctx.run(key(Modifiers::NONE, true, repeat), |ctx| app.draw(ctx));
        }
        let mut sent = vec![];
        while let Ok(a) = actions.try_recv() {
            if let Action::Text(_, text, ..) = a {
                sent.push(text);
            }
        }
        assert_eq!(
            sent,
            ["Первая
Вторая"]
        );
    }
    s.node.close().await;
}
fn copy(ctx: &Context, text: String) {
    #[cfg(target_os = "android")]
    if crate::android::with_activity(|env, activity| {
        let value = env.new_string(&text)?;
        env.call_method(
            activity,
            "copy",
            "(Ljava/lang/String;)V",
            &[jni::objects::JValue::Object(&value)],
        )?;
        Ok(())
    })
    .is_ok()
    {
        return;
    }
    ctx.copy_text(text);
}
