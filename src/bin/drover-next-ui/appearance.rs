use egui::{
    Color32, CornerRadius, FontData, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Response,
    Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, vec2,
};
use std::path::PathBuf;

const fn c(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

#[derive(Clone, Copy)]
pub struct Paint {
    pub dark: bool,
    pub text: Color32,
    pub muted: Color32,
    pub icon: Color32,
    pub blue: Color32,
    pub green: Color32,
    pub amber: Color32,
    pub error: Color32,
    pub edge: Color32,
    pub field_edge: Color32,
    pub field: Color32,
    pub separator: Color32,
    pub shell: Gradient,
    pub title: Gradient,
    pub panel: Gradient,
    pub service: Gradient,
    pub client: Gradient,
    pub button: Gradient,
    pub auto: Gradient,
    pub primary: Gradient,
    pub service_edge: Color32,
    pub client_edge: Color32,
}

pub const DARK: Paint = Paint {
    dark: true,
    text: c(0xf1f5ff),
    muted: c(0xb4c3db),
    icon: c(0xc9d9f0),
    blue: c(0x82b9ff),
    green: c(0x59efc5),
    amber: c(0xf0bd72),
    error: c(0xff949a),
    edge: c(0x34465d),
    field_edge: c(0x3c506a),
    field: c(0x121b29),
    separator: c(0x344459),
    shell: gradient(0x111a26, 0x141d2a, 0x0d1520, 0x0e1520),
    title: gradient(0x263346, 0x1d2634, 0x1d2b3d, 0x151d27),
    panel: gradient(0x192a3b, 0x1a2435, 0x16202e, 0x171f2d),
    service: gradient(0x142636, 0x1c3c46, 0x172b33, 0x172531),
    client: gradient(0x142941, 0x1d3454, 0x172539, 0x192334),
    button: gradient(0x303f54, 0x2d394d, 0x263345, 0x273242),
    auto: gradient(0x374c70, 0x384867, 0x30405d, 0x303d57),
    primary: gradient(0x387af0, 0x3172e8, 0x235ed7, 0x235bd0),
    service_edge: c(0x397d82),
    client_edge: c(0x3b659e),
};

pub const LIGHT: Paint = Paint {
    dark: false,
    text: c(0x0e1a34),
    muted: c(0x44597e),
    icon: c(0x385174),
    blue: c(0x176bfd),
    green: c(0x008564),
    amber: c(0x985608),
    error: c(0xb9394b),
    edge: c(0xd0dcef),
    field_edge: c(0xa6b8d7),
    field: c(0xf3f6fe),
    separator: c(0xd1dcee),
    shell: gradient(0xf3f6fc, 0xeff4fb, 0xeef3fc, 0xf2f5fc),
    title: gradient(0xf5f8fe, 0xf3f6ff, 0xf1f5ff, 0xeff3fd),
    panel: gradient(0xffffff, 0xffffff, 0xfefeff, 0xfefeff),
    service: gradient(0xe5f5f2, 0xe1f2f1, 0xe4f3f1, 0xd8eeed),
    client: gradient(0xe5effd, 0xdde8fb, 0xdceafb, 0xd7e6fb),
    button: gradient(0xeaf0fd, 0xeaf0fc, 0xdfe7f8, 0xdfe7f8),
    auto: gradient(0xebf0fd, 0xeef2fc, 0xe0e7f8, 0xdfe8fa),
    primary: gradient(0x306eea, 0x336ee9, 0x1759d8, 0x1957d0),
    service_edge: c(0xcce7e6),
    client_edge: c(0xc5daf9),
};

#[derive(Clone, Copy)]
pub struct Gradient([Color32; 4]);

const fn gradient(tl: u32, tr: u32, bl: u32, br: u32) -> Gradient {
    Gradient([c(tl), c(tr), c(bl), c(br)])
}

impl Gradient {
    fn at(self, x: f32, y: f32) -> Color32 {
        let pixel = |channel: fn(&Color32) -> u8| {
            let [tl, tr, bl, br] = self.0.map(|color| channel(&color) as f32);
            ((tl + (tr - tl) * x) * (1.0 - y) + (bl + (br - bl) * x) * y).round() as u8
        };
        Color32::from_rgb(pixel(Color32::r), pixel(Color32::g), pixel(Color32::b))
    }

    pub fn glow(self, lift: f32) -> Self {
        Self(self.0.map(|color| color.gamma_multiply(lift)))
    }
}

pub fn surface(painter: &Painter, rect: Rect, radius: u8, colors: Gradient, border: Color32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let rounding = f32::from(radius).min(rect.height().min(rect.width()) * 0.5);
    if rounding == 0. || colors.0.iter().all(|c| *c == colors.0[0]) {
        painter.rect_filled(rect, radius, colors.0[0]);
        if border != Color32::TRANSPARENT {
            painter.rect_stroke(rect, radius, Stroke::new(1_f32, border), StrokeKind::Inside);
        }
        return;
    }
    let feather = (0.5 / painter.pixels_per_point()).min(rounding * 0.5);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), colors.at(0.5, 0.5));
    let corners = [
        (rect.right_top() + vec2(-rounding, rounding), -90.0_f32),
        (rect.right_bottom() + vec2(-rounding, -rounding), 0.0),
        (rect.left_bottom() + vec2(rounding, -rounding), 90.0),
        (rect.left_top() + vec2(rounding, rounding), 180.0),
    ];
    for (center, angle) in corners {
        for i in 0..=12 {
            let angle = (angle + i as f32 * 7.5).to_radians();
            let normal = vec2(angle.cos(), angle.sin());
            let point = center + normal * (rounding - feather);
            mesh.colored_vertex(
                point,
                colors.at(
                    ((point.x - rect.min.x) / rect.width()).clamp(0.0, 1.0),
                    ((point.y - rect.min.y) / rect.height()).clamp(0.0, 1.0),
                ),
            );
            mesh.colored_vertex(center + normal * (rounding + feather), Color32::TRANSPARENT);
        }
    }
    let count = mesh.vertices.len() as u32;
    for inside in (1..count).step_by(2) {
        let next = if inside + 2 == count { 1 } else { inside + 2 };
        mesh.add_triangle(0, inside, next);
        if feather > 0.0 {
            mesh.add_triangle(inside, inside + 1, next + 1);
            mesh.add_triangle(inside, next + 1, next);
        }
    }
    painter.add(Shape::mesh(mesh));
    if border != Color32::TRANSPARENT {
        painter.rect_stroke(
            rect,
            CornerRadius::same(radius),
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
    }
}

