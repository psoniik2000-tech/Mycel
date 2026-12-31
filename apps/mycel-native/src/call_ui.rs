use super::*;

/// A participant can have several devices. Tiles, mic states and volume use the account id.
impl App {
    pub(super) fn call_people(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        r: &Row,
        local: bool,
        lobby: Option<&Lobby>,
    ) {
        let Some(node) = self.node.as_ref() else {
            return;
        };
        let me = node.device_id();
        let account = |d: Id| {
            if d == me {
                self.inbox.me
            } else {
                self.inbox.accounts.get(&d).copied().unwrap_or(d)
            }
        };
        let mut images = HashMap::new();
        if local && let Some(v) = &self.sound.video {
            let view = v.view.lock().unwrap();
            for (id, (_, tex)) in &view.images {
                images.insert(account(*id), tex.clone());
            }
        }
        let mut people = Vec::new();
        if local {
            people.push(self.inbox.me);
            if let Some(l) = &self.sound.live {
                if let Some(peer) = r.chat
                    && matches!(l.peer, CallPeerState::Waiting | CallPeerState::Joined)
                {
                    people.push(peer);
                }
                for stat in &l.stats {
                    people.push(account(stat.peer));
                }
            }
        }
        if let Some(l) = lobby {
            people.extend(&l.peers);
        }
        people.extend(images.keys());
        let mut seen = HashSet::new();
        people.retain(|d| seen.insert(*d));
        if people.is_empty() {
            return;
        }
        let focus = self.sound.focus.filter(|d| people.contains(d));
        let labels = |d: Id| {
            if d == self.inbox.me {
                return self.inbox.profile.clone();
            }
            if Some(d) == r.chat {
                return r.title.clone();
            }
            self.inbox
                .people
                .iter()
                .find(|p| p.0 == d)
                .map(|p| p.1.clone())
                .unwrap_or_else(|| short(&d))
        };
        let narrow = area.width() < 450.;
        let mut click = None;
        let mut paint = |id: Id, rect: Rect, small: bool| {
            let title = labels(id);
            let name = title
                .chars()
                .take(((rect.width() - 12.) / 7.).clamp(3., 22.) as usize)
                .collect::<String>();
            let texture = images.get(&id);
            let hover = ui.interact(
                rect,
                ui.make_persistent_id(("participant", id)),
                Sense::click(),
            );
            hover.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &title));
            if hover.clicked() {
                click = Some(id);
            }
            let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            let audio = self.sound.audio.as_ref().filter(|_| local);
            let mut active = false;
            let mut mic = None;
            if let Some(a) = audio {
                active = a
                    .state
                    .speaking
                    .lock()
                    .unwrap()
                    .get(&id)
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(330));
                if active {
                    ui.ctx().request_repaint_after(Duration::from_millis(180));
                }
                if id == self.inbox.me {
                    if a.state.missing_mic.load(Relaxed) {
                        mic = Some(voice::Mic::Missing);
                    } else if self.sound.mute || self.sound.deaf {
                        mic = Some(voice::Mic::Muted);
                    }
                } else if let Some((state, at)) = a.state.remote_mics.lock().unwrap().get(&id)
                    && at.elapsed() < Duration::from_secs(6)
                {
                    mic = Some(*state);
                }
            }
            let mut label;
            let badge;
            if let Some(tex) = texture {
                p.rect_filled(rect.shrink(2.), 10, Color32::from_rgb(12, 13, 16));
                let source = tex.size_vec2();
                let scale = ((rect.width() - 5.) / source.x)
                    .min((rect.height() - 5.) / source.y)
                    .max(0.01);
                let target = Rect::from_center_size(rect.center(), source * scale);
                Image::new(tex).corner_radius(9).paint_at(ui, target);
                if active || hover.hovered() {
                    p.rect_stroke(
                        rect.shrink(1.),
                        9,
                        Stroke::new(2_f32, if active { GREEN } else { DIM }),
                        StrokeKind::Inside,
                    );
                }
                label = rect.left_bottom() + vec2(12., -15.);
                let bounds = Rect::from_min_size(
                    label - vec2(6., 10.),
                    vec2(
                        (name.chars().count() as f32 * 8.2 + 16.).min(rect.width() - 12.),
                        20.,
                    ),
                );
                p.rect_filled(bounds, 6, Color32::from_black_alpha(190));
                badge = rect.right_top() + vec2(-16., 16.);
            } else {
                let show_name = !small && rect.height() >= 72.;
                let max_radius = if self.sound.expanded {
                    76.
                } else if narrow {
                    45.
                } else {
                    46.
                };
                let radius = ((rect.height() - if show_name { 35. } else { 10. }) * 0.5)
                    .min(rect.width() * 0.405)
                    .clamp(9., max_radius);
                let center = rect.center() - vec2(0., if show_name { 10. } else { 0. });
                self.face(&p, center, radius, &title, Some(id), false);
                if active || hover.hovered() {
                    p.circle_stroke(
                        center,
                        radius + 3.,
                        Stroke::new(
                            if active { 3_f32 } else { 1.5 },
                            if active { GREEN } else { DIM },
                        ),
                    );
                }
                badge = center + vec2(radius * 0.72, radius * 0.72);
                label = center + vec2(0., radius + 16.);
                if !show_name {
                    label.y = rect.bottom() + 40.;
                }
            }
            if label.y < rect.bottom() {
                p.text(
                    label,
                    if texture.is_some() {
                        Align2::LEFT_CENTER
                    } else {
                        Align2::CENTER_CENTER
                    },
                    name,
                    FontId::proportional(12.),
                    if texture.is_some() { WHITE } else { DIM },
                );
            }
            if let Some(m) = mic {
                let missing = m == voice::Mic::Missing;
                p.circle_filled(badge, 10., if missing { GOLD } else { RED });
                if missing {
                    p.text(
                        badge,
                        Align2::CENTER_CENTER,
                        "!",
                        FontId::proportional(14.),
                        RAIL,
                    );
                } else {
                    p.rect_filled(
                        Rect::from_center_size(badge - vec2(0., 1.5), vec2(4., 7.)),
                        2,
                        WHITE,
                    );
                    p.line_segment(
                        [badge + vec2(0., 2.), badge + vec2(0., 5.)],
                        Stroke::new(1.3_f32, WHITE),
                    );
                    p.line_segment(
                        [badge - vec2(5., -5.), badge + vec2(5., -5.)],
                        Stroke::new(3.2_f32, RED),
                    );
                    p.line_segment(
                        [badge - vec2(5., -5.), badge + vec2(5., -5.)],
                        Stroke::new(1.3_f32, WHITE),
                    );
                }
            }
            hover.on_hover_text(match mic {
                Some(voice::Mic::Missing) => format!("{title} · микрофон недоступен"),
                Some(voice::Mic::Muted) => format!("{title} · микрофон выключен"),
                None => title,
            });
        };
        let single_video = (images.len() == 1).then(|| *images.keys().next().unwrap());
        if let Some(main) = focus.or(single_video) {
            let mut target = area;
            let others: Vec<_> = people
                .iter()
                .copied()
                .filter(|p| *p != main)
                .take(5)
                .collect();
            if !others.is_empty() && area.width() > 380. {
                let w = (area.width() * 0.20).clamp(60., 136.);
                target.max.x -= w + 6.;
                let h = (area.height() / others.len() as f32).min(w * 0.9);
                for (i, id) in others.iter().enumerate() {
                    let center = pos2(
                        area.right() - w * 0.5,
                        area.center().y + (i as f32 + 0.5 - others.len() as f32 / 2.) * h,
                    );
                    paint(*id, Rect::from_center_size(center, vec2(w, h)), h < 85.);
                }
            }
            paint(main, target, false);
            if area.width() <= 380.
                && let Some(&id) = others.first()
            {
                let size = (area.height().min(area.width()) * 0.29).clamp(36., 74.);
                paint(
                    id,
                    Rect::from_min_size(area.right_bottom() - vec2(size, size), Vec2::splat(size)),
                    true,
                );
            }
        } else {
            let count = people.len().min(6);
            let columns = if count <= 2 {
                count
            } else if narrow || count == 4 {
                2
            } else {
                3
            };
            let rows = count.div_ceil(columns);
            let gap = if images.is_empty() {
                (area.width() / columns as f32).min(if self.sound.expanded { 189. } else { 116. })
            } else {
                area.width() / columns as f32
            };
            let height = area.height() / rows as f32;
            for (i, id) in people.iter().take(count).enumerate() {
                let row = i / columns;
                let x =
                    (i % columns) as f32 + 0.5 - (count - row * columns).min(columns) as f32 * 0.5;
                let center = pos2(
                    area.center().x + x * gap,
                    area.top() + (row as f32 + 0.5) * height,
                );
                paint(
                    *id,
                    Rect::from_center_size(center, vec2(gap - 2., height - 2.)),
                    false,
                );
            }
        }
        if let Some(id) = click {
            if focus == Some(id) {
                self.sound.focus = None;
            } else if single_video == Some(id) {
                self.sound.expanded = !self.sound.expanded;
            } else {
                self.sound.focus = Some(id);
            }
        }
    }
}

