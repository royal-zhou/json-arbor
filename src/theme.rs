use egui::{Color32, Context, FontData, FontFamily, Stroke, Visuals};

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub bg: Color32,
    pub toolbar: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub key: Color32,
    pub string: Color32,
    pub number: Color32,
    pub keyword: Color32,
    pub punct: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub field: Color32,
    pub chip: Color32,
    pub selection: Color32,
    pub hover: Color32,
    pub hit: Color32,
    pub line: Color32,
    pub outline: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub grid: Color32,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            dark: true,
            bg: Color32::from_rgb(14, 19, 25),
            toolbar: Color32::from_rgb(20, 26, 34),
            panel: Color32::from_rgb(23, 30, 39),
            card: Color32::from_rgb(29, 38, 49),
            text: Color32::from_rgb(233, 240, 246),
            muted: Color32::from_rgb(164, 181, 196),
            key: Color32::from_rgb(129, 189, 242),
            string: Color32::from_rgb(154, 214, 152),
            number: Color32::from_rgb(242, 189, 121),
            keyword: Color32::from_rgb(206, 168, 240),
            punct: Color32::from_rgb(154, 174, 189),
            accent: Color32::from_rgb(79, 216, 168),
            accent_soft: Color32::from_rgba_unmultiplied(79, 216, 168, 28),
            on_accent: Color32::from_rgb(11, 35, 28),
            field: Color32::from_rgb(15, 21, 28),
            chip: Color32::from_rgb(33, 44, 56),
            selection: Color32::from_rgb(24, 52, 50),
            hover: Color32::from_rgb(28, 38, 49),
            hit: Color32::from_rgb(59, 48, 31),
            line: Color32::from_rgb(60, 75, 90),
            outline: Color32::from_rgb(105, 121, 136),
            danger: Color32::from_rgb(245, 134, 138),
            danger_soft: Color32::from_rgba_unmultiplied(245, 134, 138, 28),
            success: Color32::from_rgb(110, 219, 168),
            warning: Color32::from_rgb(242, 195, 108),
            grid: Color32::from_rgb(35, 47, 59),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            bg: Color32::from_rgb(240, 244, 246),
            toolbar: Color32::from_rgb(248, 250, 251),
            panel: Color32::from_rgb(253, 254, 254),
            card: Color32::from_rgb(244, 248, 249),
            text: Color32::from_rgb(24, 37, 46),
            muted: Color32::from_rgb(68, 86, 99),
            key: Color32::from_rgb(33, 86, 150),
            string: Color32::from_rgb(34, 103, 50),
            number: Color32::from_rgb(136, 70, 16),
            keyword: Color32::from_rgb(122, 62, 161),
            punct: Color32::from_rgb(70, 89, 103),
            accent: Color32::from_rgb(0, 101, 72),
            accent_soft: Color32::from_rgba_unmultiplied(0, 101, 72, 24),
            on_accent: Color32::from_rgb(244, 253, 249),
            field: Color32::from_rgb(237, 243, 245),
            chip: Color32::from_rgb(229, 237, 240),
            selection: Color32::from_rgb(218, 242, 234),
            hover: Color32::from_rgb(233, 241, 244),
            hit: Color32::from_rgb(250, 234, 200),
            line: Color32::from_rgb(185, 199, 209),
            outline: Color32::from_rgb(120, 137, 150),
            danger: Color32::from_rgb(184, 46, 58),
            danger_soft: Color32::from_rgba_unmultiplied(184, 46, 58, 22),
            success: Color32::from_rgb(11, 105, 67),
            warning: Color32::from_rgb(133, 74, 9),
            grid: Color32::from_rgb(222, 232, 236),
        }
    }

    pub fn kind_color(self, kind: crate::model::Kind) -> Color32 {
        match kind {
            crate::model::Kind::Null | crate::model::Kind::Bool => self.keyword,
            crate::model::Kind::Number => self.number,
            crate::model::Kind::String => self.string,
            crate::model::Kind::Array | crate::model::Kind::Object => self.key,
        }
    }

    pub fn kind_bg(self, kind: crate::model::Kind) -> Color32 {
        let alpha = if self.dark { 0.14 } else { 0.11 };
        self.kind_color(kind).gamma_multiply(alpha)
    }

    pub fn apply(self, ctx: &Context) {
        ctx.set_theme(if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        });
        let mut visuals = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        visuals.panel_fill = self.toolbar;
        visuals.window_fill = self.panel;
        visuals.extreme_bg_color = self.field;
        visuals.text_edit_bg_color = Some(self.field);
        visuals.faint_bg_color = self.hover;
        visuals.code_bg_color = self.field;
        visuals.override_text_color = Some(self.text);
        visuals.hyperlink_color = self.accent;
        visuals.selection.bg_fill = self.selection;
        visuals.selection.stroke = Stroke::new(1.0, self.accent);
        visuals.window_stroke = Stroke::new(1.0, self.line);
        visuals.window_corner_radius = egui::CornerRadius::same(8);
        visuals.menu_corner_radius = egui::CornerRadius::same(8);
        visuals.window_shadow = egui::Shadow::NONE;
        visuals.popup_shadow = egui::Shadow::NONE;
        tune_widget(
            &mut visuals.widgets.noninteractive,
            Color32::TRANSPARENT,
            self.muted,
            Color32::TRANSPARENT,
            self.field,
        );
        tune_widget(
            &mut visuals.widgets.inactive,
            self.chip,
            self.text,
            self.line,
            self.field,
        );
        tune_widget(
            &mut visuals.widgets.hovered,
            self.hover,
            self.text,
            self.accent,
            self.field,
        );
        tune_widget(
            &mut visuals.widgets.active,
            self.selection,
            self.text,
            self.accent,
            self.selection,
        );
        visuals.widgets.open = visuals.widgets.hovered;
        let mut style = (*ctx.style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.indent = 14.0;
        style.spacing.interact_size.y = 30.0;
        style.spacing.window_margin = egui::Margin::same(20);
        style.text_styles.extend([
            (egui::TextStyle::Body, egui::FontId::proportional(14.0)),
            (egui::TextStyle::Button, egui::FontId::proportional(13.0)),
            (egui::TextStyle::Heading, egui::FontId::proportional(20.0)),
            (egui::TextStyle::Monospace, egui::FontId::monospace(13.0)),
        ]);
        style.visuals = visuals;
        ctx.set_style(style);
    }
}