pub fn set_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|p| p.join("Fonts"));
    let mut strong = fonts.families[&FontFamily::Proportional].clone();
    if let Some(dir) = dir {
        if let Ok(font) = std::fs::read(dir.join("segoeui.ttf")) {
            fonts.font_data.insert(
                "segoe".into(),
                std::sync::Arc::new(FontData::from_owned(font)),
            );
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "segoe".into());
            strong.insert(0, "segoe".into());
        }
        if let Ok(font) = std::fs::read(dir.join("seguisb.ttf")) {
            fonts.font_data.insert(
                "segoe-semibold".into(),
                std::sync::Arc::new(FontData::from_owned(font)),
            );
            strong.insert(0, "segoe-semibold".into());
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("strong".into()), strong);
    ctx.set_fonts(fonts);
}

pub fn font(size: f32, strong: bool) -> FontId {
    if strong {
        FontId::new(size, FontFamily::Name("strong".into()))
    } else {
        FontId::proportional(size)
    }
}

pub fn apply_style(ctx: &egui::Context, paint: Paint) {
    let theme = if paint.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(theme);
    let mut style = (*ctx.style_of(theme)).clone();
    let mut visuals = if paint.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.override_text_color = Some(paint.text);
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.extreme_bg_color = paint.field;
    visuals.selection.bg_fill = paint.blue.gamma_multiply(0.38);
    visuals.selection.stroke = Stroke::new(1.0_f32, paint.blue);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, paint.field_edge);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, paint.blue);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, paint.blue);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        widget.corner_radius = 10.into();
    }
    style.visuals = visuals;
    ctx.set_style_of(theme, style);
}

#[derive(Clone, Copy)]
pub enum Icon {
    Gear,
    Back,
    Layers,
    Bolt,
    Document,
    Copy,
    Save,
    Trash,
    Globe,

    Stop,
    Check,
    Play,
    Signal,
    Moon,
    Sun,
    Minimize,
    Close,
}

