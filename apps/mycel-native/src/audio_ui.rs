use super::*;

impl Sound {
    fn refresh_devices(&mut self) {
        self.inputs = voice::devices(true);
        self.outputs = voice::devices(false);
        self.listed = Some(Instant::now());
    }

    pub(super) fn audio_page(
        &mut self,
        ui: &mut Ui,
        node: Option<&Arc<Node>>,
    ) -> Result<(), String> {
        if self
            .listed
            .is_none_or(|t| t.elapsed() > Duration::from_secs(8))
        {
            self.refresh_devices();
        }
        let mut changed = false;
        let mut probe = None;
        let busy = self.test.as_ref().is_some_and(|t| !t.done.load(Relaxed));
        for (input, title, button, selected, all) in [
            (
                true,
                "Микрофон",
                "Проверить микрофон",
                &mut self.mic,
                &self.inputs,
            ),
            (
                false,
                "Вывод звука",
                "Проверить звук",
                &mut self.out,
                &self.outputs,
            ),
        ] {
            ui.label(RichText::new(title).size(15.).strong());
            let w = ui.available_width().clamp(150., 466.);
            ComboBox::from_id_salt(("audio", input))
                .width(w)
                .selected_text(if selected.is_empty() {
                    "Системное устройство"
                } else {
                    selected.as_str()
                })
                .truncate()
                .show_ui(ui, |ui| {
                    ui.set_max_width(w - 22.);
                    changed |= ui
                        .selectable_value(selected, String::new(), "Системное устройство")
                        .changed();
                    for device in all {
                        changed |= ui
                            .selectable_value(selected, device.clone(), device)
                            .changed();
                    }
                });
            if !selected.is_empty() && !all.contains(selected) {
                ui.colored_label(Color32::LIGHT_RED, "Устройство отключено");
            }
            if input && let Some(audio) = self.audio.as_ref().filter(|_| self.live.is_some()) {
                let meter = audio.state.level.load(Relaxed);
                ui.add(
                    ProgressBar::new((meter as f32 / 270.).sqrt().min(1.))
                        .desired_width(w)
                        .desired_height(8.),
                );
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
            if self.live.is_none() && self.incoming.is_none() {
                if ui.add_enabled(!busy, Button::new(button)).clicked() {
                    probe = Some((input, selected.clone()));
                }
                if let Some(t) = self.test.as_ref().filter(|t| t.input == input) {
                    let error = t.state.error.lock().unwrap();
                    if !error.is_empty() {
                        ui.colored_label(Color32::LIGHT_RED, error.as_str());
                    } else if busy && input {
                        let meter = t.state.level.load(Relaxed);
                        ui.add(
                            ProgressBar::new((meter as f32 / 270.).sqrt().min(1.))
                                .desired_width(w)
                                .desired_height(9.),
                        );
                        ui.small("Говорите в микрофон. Звук остаётся на устройстве.");
                    } else if !busy {
                        ui.small("Проверка завершена");
                    }
                }
            }
            ui.add_space(4.);
        }
        if let Some((input, name)) = probe {
            self.test = Some(voice::Test::start(ui.ctx(), name, input, self.tuning));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Обновить список").clicked() {
                self.refresh_devices();
            }
            if self.live.is_some() && ui.button("Перезапустить звук").clicked() {
                changed = true;
            }
            if busy && ui.button("Остановить").clicked() {
                self.test = None;
            }
        });
        ui.separator();
        ui.strong("Камера");
        if let Some(rx) = &self.listing_cameras
            && let Ok(result) = rx.try_recv()
        {
            self.listing_cameras = None;
            self.cameras = result?;
        }
        let prev_camera = self.camera.clone();
        let width = ui.available_width().clamp(150., 466.);
        ComboBox::from_id_salt("camera")
            .width(width)
            .selected_text(
                self.camera
                    .as_ref()
                    .map_or("Спрашивать при включении", |v| {
                        v.1.as_str()
                    }),
            )
            .truncate()
            .show_ui(ui, |ui| {
                ui.set_max_width(width - 20.);
                ui.selectable_value(&mut self.camera, None, "Спрашивать при включении");
                for v in &self.cameras {
                    ui.selectable_value(&mut self.camera, Some(v.clone()), &v.1);
                }
            });
        if self.listing_cameras.is_some() {
            ui.spinner();
        } else if ui.button("Найти камеры").clicked() {
            self.listing_cameras = Some(crate::video::cameras(ui.ctx().clone()));
        }
        if self.camera != prev_camera {
            if let Some(n) = node {
                n.local_set(
                    "native-camera",
                    &serde_json::to_vec(&self.camera).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
            }
            if let (Some((id, _)), Some(video)) = (&self.camera, &self.video)
                && video.view.lock().unwrap().showing == Some(false)
            {
                video.command(Cmd::Set(Some(crate::video::Source::Camera(id.clone()))));
            }
        }
        ui.separator();
        self.voice_parameters(ui);
        if changed && let Some(n) = node {
            self.test = None;
            self.restart(n, ui.ctx());
            let bytes = serde_json::to_vec(&(&self.mic, &self.out)).map_err(|e| e.to_string())?;
            n.local_set("native-audio", &bytes)
                .map_err(|e| format!("Не удалось сохранить выбор устройств · {e}"))?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn key_label(code: u8) -> String {
    match code {
        4 => "Средняя кнопка мыши".into(),
        5 => "Боковая кнопка мыши 1".into(),
        6 => "Боковая кнопка мыши 2".into(),
        16 => "Shift".into(),
        17 => "Ctrl".into(),
        18 => "Alt".into(),
        32 => "Пробел".into(),
        112..=123 => format!("F{}", code - 111),
        _ => char::from(code).to_string(),
    }
}
impl Sound {
    pub(super) fn voice_parameters(&mut self, ui: &mut Ui) {
        use voice::Noise;
        let v = &mut self.tuning;
        let prev = *v;
        ui.strong("Настройка голоса");
        ui.spacing_mut().slider_width = (ui.available_width() - 70.).clamp(95., 270.);
        ui.label("Усиление микрофона");
        ui.add(Slider::new(&mut v.input, 0..=200).suffix(" %"));
        ui.label("Громкость звонка");
        ui.add(Slider::new(&mut v.output, 0..=200).suffix(" %"));
        ui.label("Активация микрофона");
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut v.hold, false, "Голосом");
            ui.selectable_value(&mut v.hold, true, "По нажатию");
        });
        if v.hold {
            #[cfg(windows)]
            {
                ComboBox::from_id_salt("talk_key")
                    .selected_text(key_label(v.key))
                    .height(190.)
                    .show_ui(ui, |ui| {
                        for key in [4, 5, 6, 16, 17, 18, 32]
                            .into_iter()
                            .chain(b'A'..=b'Z')
                            .chain(112..=123)
                        {
                            ui.selectable_value(&mut v.key, key, key_label(key));
                        }
                    });
                ui.small("Клавиша действует и при свёрнутом Mycel.");
            }
            ui.small("В звонке можно удерживать кнопку «Говорить».");
        } else {
            let meter = self
                .audio
                .as_ref()
                .filter(|_| self.live.is_some())
                .map(|a| a.state.meter_db())
                .or_else(|| {
                    self.test
                        .as_ref()
                        .filter(|t| t.input && !t.done.load(Relaxed))
                        .map(|t| t.state.meter_db())
                });
            ui.horizontal(|ui| {
                ui.label("Порог активации");
                if let Some(db) = meter {
                    ui.weak(format!("Сигнал {db:.0} дБ"));
                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                }
            });
            ui.horizontal(|ui| {
                let slider = ui.add(Slider::new(&mut v.threshold, -100..=0).show_value(false));
                if let Some(db) = meter {
                    let r = slider.rect;
                    let radius = r.height() * 0.5;
                    let x = |db: f32| {
                        egui::lerp(r.left() + radius..=r.right() - radius, (db + 100.) / 100.)
                    };
                    let knob = x(v.threshold as f32);
                    let color = if db >= v.threshold as f32 {
                        GREEN
                    } else {
                        Color32::from_rgb(231, 163, 61)
                    };
                    for (left, right) in
                        [(r.left(), x(db).min(knob - radius)), (knob + radius, x(db))]
                    {
                        if right > left && db > -100. {
                            ui.painter().rect_filled(
                                Rect::from_min_max(
                                    pos2(left, r.center().y - 3.),
                                    pos2(right, r.center().y + 3.),
                                ),
                                3,
                                color,
                            );
                        }
                    }
                }
                ui.add(
                    DragValue::new(&mut v.threshold)
                        .range(-100..=0)
                        .suffix(" дБ"),
                );
            });
            if meter.is_none()
                && self.live.is_none()
                && self.incoming.is_none()
                && self.test.as_ref().is_none_or(|t| t.done.load(Relaxed))
                && ui.link("Проверить порог · 8 сек").clicked()
            {
                self.test = Some(voice::Test::start(ui.ctx(), self.mic.clone(), true, *v));
            }
        }
        ui.label("Шумоподавление");
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut v.noise, Noise::Off, "Выкл.");
            ui.selectable_value(&mut v.noise, Noise::Light, "Лёгкое");
            ui.selectable_value(&mut v.noise, Noise::Normal, "RNNoise");
            #[cfg(any(windows, target_arch = "aarch64"))]
            ui.selectable_value(&mut v.noise, Noise::Strong, "GTCRN");
        });
        ui.checkbox(&mut v.echo, "Подавлять эхо");
        ui.checkbox(&mut v.auto, "Автоусиление микрофона");
        ui.spacing_mut().slider_width = (ui.available_width() - 112.).clamp(80., 270.);
        ui.label("Битрейт Opus");
        ui.add(Slider::new(&mut v.kbps, 16..=128).suffix(" кбит/с"));
        if ui.button("Вернуть параметры голоса по умолчанию").clicked()
        {
            *v = voice::Tuning::default();
        }
        if let Some(a) = &self.audio {
            let warning = a.state.filter_error.lock().unwrap();
            if !warning.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, warning.as_str());
            }
            if prev != *v {
                *a.state.tuning.lock().unwrap() = *v;
            }
        }
        if prev != *v {
            if let Some(t) = &self.test {
                *t.state.tuning.lock().unwrap() = *v;
            }
            self.tuning_dirty = true;
        }
    }

    pub(super) fn talk_button(&self, ui: &Ui, rect: Rect) {
        let Some(a) = &self.audio else { return };
        #[cfg(windows)]
        let label = if self.tuning.key >= 65 {
            format!("Говорить · {}", key_label(self.tuning.key))
        } else {
            "Говорить".into()
        };
        #[cfg(not(windows))]
        let label = "Говорить";
        let enabled = !self.mute && !self.deaf;
        let response = ui.interact(rect, ui.id().with("hold-to-talk"), Sense::click_and_drag());
        let down = enabled && response.is_pointer_button_down_on();
        let mut held = a.state.holding.lock().unwrap();
        if down {
            *held = Some(Instant::now());
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        } else {
            *held = None;
        }
        drop(held);
        let talking = enabled && self.tuning.talking(&a.state);
        let p = ui.painter();
        p.rect_filled(
            rect,
            9,
            if talking {
                Color32::from_rgb(25, 128, 78)
            } else {
                Color32::from_rgb(36, 37, 42)
            },
        );
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            if enabled { &label } else { "Выкл." },
            FontId::proportional(12.),
            if enabled { WHITE } else { DIM },
        );
        response.on_hover_text("Удерживайте, чтобы говорить");
    }
}