pub(super) fn signal(p: &Painter, corner: Pos2, color: Color32, bars: usize) {
    if bars == 0 {
        let points = [
            corner + vec2(-2., 6.),
            corner + vec2(6., -8.),
            corner + vec2(14., 6.),
            corner + vec2(-2., 6.),
        ];
        p.add(Shape::line(points.to_vec(), Stroke::new(1.4_f32, color)));
        p.line_segment(
            [corner + vec2(6., -3.), corner + vec2(6., 1.)],
            Stroke::new(1.5_f32, color),
        );
        p.circle_filled(corner + vec2(6., 3.5), 0.9, color);
    } else {
        for (i, h) in [4., 7., 10., 13.].into_iter().enumerate() {
            p.rect_filled(
                Rect::from_min_size(corner + vec2(i as f32 * 4., 6. - h), vec2(2.6, h)),
                1,
                if i < bars {
                    color
                } else {
                    Color32::from_gray(68)
                },
            );
        }
    }
}

impl Sound {
    pub(super) fn collapse_button(&self, ui: &Ui, rect: Rect) -> bool {
        let res = ui.interact(rect, ui.id().with("call-collapse"), Sense::click());
        let title = if self.collapsed {
            "Показать звонок"
        } else {
            "Свернуть звонок"
        };
        res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
        let p = ui.painter();
        if res.hovered() {
            p.rect_filled(rect.shrink(2.), 7, PANEL);
        }
        let c = rect.center();
        let d = if self.collapsed { 3. } else { -3. };
        p.add(Shape::line(
            vec![c + vec2(-6., -d), c + vec2(0., d), c + vec2(6., -d)],
            Stroke::new(1.8_f32, WHITE),
        ));
        res.on_hover_text(title).clicked()
    }