pub fn icon(painter: &Painter, center: Pos2, size: f32, kind: Icon, color: Color32) {
    let unit = size / 24.0;
    let dot = |x: f32, y: f32| center + vec2(x - 12.0, y - 12.0) * unit;
    let stroke = Stroke::new(1.65 * unit, color);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(
            points.iter().map(|&(x, y)| dot(x, y)).collect(),
            stroke,
        ));
    };
    let circle = |x, y, radius| {
        painter.circle_stroke(dot(x, y), radius * unit, stroke);
    };
    match kind {
        Icon::Document => {
            line(&[
                (5., 2.),
                (15., 2.),
                (20., 7.),
                (20., 22.),
                (5., 22.),
                (5., 2.),
            ]);
            line(&[(14., 2.), (14., 8.), (20., 8.)]);
            line(&[(8., 12.), (17., 12.)]);
            line(&[(8., 16.), (15., 16.)]);
        }
        Icon::Globe => {
            circle(12., 12., 10.);
            line(&[(2., 12.), (22., 12.)]);
            line(&[
                (12., 2.),
                (9., 6.),
                (8., 12.),
                (9., 18.),
                (12., 22.),
                (15., 18.),
                (16., 12.),
                (15., 6.),
                (12., 2.),
            ]);
        }
        Icon::Save => {
            line(&[(12., 2.), (12., 16.)]);
            line(&[(6., 10.), (12., 16.), (18., 10.)]);
            line(&[(3., 15.), (3., 21.), (21., 21.), (21., 15.)]);
        }
        Icon::Copy => {
            line(&[(8., 8.), (21., 8.), (21., 21.), (8., 21.), (8., 8.)]);
            line(&[(5., 16.), (3., 16.), (3., 3.), (16., 3.), (16., 5.)]);
        }
        Icon::Trash => {
            line(&[(3., 6.), (21., 6.)]);
            line(&[(9., 6.), (9., 3.), (15., 3.), (15., 6.)]);
            line(&[(5., 6.), (6.5, 21.), (17.5, 21.), (19., 6.)]);
            line(&[(10., 10.), (10., 17.)]);
            line(&[(14., 10.), (14., 17.)]);
        }
        Icon::Gear => {
            let mut points = Vec::new();
            for i in 0..32 {
                let angle = i as f32 * std::f32::consts::TAU / 32.0;
                let radius = if i % 4 == 1 || i % 4 == 2 { 10.1 } else { 8.0 };
                points.push((12.0 + radius * angle.cos(), 12.0 + radius * angle.sin()));
            }
            points.push(points[0]);
            line(&points);
            circle(12.0, 12.0, 3.05);
        }
        Icon::Back => {
            line(&[(20., 12.), (4., 12.)]);
            line(&[(11., 5.), (4., 12.), (11., 19.)]);
        }
        Icon::Layers => {
            line(&[
                (1.8, 7.0),
                (12.0, 1.5),
                (22.2, 7.0),
                (12.0, 12.5),
                (1.8, 7.0),
            ]);
            line(&[(2.0, 12.3), (12.0, 17.8), (22.0, 12.3)]);
            line(&[(2.0, 17.3), (12.0, 22.8), (22.0, 17.3)]);
        }
        Icon::Bolt => line(&[
            (13.5, 1.5),
            (4.0, 13.0),
            (11.0, 13.0),
            (9.5, 22.0),
            (20.0, 10.1),
            (12.4, 10.1),
            (13.5, 1.5),
        ]),
        Icon::Stop => {
            painter.rect_stroke(
                Rect::from_min_max(dot(4.0, 4.0), dot(20.0, 20.0)),
                2,
                stroke,
                StrokeKind::Middle,
            );
        }
        Icon::Check => line(&[(3.0, 12.0), (9.0, 18.0), (21.5, 5.5)]),
        Icon::Play => line(&[(6.0, 3.0), (20.0, 12.0), (6.0, 21.0), (6.0, 3.0)]),
        Icon::Signal => {
            for (i, height) in [5.0, 9.0, 14.0, 20.0].into_iter().enumerate() {
                let x = 2.0 + i as f32 * 5.4;
                painter.rect_filled(
                    Rect::from_min_max(dot(x, 22.0 - height), dot(x + 3.3, 22.0)),
                    1,
                    color,
                );
            }
        }
        Icon::Moon => {
            let points = [
                (18.5, 17.4),
                (15.8, 19.8),
                (11.5, 20.7),
                (7.4, 19.2),
                (4.8, 15.9),
                (4.1, 11.3),
                (6.2, 7.0),
                (9.7, 4.2),
                (9.0, 8.8),
                (10.4, 12.9),
                (13.6, 15.9),
            ];
            painter.add(Shape::convex_polygon(
                points.into_iter().map(|(x, y)| dot(x, y)).collect(),
                color,
                Stroke::NONE,
            ));
        }
        Icon::Sun => {
            circle(12.0, 12.0, 4.1);
            for i in 0..8 {
                let angle = i as f32 * std::f32::consts::TAU / 8.0;
                let direction = vec2(angle.cos(), angle.sin()) * unit;
                painter.line_segment(
                    [center + direction * 7.1, center + direction * 10.0],
                    stroke,
                );
            }
        }
        Icon::Minimize => line(&[(4.0, 12.0), (20.0, 12.0)]),
        Icon::Close => {
            line(&[(5.0, 5.0), (19.0, 19.0)]);
            line(&[(19.0, 5.0), (5.0, 19.0)]);
        }
    }
}

