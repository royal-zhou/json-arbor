use egui::{
    text::LayoutJob, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Stroke,
    TextFormat, Ui,
};

use crate::theme::Theme;

#[derive(Clone, Copy)]
pub enum Icon {
    Tree,
    Split,
    Code,
    Search,
    Undo,
    Redo,
    Sun,
    Moon,
    Help,
    Up,
    Down,
    Plus,
    Copy,
    Format,
    Trash,
}

impl Icon {
    pub fn paint(self, painter: &Painter, center: Pos2, color: Color32, scale: f32) {
        let p = |x, y| center + vec2(x, y) * scale;
        let stroke = Stroke::new(1.4 * scale, color);
        let line = |points: &[(f32, f32)]| {
            painter.add(egui::Shape::line(
                points.iter().map(|&(x, y)| p(x, y)).collect(),
                stroke,
            ));
        };
        match self {
            Self::Tree => {
                line(&[(-4.5, -5.5), (-4.5, 5.5), (4.5, 5.5)]);
                line(&[(-4.5, 0.0), (4.5, 0.0)]);
                for (x, y) in [(-4.5, -5.5), (4.5, 0.0), (4.5, 5.5)] {
                    painter.circle_filled(p(x, y), 1.8 * scale, color);
                }
            }
            Self::Split => {
                let rect = Rect::from_center_size(center, vec2(12.0, 10.5) * scale);
                painter.rect_stroke(rect, 2.0 * scale, stroke, egui::StrokeKind::Inside);
                line(&[(0.0, -5.2), (0.0, 5.2)]);
            }
            Self::Code => {
                line(&[(-2.5, -3.5), (-6.0, 0.0), (-2.5, 3.5)]);
                line(&[(2.5, -3.5), (6.0, 0.0), (2.5, 3.5)]);
                line(&[(1.2, -5.0), (-1.2, 5.0)]);
            }
            Self::Search => {
                painter.circle_stroke(p(-1.2, -1.2), 4.4 * scale, stroke);
                line(&[(2.0, 2.0), (6.0, 6.0)]);
            }
            Self::Undo | Self::Redo => {
                let d = if matches!(self, Self::Undo) {
                    1.0
                } else {
                    -1.0
                };
                line(&[(-2.5 * d, -6.0), (-6.0 * d, -2.5), (-2.5 * d, 1.0)]);
                line(&[
                    (-6.0 * d, -2.5),
                    (1.5 * d, -2.5),
                    (4.5 * d, -1.0),
                    (5.5 * d, 1.5),
                    (5.5 * d, 5.0),
                ]);
            }
            Self::Sun => {
                painter.circle_stroke(center, 3.0 * scale, stroke);
                for i in 0..8 {
                    let angle = i as f32 * std::f32::consts::FRAC_PI_4;
                    let (y, x) = angle.sin_cos();
                    line(&[(x * 5.1, y * 5.1), (x * 6.9, y * 6.9)]);
                }
            }
            Self::Moon => {
                line(&[
                    (0.0, -6.4),
                    (-3.6, -5.2),
                    (-5.8, -2.4),
                    (-6.0, 1.4),
                    (-4.0, 4.8),
                    (-0.6, 6.1),
                    (3.3, 5.2),
                    (6.0, 2.1),
                    (2.6, 2.2),
                    (-0.3, 0.4),
                    (-1.4, -2.6),
                    (0.0, -6.4),
                ]);
            }
            Self::Help => {
                painter.circle_stroke(center, 6.4 * scale, stroke);
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    "?",
                    FontId::proportional(10.0 * scale),
                    color,
                );
            }
            Self::Up | Self::Down => {
                let d = if matches!(self, Self::Up) { 1.0 } else { -1.0 };
                line(&[(-3.5, d * 0.5), (0.0, d * -3.0), (3.5, d * 0.5)]);
                line(&[(0.0, d * -3.0), (0.0, d * 4.0)]);
            }
            Self::Plus => {
                line(&[(-4.5, 0.0), (4.5, 0.0)]);
                line(&[(0.0, -4.5), (0.0, 4.5)]);
            }
            Self::Copy => {
                let back = Rect::from_center_size(p(-1.5, -1.5), vec2(7.0, 8.0) * scale);
                let front = Rect::from_center_size(p(1.5, 1.5), vec2(7.0, 8.0) * scale);
                painter.rect_stroke(back, 1.5 * scale, stroke, egui::StrokeKind::Inside);
                painter.rect_filled(front, 1.5 * scale, Color32::TRANSPARENT);
                painter.rect_stroke(front, 1.5 * scale, stroke, egui::StrokeKind::Inside);
            }
            Self::Format => {
                line(&[(-5.0, -4.0), (5.0, -4.0)]);
                line(&[(-2.0, 0.0), (5.0, 0.0)]);
                line(&[(-2.0, 4.0), (5.0, 4.0)]);
                line(&[(-5.0, -1.0), (-5.0, 4.0)]);
            }
            Self::Trash => {
                line(&[(-4.5, -3.5), (4.5, -3.5)]);
                line(&[(-2.0, -5.5), (2.0, -5.5)]);
                line(&[(-3.5, -3.5), (-2.8, 5.0), (2.8, 5.0), (3.5, -3.5)]);
            }
        }
    }
}

