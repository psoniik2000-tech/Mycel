use super::*;
use std::collections::VecDeque;
use unicode_segmentation::UnicodeSegmentation;

const SETS: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/emoji_sets.rs"));
const GLYPHS: &[(&str, usize, usize)] = include!(concat!(env!("OUT_DIR"), "/emoji.rs"));
const SVG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/emoji.bin"));
const RECENT: &str = "native-emoji-recent";

pub(super) fn index(g: &str) -> Option<usize> {
    // Match emoji.ts: plain ©/®/arrows stay text, ZWJ filenames keep selectors.
    if g.chars().next()? < '\u{2300}' && !g.contains(['\u{fe0f}', '\u{20e3}']) {
        return None;
    }
    let plain;
    let key = if g.contains('\u{fe0f}') && !g.contains('\u{200d}') {
        plain = g.replace('\u{fe0f}', "");
        plain.as_str()
    } else {
        g
    };
    GLYPHS.binary_search_by_key(&key, |g| g.0).ok()
}

fn raster(id: usize) -> Option<ColorImage> {
    let (_, start, end) = GLYPHS[id];
    let tree =
        resvg::usvg::Tree::from_data(&SVG[start..end], &Default::default(), &Default::default())
            .ok()?;
    let size = tree.size();
    let mut pixels = resvg::tiny_skia::Pixmap::new(72, 72)?;
    let scale = resvg::tiny_skia::Transform::from_scale(72. / size.width(), 72. / size.height());
    resvg::render(&tree, scale, &mut pixels.as_mut());
    Some(ColorImage::from_rgba_premultiplied([72, 72], pixels.data()))
}

#[derive(Default)]
pub(super) struct Emoji {
    // One small cache for the picker, message text and reactions.
    images: HashMap<usize, TextureHandle>,
    order: VecDeque<usize>,
    group: Option<usize>,
    recent: Vec<String>,
}

impl Emoji {
    pub fn load(&mut self, n: &Node) {
        self.recent = n
            .local_get(RECENT)
            .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
            .unwrap_or_default();
        self.recent.truncate(24);
        self.recent.retain(|g| index(g).is_some());
        self.group = self.recent.is_empty().then_some(0);
    }

    fn remember(&mut self, g: &str, n: Option<&Node>) {
        self.recent.retain(|item| item != g);
        self.recent.insert(0, g.to_owned());
        self.recent.truncate(24);
        if let Some(n) = n {
            let _ = n.local_set(RECENT, &serde_json::to_vec(&self.recent).unwrap());
        }
    }