pub fn logo(painter: &Painter, rect: Rect, _paint: Paint) {
    let context = painter.ctx();
    // The software rasterizer samples the nearest texel. Cache one icon at
    // the actual display size so small corners and the gaps stay smooth.
    let side = (rect.width() * painter.pixels_per_point())
        .round()
        .clamp(16., 256.) as u32;
    let id = egui::Id::new(("drover-next-brand-logo", side));
    let stored = context.data(|data| data.get_temp::<egui::TextureHandle>(id));
    let texture = stored.unwrap_or_else(|| {
        let icon = scaled_icon(side);
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        let texture = context.load_texture("Drover Next", image, egui::TextureOptions::LINEAR);
        context.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn scaled_icon(side: u32) -> egui::IconData {
    static ICON: std::sync::OnceLock<image::RgbaImage> = std::sync::OnceLock::new();
    let icon = ICON.get_or_init(|| {
        image::load_from_memory(include_bytes!("../../../assets/branding/drover-next.png"))
            .expect("valid Drover Next logo")
            .into_rgba8()
    });
    let image = image::imageops::resize(icon, side, side, image::imageops::FilterType::Lanczos3);
    egui::IconData {
        width: side,
        height: side,
        rgba: image.into_raw(),
    }
}

pub fn app_icon() -> egui::IconData {
    scaled_icon(64)
}

#[derive(Clone, Copy)]
pub enum ButtonTone {
    Primary,
    Normal,
    Auto,
}

pub fn action(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    icon_kind: Icon,
    tone: ButtonTone,
    enabled: bool,
    paint: Paint,
) -> Response {
    let response = ui
        .new_child(egui::UiBuilder::new().max_rect(rect))
        .add_enabled(
            enabled,
            egui::Button::new(egui::RichText::new(label).color(Color32::TRANSPARENT))
                .frame(false)
                .min_size(rect.size()),
        );
    let primary = matches!(tone, ButtonTone::Primary);
    let colors = match tone {
        ButtonTone::Primary => paint.primary,
        ButtonTone::Normal => paint.button,
        ButtonTone::Auto => paint.auto,
    };
    let lift = if response.is_pointer_button_down_on() {
        0.87
    } else if response.hovered() && enabled {
        if paint.dark || primary { 1.12 } else { 0.96 }
    } else if !enabled && primary {
        0.83
    } else {
        1.0
    };
    let border = if response.has_focus() {
        paint.blue
    } else if primary {
        c(0x69aaff)
    } else {
        paint.field_edge
    };
    surface(ui.painter(), rect, 11, colors.glow(lift), border);
    let text_color = if primary {
        Color32::WHITE
    } else if enabled {
        paint.text
    } else {
        paint.muted
    };
    let words = ui
        .painter()
        .layout_no_wrap(label.to_string(), font(14.1, true), text_color);
    let left = rect.center().x - (17.0 + 10.0 + words.size().x) / 2.0;
    icon(
        ui.painter(),
        Pos2::new(left + 8.5, rect.center().y),
        18.0,
        icon_kind,
        if primary { Color32::WHITE } else { paint.icon },
    );
    let text_pos = Pos2::new(left + 27.0, rect.center().y - words.size().y / 2.0);
    ui.painter().galley(text_pos, words, text_color);
    response.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    })
}

pub fn icon_button(
    ui: &Ui,
    rect: Rect,
    kind: Icon,
    title: &str,
    color: Color32,
    hover: Color32,
) -> Response {
    let response = ui.interact(rect, ui.id().with(title), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 8, hover);
    }
    icon(ui.painter(), rect.center(), 18.5, kind, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