pub fn icon_text_button(
    ui: &mut Ui,
    theme: Theme,
    icon: Icon,
    label: &str,
    fg: Color32,
    fill: Color32,
    border: Color32,
) -> Response {
    let font = FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), fg);
    let width = galley.size().x + 36.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    let bg = if response.is_pointer_button_down_on() {
        theme.selection
    } else if response.hovered() {
        theme.hover
    } else {
        fill
    };
    let stroke = if response.hovered() {
        Stroke::new(1.0, theme.accent.gamma_multiply(0.6))
    } else if border == Color32::TRANSPARENT {
        Stroke::NONE
    } else {
        Stroke::new(1.0, border)
    };
    ui.painter()
        .rect(rect, 6.0, bg, stroke, egui::StrokeKind::Inside);
    icon.paint(
        ui.painter(),
        Pos2::new(rect.left() + 14.0, rect.center().y),
        fg,
        0.9,
    );
    ui.painter().text(
        Pos2::new(rect.left() + 26.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    response
}

pub fn icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let visuals = ui.style().interact(&response);
    if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
        ui.painter().rect(
            rect,
            6.0,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    icon.paint(ui.painter(), rect.center(), visuals.fg_stroke.color, 1.0);
    response.on_hover_text(label)
}

pub fn segmented_tab(
    ui: &mut Ui,
    theme: Theme,
    selected: bool,
    icon: Option<Icon>,
    label: &str,
) -> Response {
    let font = FontId::proportional(13.0);
    let text_galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        font.clone(),
        if selected { theme.text } else { theme.muted },
    );
    let icon_w = if icon.is_some() { 18.0 } else { 0.0 };
    let width = text_galley.size().x + icon_w + 20.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    let bg = if selected {
        theme.selection
    } else if response.hovered() {
        theme.hover
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.0, theme.accent.gamma_multiply(0.55))
    } else {
        Stroke::NONE
    };
    ui.painter()
        .rect(rect, 6.0, bg, stroke, egui::StrokeKind::Inside);
    let content_color = if selected {
        theme.accent
    } else if response.hovered() {
        theme.text
    } else {
        theme.muted
    };
    let mut text_x = rect.left() + 10.0;
    if let Some(ic) = icon {
        ic.paint(
            ui.painter(),
            Pos2::new(rect.left() + 16.0, rect.center().y),
            content_color,
            0.88,
        );
        text_x += 18.0;
    }
    ui.painter().text(
        Pos2::new(text_x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        if selected { theme.text } else { content_color },
    );
    response
}

pub fn badge_pill(ui: &mut Ui, label: &str, fg: Color32, bg: Color32) {
    egui::Frame::default()
        .fill(bg)
        .corner_radius(5)
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(label).font(FontId::monospace(11.0)).color(fg));
        });
}

pub fn keycap(ui: &mut Ui, theme: Theme, keys: &str) {
    egui::Frame::default()
        .fill(theme.field)
        .stroke(Stroke::new(1.0, theme.line))
        .corner_radius(5)
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(keys)
                    .font(FontId::monospace(12.0))
                    .color(theme.number),
            );
        });
}

pub fn section_card(theme: Theme) -> egui::Frame {
    egui::Frame::default()
        .fill(theme.card)
        .stroke(Stroke::new(1.0, theme.line))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 10))
}

pub fn clipped_label(ui: &mut Ui, text: egui::RichText) -> Response {
    ui.add(egui::Label::new(text).truncate())
}

pub fn divider(ui: &mut Ui, theme: Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme.line);
}

pub fn workspace_frame(theme: Theme) -> egui::Frame {
    egui::Frame::default()
        .fill(theme.panel)
        .stroke(Stroke::new(1.0, theme.line))
        .corner_radius(10)
}

