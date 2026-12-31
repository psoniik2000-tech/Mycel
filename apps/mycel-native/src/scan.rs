//! QR recognition uses local camera frames only. A decoded link is never followed here.
use super::*;

pub struct Scan {
    pub expected: Option<String>,
    pub view: Arc<Mutex<View>>,
    pub tx: mpsc::SyncSender<Cmd>,
    pub result: mpsc::Receiver<Result<String>>,
}

impl Scan {
    pub fn start(ctx: &egui::Context, expected: Option<String>) -> Self {
        let view = Arc::new(Mutex::new(View::default()));
        let (tx, rx) = mpsc::sync_channel(3);
        let (done, result) = mpsc::channel();
        let preview = view.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = done.send(read(&ctx, &preview, rx));
            ctx.request_repaint();
        });
        #[cfg(target_os = "android")]
        crate::android::request_video(false, tx.clone());
        #[cfg(not(target_os = "android"))]
        let _ = tx.try_send(Cmd::List(false));
        Self {
            expected,
            view,
            tx,
            result,
        }
    }
}
impl Drop for Scan {
    fn drop(&mut self) {
        let _ = self.tx.try_send(Cmd::Set(None));
    }
}

fn read(ctx: &egui::Context, view: &Mutex<View>, rx: mpsc::Receiver<Cmd>) -> Result<String> {
    let source = backend()?;
    let mut decoder = quircs::Quirc::default();
    let mut camera: Option<Box<dyn v::FrameSource>> = None;
    let start = Instant::now();
    let mut last = start;
    while start.elapsed() < Duration::from_secs(90) {
        match rx.recv_timeout(Duration::from_millis(if camera.is_none() {
            200
        } else {
            110
        })) {
            Ok(Cmd::List(false)) => {
                let choices: Vec<_> = source
                    .cameras()
                    .into_iter()
                    .map(|c| (c.name, Source::Camera(c.id)))
                    .collect();
                anyhow::ensure!(!choices.is_empty(), "Камера не найдена или нет доступа");
                view.lock().unwrap().choices = choices;
                ctx.request_repaint();
            }
            Ok(Cmd::Set(Some(Source::Camera(id)))) => {
                camera = Some(source.open_camera(
                    Some(&id),
                    v::CaptureConstraints::new(1280, 720, 12),
                    v::no_wake(),
                )?);
                view.lock().unwrap().choices.clear();
                last = Instant::now();
            }
            #[cfg(target_os = "android")]
            Ok(Cmd::Denied) => anyhow::bail!("Нет доступа к камере"),
            Ok(Cmd::Set(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                anyhow::bail!("Нет доступа к камере")
            }
            _ => {}
        }
        let Some(input) = &mut camera else { continue };
        let Some(frame) = input.try_recv() else {
            anyhow::ensure!(
                last.elapsed() < Duration::from_secs(8),
                "Нет изображения с камеры"
            );
            continue;
        };
        last = Instant::now();
        let (w, h) = v::fit_within(frame.width, frame.height, 1280, 960);
        let planar = v::convert(&frame, w, h, v::PixelFormat::I420)?;
        let bytes = planar.planes().context("Нет видеокадра")?.to_tight(w, h);
        let y = bytes
            .data
            .get(..(w * h) as usize)
            .context("Неполный кадр")?;
        if let Some(text) = decode(&mut decoder, w as usize, h as usize, y) {
            return Ok(text);
        }
        display(ctx, view, [0; 32], &frame)?;
    }
    anyhow::bail!("Не удалось прочитать QR-код за 90 секунд")
}
fn decode(q: &mut quircs::Quirc, w: usize, h: usize, y: &[u8]) -> Option<String> {
    q.identify(w, h, y)
        .flatten()
        .find_map(|code| String::from_utf8(code.decode().ok()?.payload).ok())
}

#[test]
fn reads_native_qr() {
    let value = "mycel://contact/12345";
    let code = qrcode::QrCode::new(value).unwrap();
    let w = (code.width() + 8) * 5;
    let mut y = vec![255; w * w];
    for x in 0..code.width() {
        for j in 0..code.width() {
            if code[(x, j)] == qrcode::Color::Dark {
                for row in (j + 4) * 5..(j + 5) * 5 {
                    y[row * w + (x + 4) * 5..row * w + (x + 5) * 5].fill(0)
                }
            }
        }
    }
    assert_eq!(
        decode(&mut quircs::Quirc::default(), w, w, &y).as_deref(),
        Some(value)
    );
}