fn tune_widget(
    widget: &mut egui::style::WidgetVisuals,
    weak: Color32,
    fg: Color32,
    stroke: Color32,
    fill: Color32,
) {
    widget.weak_bg_fill = weak;
    widget.bg_fill = fill;
    widget.fg_stroke = Stroke::new(1.0, fg);
    widget.bg_stroke = Stroke::new(1.0, stroke);
    widget.corner_radius = egui::CornerRadius::same(6);
    widget.expansion = 0.0;
}

pub fn install_fonts(ctx: &Context) {
    let mut definitions = egui::FontDefinitions::default();
    let mut family = definitions.families[&FontFamily::Proportional].clone();
    if let Some(bytes) = read_first(&[
        "/System/Library/Fonts/Supplemental/DIN Alternate Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "C:\\Windows\\Fonts\\segoeuib.ttf",
    ]) {
        definitions
            .font_data
            .insert("arbor-display".into(), FontData::from_owned(bytes).into());
        family.insert(0, "arbor-display".into());
    }
    definitions.families.insert(display_family(), family);
    ctx.set_fonts(definitions);
    install_mono(ctx);
}

fn display_family() -> FontFamily {
    FontFamily::Name("arbor-display".into())
}

pub fn display_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, display_family())
}

pub fn install_mono(ctx: &Context) {
    let Some(bytes) = read_first(&[
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Monaco.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        "C:\\Windows\\Fonts\\consola.ttf",
    ]) else {
        return;
    };
    ctx.add_font(egui::epaint::text::FontInsert::new(
        "arbor-mono",
        FontData::from_owned(bytes),
        vec![egui::epaint::text::InsertFontFamily {
            family: FontFamily::Monospace,
            priority: egui::epaint::text::FontPriority::Highest,
        }],
    ));
}

pub fn ensure_cjk(ctx: &Context, loaded: &mut bool) -> bool {
    if *loaded {
        return true;
    }
    let font = system_cjk_font().or_else(|| {
        read_first(&[
            "/Library/Fonts/Arial Unicode.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.otf",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
        ])
        .map(FontData::from_owned)
    });
    let Some(font) = font else {
        return false;
    };
    ctx.add_font(egui::epaint::text::FontInsert::new(
        "arbor-cjk",
        font,
        [
            display_family(),
            FontFamily::Proportional,
            FontFamily::Monospace,
        ]
        .into_iter()
        .map(|family| egui::epaint::text::InsertFontFamily {
            family,
            priority: egui::epaint::text::FontPriority::Lowest,
        })
        .collect(),
    ));
    *loaded = true;
    true
}

#[cfg(target_os = "macos")]
fn system_cjk_font() -> Option<FontData> {
    use memmap2::Mmap;
    use std::{fs::File, sync::OnceLock};

    const PATH: &str = "/System/Library/Fonts/Supplemental/Arial Unicode.ttf";
    static FONT: OnceLock<Option<Mmap>> = OnceLock::new();
    let bytes = FONT
        .get_or_init(|| {
            let file = File::open(PATH).ok()?;
            // The OS font is on the read-only system volume. The mapping lives
            // for the process lifetime so egui and ab_glyph can borrow the bytes.
            let map = unsafe { Mmap::map(&file) }.ok()?;
            is_sfnt(&map).then_some(map)
        })
        .as_deref();
    bytes
        .map(FontData::from_static)
        .or_else(|| read_first(&[PATH]).map(FontData::from_owned))
}

#[cfg(windows)]
fn system_cjk_font() -> Option<FontData> {
    let fonts = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join("Fonts");
    ["msyh.ttc", "msyh.ttf", "msjh.ttc", "simsun.ttc", "simhei.ttf"]
        .into_iter()
        .find_map(|name| {
            let bytes = std::fs::read(fonts.join(name)).ok()?;
            is_sfnt(&bytes).then_some(FontData::from_owned(bytes))
        })
}

#[cfg(not(any(target_os = "macos", windows)))]
fn system_cjk_font() -> Option<FontData> {
    None
}

fn read_first(paths: &[&str]) -> Option<Vec<u8>> {
    for path in paths {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if is_sfnt(&bytes) {
            return Some(bytes);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_cjk_font_registers() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let mut loaded = false;
        assert!(ensure_cjk(&ctx, &mut loaded), "本机没有可用的中文字体");
        assert!(loaded);
        let _ = ctx.run(Default::default(), |ctx| {
            ctx.fonts_mut(|fonts| {
                assert!(fonts.has_glyphs(&egui::FontId::monospace(13.0), "材料成功"));
            });
        });
    }
}

fn is_sfnt(bytes: &[u8]) -> bool {
    bytes.len() > 12
        && (bytes.starts_with(&[0x00, 0x01, 0x00, 0x00])
            || bytes.starts_with(b"OTTO")
            || bytes.starts_with(b"ttcf")
            || bytes.starts_with(b"true")
            || bytes.starts_with(b"typ1"))
}