/// Tokenize JSON text into syntax-colored segments for `egui::TextEdit` and read-only previews.
pub fn highlight_json_layout(
    text: &str,
    theme: Theme,
    font: FontId,
    wrap_width: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let push_seg = |job: &mut LayoutJob, start: usize, end: usize, color: Color32| {
        if start < end {
            job.append(
                &text[start..end],
                0.0,
                TextFormat::simple(font.clone(), color),
            );
        }
    };

    while i < len {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\n' | b'\r' => {
                let start = i;
                i += 1;
                while i < len && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
                    i += 1;
                }
                push_seg(&mut job, start, i, theme.text);
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                // Peek past whitespace to see if this string is an object key followed by ':'
                let mut look = i;
                while look < len && matches!(bytes[look], b' ' | b'\t' | b'\n' | b'\r') {
                    look += 1;
                }
                let is_key = look < len && bytes[look] == b':';
                let color = if is_key { theme.key } else { theme.string };
                push_seg(&mut job, start, i, color);
            }
            b'{' | b'}' | b'[' | b']' | b':' | b',' => {
                let start = i;
                i += 1;
                push_seg(&mut job, start, i, theme.punct);
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < len
                    && (bytes[i].is_ascii_digit()
                        || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
                {
                    i += 1;
                }
                push_seg(&mut job, start, i, theme.number);
            }
            b't' | b'f' | b'n' => {
                let start = i;
                while i < len && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = &text[start..i];
                let color = if matches!(word, "true" | "false" | "null") {
                    theme.keyword
                } else {
                    theme.danger
                };
                push_seg(&mut job, start, i, color);
            }
            _ => {
                let start = i;
                // Advance by one UTF-8 char
                let ch_len = text[start..].chars().next().map_or(1, |c| c.len_utf8());
                i += ch_len;
                push_seg(&mut job, start, i, theme.danger);
            }
        }
    }

    job
}

pub fn tree_illustration(painter: &Painter, rect: Rect, theme: Theme) {
    let scale = (rect.width() / 392.0).min(rect.height() / 308.0);
    let origin = rect.center() - vec2(196.0, 154.0) * scale;
    let p = |x, y| origin + vec2(x, y) * scale;
    let stroke = Stroke::new(1.0, theme.line);
    for y in (8..308).step_by(16) {
        for x in (8..392).step_by(16) {
            painter.circle_filled(p(x as f32, y as f32), 0.9, theme.grid);
        }
    }

    let line = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().map(|&(x, y)| p(x, y)).collect(),
            Stroke::new(1.2, theme.muted.gamma_multiply(0.62)),
        ));
    };
    line(&[(118.0, 92.0), (118.0, 236.0), (156.0, 236.0)]);
    line(&[(118.0, 146.0), (156.0, 146.0)]);
    line(&[(196.0, 164.0), (196.0, 194.0), (221.0, 194.0)]);
    for point in [p(118.0, 146.0), p(118.0, 236.0), p(196.0, 194.0)] {
        painter.circle_filled(point, 2.6 * scale, theme.accent);
    }

    let node = |xy: Pos2, width, height, fill, border| {
        let rect = Rect::from_min_size(xy, vec2(width, height) * scale);
        painter.rect(rect, 8.0, fill, border, egui::StrokeKind::Inside);
        rect
    };
    let root = node(
        p(54.0, 42.0),
        266.0,
        52.0,
        theme.selection,
        Stroke::new(1.0, theme.accent),
    );
    Icon::Tree.paint(
        painter,
        root.left_center() + vec2(25.0 * scale, 0.0),
        theme.accent,
        1.15 * scale,
    );
    let text = |x, y, value: &str, size, color| {
        painter.text(
            p(x, y),
            Align2::LEFT_CENTER,
            value,
            FontId::monospace(size * scale),
            color,
        );
    };
    text(100.0, 68.0, "{ }", 18.0, theme.accent);
    text(194.0, 68.0, "JSON", 13.0, theme.text);

    node(p(156.0, 128.0), 178.0, 36.0, theme.panel, stroke);
    text(171.0, 146.0, "items", 14.0, theme.key);
    text(295.0, 146.0, "[ ]", 13.0, theme.punct);

    node(p(221.0, 177.0), 137.0, 34.0, theme.panel, stroke);
    text(234.0, 194.0, "[0]", 13.0, theme.punct);
    text(280.0, 194.0, "\"arbor\"", 13.0, theme.string);

    node(p(156.0, 218.0), 178.0, 36.0, theme.panel, stroke);
    text(171.0, 236.0, "ready", 14.0, theme.key);
    text(289.0, 236.0, "true", 13.0, theme.keyword);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_syntax_highlighter_handles_keys_values_and_utf8() {
        let theme = Theme::dark();
        let src = r#"{"标题": "hello", "count": 42, "ok": true, "bad": oops}"#;
        let job = highlight_json_layout(src, theme, FontId::monospace(13.0), f32::INFINITY);
        let reconstructed: String = job.sections.iter().map(|s| &job.text[s.byte_range.clone()]).collect();
        assert_eq!(reconstructed, src);
        assert!(job.sections.iter().any(|s| s.format.color == theme.key));
        assert!(job.sections.iter().any(|s| s.format.color == theme.string));
        assert!(job.sections.iter().any(|s| s.format.color == theme.number));
        assert!(job.sections.iter().any(|s| s.format.color == theme.keyword));
        assert!(job.sections.iter().any(|s| s.format.color == theme.danger));
    }
}