    pub(super) fn call_strip(&mut self, ui: &mut Ui, tx: &UnboundedSender<Action>) {
        let Some(l) = self.live.as_ref() else { return };
        let id = l.id;
        let (color, status) = self.status();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r.expand2(vec2(10., 0.)), 0, Color32::BLACK);
        let arrow = Rect::from_min_size(r.min + vec2(0., 6.), vec2(32., 42.));
        let hold = self.tuning.hold && !self.mute && !self.deaf;
        let width = if hold { 84. } else { 42. };
        let buttons = Rect::from_min_size(
            r.right_top() - vec2(width + 60., -6.),
            vec2(width + 60., 42.),
        );
        let body = Rect::from_min_max(
            pos2(arrow.right(), r.top()),
            pos2(buttons.left() - 3., r.bottom()),
        );
        let start = body.left_top() + vec2(5., 17.);
        signal(p, start, color, self.bars());
        let timer = l
            .connected
            .map(|at| {
                let sec = at.elapsed().as_secs();
                format!("{:02}:{:02}", sec / 60, sec % 60)
            })
            .unwrap_or_else(|| "Звонок".into());
        let p = p.with_clip_rect(body);
        p.text(
            start + vec2(22., 0.),
            Align2::LEFT_CENTER,
            timer,
            FontId::proportional(14.),
            WHITE,
        );
        p.text(
            start + vec2(0., 19.),
            Align2::LEFT_CENTER,
            &status,
            FontId::proportional(12.),
            color,
        );
        if self.collapse_button(ui, arrow)
            || ui
                .interact(body, ui.id().with("show-call"), Sense::click())
                .on_hover_text(status)
                .clicked()
        {
            self.collapsed = false;
        }
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(buttons)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 5.;
                if hold {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, 42.), Sense::hover());
                    self.talk_button(ui, rect);
                } else if icon_button(ui, "mic", "Микрофон", self.mute, PANEL, width) {
                    self.mute = !self.mute;
                    if let Some(a) = &self.audio {
                        a.state.muted.store(self.mute || self.deaf, Relaxed);
                    }
                }
                if icon_button(ui, "end", "Покинуть звонок", false, RED, 55.) {
                    let _ = tx.send(Action::Hang(id));
                }
            },
        );
    }

    pub(super) fn bars(&self) -> usize {
        let Some(l) = self.live.as_ref() else {
            return 4;
        };
        if l.stats.is_empty() {
            return if l.peer == CallPeerState::Joined && l.changed.elapsed().as_secs() >= 8 {
                0
            } else {
                1
            };
        }
        let mut result = 4;
        for q in &l.stats {
            result = result.min(if q.loss > 0.15 || q.rtt_ms > 530 {
                1
            } else if q.loss > 0.06 || q.rtt_ms > 240 {
                2
            } else if q.loss > 0.02 || q.rtt_ms > 120 {
                3
            } else {
                4
            });
        }
        result
    }
}

#[test]
fn unanswered_calls_are_not_route_failures() {
    let mut sound = Sound {
        live: Some(Live {
            id: [1; 16],
            chat: Some([7; 32]),
            stats: vec![],
            peer: CallPeerState::Waiting,
            changed: Instant::now() - Duration::from_secs(17),
            connected: None,
        }),
        ..Default::default()
    };
    for (peer, status) in [
        (CallPeerState::Waiting, "Ожидание ответа…"),
        (CallPeerState::Declined, "Вызов отклонён"),
        (CallPeerState::Left, "Собеседник вышел"),
        (CallPeerState::Joined, "Нет голосового маршрута"),
    ] {
        sound.live.as_mut().unwrap().peer = peer;
        assert_eq!(sound.status().1, status);
        assert_eq!(sound.bars() == 0, peer == CallPeerState::Joined);
    }
    let live = sound.live.as_mut().unwrap();
    live.changed = Instant::now();
    live.connected = Some(Instant::now() - Duration::from_secs(29));
    assert_eq!(sound.status().1, "Восстановление связи…");
    sound
        .live
        .as_mut()
        .unwrap()
        .stats
        .push(mycel_core::LinkStats {
            peer: [7; 32],
            rtt_ms: 20,
            loss: 0.01,
            relay: false,
        });
    assert_eq!(sound.bars(), 4);
    assert_eq!(sound.status().0, GREEN);
}