    pub fn paint(&mut self, ui: &Ui, rect: Rect, id: usize) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        if !self.images.contains_key(&id) {
            let Some(img) = raster(id) else { return };
            if self.order.len() >= 384
                && let Some(old) = self.order.pop_front()
            {
                self.images.remove(&old);
            }
            self.images.insert(
                id,
                ui.ctx()
                    .load_texture(GLYPHS[id].0, img, TextureOptions::LINEAR),
            );
            self.order.push_back(id);
        }
        Image::new(&self.images[&id]).paint_at(ui, rect);
    }

    pub fn picker(&mut self, ui: &mut Ui, node: Option<&Node>, field: Color32) -> Option<String> {
        if self.group.is_none() && self.recent.is_empty() {
            self.group = Some(0);
        }
        let width = ((ui.available_width() - 10.) / (SETS.len() + 1) as f32).clamp(23., 36.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(1.);
            let groups = (!self.recent.is_empty())
                .then_some((None, "🕘"))
                .into_iter()
                .chain(SETS.iter().enumerate().map(|(i, s)| (Some(i), s.0)));
            for (id, icon) in groups {
                if self.button(ui, icon, width, id == self.group, field) {
                    self.group = id;
                }
            }
        });
        ui.separator();
        let recent;
        let items = if let Some(i) = self.group {
            SETS[i].1
        } else {
            recent = self.recent.join(" ");
            &recent
        };
        let mut pick = None;
        ScrollArea::vertical()
            .id_salt(("emoji", self.group))
            .max_height((ui.ctx().screen_rect().height() * 0.38).min(304.))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(2.);
                    for g in items.split_whitespace() {
                        if self.button(ui, g, 36., false, field) {
                            pick = Some(g.to_owned());
                        }
                    }
                });
            });
        if let Some(g) = &pick {
            self.remember(g, node);
        }
        pick
    }

    fn button(&mut self, ui: &mut Ui, g: &str, size: f32, active: bool, field: Color32) -> bool {
        let (rect, res) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
        if active || res.hovered() {
            ui.painter().rect_filled(
                rect,
                7,
                if active {
                    ui.visuals().selection.bg_fill
                } else {
                    field
                },
            );
        }
        if let Some(id) = index(g) {
            self.paint(ui, rect.shrink(5.), id);
        } else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                g,
                FontId::proportional(16.),
                ui.visuals().text_color(),
            );
        }
        res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, g));
        res.clicked()
    }

    pub fn message(&mut self, ui: &mut Ui, text: &str, size: f32) {
        if !text.chars().any(|c| c >= '\u{2300}') {
            ui.add(
                Label::new(RichText::new(text).size(size))
                    .wrap()
                    .selectable(true),
            );
            return;
        }
        let mut only = true;
        let mut glyphs = Vec::new();
        for (start, g) in text.grapheme_indices(true) {
            if let Some(id) = index(g) {
                glyphs.push((start, g, id));
            } else if !g.trim().is_empty() {
                only = false;
            }
        }
        if glyphs.is_empty() {
            ui.add(
                Label::new(RichText::new(text).size(size))
                    .wrap()
                    .selectable(true),
            );
            return;
        }
        let large = only && glyphs.len() <= 3;
        let side = if large { 44. } else { size * 1.15 };
        let color = ui.visuals().text_color();
        let regular = TextFormat::simple(FontId::proportional(size), color);
        let mut job = egui::text::LayoutJob::default();
        let mut icons = Vec::with_capacity(glyphs.len());
        let mut last = 0;
        let mut offset = 0;
        // Reserve one advance per grapheme. Retain the original Unicode, including
        // skin tones and ZWJ sequences, in egui's selection and clipboard.
        ui.fonts(|fonts| {
            for (start, g, id) in glyphs {
                if last < start {
                    job.append(&text[last..start], 0., regular.clone());
                    offset += text[last..start].chars().count();
                }
                icons.push((offset, id));
                let width: f32 = g
                    .chars()
                    .map(|c| fonts.glyph_width(&regular.font_id, c))
                    .sum();
                job.append(
                    g,
                    0.,
                    TextFormat {
                        font_id: FontId::proportional(size * (side + 2.) / width.max(size * 0.5)),
                        line_height: Some(side + 3.),
                        color: Color32::TRANSPARENT,
                        ..Default::default()
                    },
                );
                offset += g.chars().count();
                last = start + g.len();
            }
        });
        if last < text.len() {
            job.append(&text[last..], 0., regular);
        }
        let (pos, galley, response) = Label::new(job).wrap().selectable(true).layout_in_ui(ui);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, text));
        if !ui.is_rect_visible(response.rect) {
            return;
        }
        egui::text_selection::LabelSelectionState::label_text_selection(
            ui,
            &response,
            pos,
            galley.clone(),
            color,
            Stroke::NONE,
        );
        let mut base = 0;
        let mut icons = icons.into_iter().peekable();
        for row in &galley.rows {
            while let Some(&(at, id)) = icons.peek() {
                if at >= base + row.glyphs.len() {
                    break;
                }
                let x = pos.x + row.pos.x + row.glyphs[at - base].pos.x + 1.;
                let y = pos.y + row.pos.y + (row.size.y - side) * 0.5;
                self.paint(ui, Rect::from_min_size(pos2(x, y), Vec2::splat(side)), id);
                icons.next();
            }
            base += row.glyphs.len() + usize::from(row.ends_with_newline);
        }
    }
}

#[test]
fn original_categories_and_unicode_sequences() {
    assert_eq!(SETS.len(), 9);
    assert_eq!(GLYPHS.len(), 3720);
    assert!(GLYPHS.windows(2).all(|w| w[0].0 < w[1].0));
    for g in SETS
        .iter()
        .flat_map(|(icon, items)| std::iter::once(*icon).chain(items.split_whitespace()))
    {
        assert!(index(g).is_some(), "{g}");
    }
    for g in ["❤️", "🇷🇺", "👨‍👩‍👧‍👦", "👩🏻‍💻", "1️⃣", "©️"]
    {
        let img = raster(index(g).unwrap()).unwrap();
        assert!(img.pixels.iter().any(|c| c.a() != 0));
    }
    assert!(index("©").is_none());
    assert_eq!(index("❤"), index("❤️"));
}
