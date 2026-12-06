//! Look and feel: colours, fonts, spacing, and the vector icons drawn by OpenRar.

use egui::{epaint::PathStroke, Color32, Painter, Pos2, Rect, Rounding, Shape, Stroke, Vec2};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub border: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub accent2: Color32,
    pub danger: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub folder: Color32,
    pub archive: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: Color32::from_rgb(0x15, 0x17, 0x1c),
            panel: Color32::from_rgb(0x1b, 0x1e, 0x25),
            sidebar: Color32::from_rgb(0x18, 0x1a, 0x21),
            card: Color32::from_rgb(0x23, 0x27, 0x30),
            border: Color32::from_rgb(0x2c, 0x31, 0x3c),
            text: Color32::from_rgb(0xe8, 0xea, 0xf0),
            dim: Color32::from_rgb(0x8b, 0x92, 0xa3),
            accent: Color32::from_rgb(0x7c, 0x6c, 0xff),
            accent2: Color32::from_rgb(0x3d, 0xb8, 0xff),
            danger: Color32::from_rgb(0xff, 0x5f, 0x6d),
            ok: Color32::from_rgb(0x3d, 0xd6, 0x8c),
            warn: Color32::from_rgb(0xff, 0xb3, 0x47),
            hover: Color32::from_rgb(0x26, 0x2a, 0x35),
            selected: Color32::from_rgba_unmultiplied(0x7c, 0x6c, 0xff, 0x48),
            folder: Color32::from_rgb(0xff, 0xc2, 0x4d),
            archive: Color32::from_rgb(0xa9, 0x8b, 0xff),
        }
    } else {
        Palette {
            bg: Color32::from_rgb(0xf6, 0xf7, 0xfb),
            panel: Color32::from_rgb(0xff, 0xff, 0xff),
            sidebar: Color32::from_rgb(0xef, 0xf1, 0xf7),
            card: Color32::from_rgb(0xff, 0xff, 0xff),
            border: Color32::from_rgb(0xdd, 0xe1, 0xea),
            text: Color32::from_rgb(0x1b, 0x1e, 0x28),
            dim: Color32::from_rgb(0x67, 0x6e, 0x80),
            accent: Color32::from_rgb(0x5b, 0x4b, 0xf0),
            accent2: Color32::from_rgb(0x12, 0x8c, 0xe0),
            danger: Color32::from_rgb(0xe0, 0x36, 0x4a),
            ok: Color32::from_rgb(0x12, 0xa1, 0x5e),
            warn: Color32::from_rgb(0xd9, 0x84, 0x0b),
            hover: Color32::from_rgb(0xec, 0xee, 0xf6),
            selected: Color32::from_rgba_unmultiplied(0x5b, 0x4b, 0xf0, 0x30),
            folder: Color32::from_rgb(0xf5, 0xa6, 0x23),
            archive: Color32::from_rgb(0x6f, 0x55, 0xf0),
        }
    }
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    let p = palette(dark);
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.panel;
    v.window_fill = p.card;
    v.extreme_bg_color = if dark { Color32::from_rgb(0x12, 0x14, 0x18) } else { Color32::from_rgb(0xf1, 0xf3, 0xf8) };
    v.faint_bg_color = p.hover;
    v.window_rounding = Rounding::same(14.0);
    v.menu_rounding = Rounding::same(10.0);
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_shadow = egui::epaint::Shadow {
        offset: Vec2::new(0.0, 10.0),
        blur: 32.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if dark { 140 } else { 50 }),
    };
    v.popup_shadow = v.window_shadow;
    v.selection.bg_fill = p.selected;
    v.selection.stroke = Stroke::new(1.0_f32, p.accent);
    v.hyperlink_color = p.accent2;
    v.override_text_color = Some(p.text);
    let r = Rounding::same(8.0);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    // bg_fill paints check boxes, radio buttons and sliders: keep them visible on cards.
    v.widgets.inactive.bg_fill = v.extreme_bg_color;
    v.widgets.inactive.weak_bg_fill = if dark { Color32::from_rgb(0x2a, 0x2e, 0x39) } else { Color32::from_rgb(0xe9, 0xec, 0xf3) };
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, if dark { Color32::from_rgb(0x3a, 0x40, 0x4e) } else { Color32::from_rgb(0xc9, 0xcf, 0xdc) });
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.hovered.weak_bg_fill = if dark { Color32::from_rgb(0x34, 0x39, 0x46) } else { Color32::from_rgb(0xdf, 0xe3, 0xee) };
    v.widgets.hovered.bg_fill = v.widgets.hovered.weak_bg_fill;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent.gamma_multiply(0.6));
    v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, p.text);
    v.widgets.active.weak_bg_fill = p.accent.gamma_multiply(0.5);
    v.widgets.active.bg_fill = p.accent.gamma_multiply(0.5);
    v.widgets.active.fg_stroke = Stroke::new(1.5_f32, p.text);
    v.striped = false;
    ctx.set_visuals(v);

    ctx.style_mut(|s| {
        use egui::{FontFamily, FontId, TextStyle};
        s.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 26.0;
        s.spacing.window_margin = egui::Margin::same(18.0);
        s.spacing.menu_margin = egui::Margin::same(8.0);
        s.spacing.scroll = egui::style::ScrollStyle::floating();
    });
}

// ---------------------------------------------------------------------------
// Icons, drawn as vectors so they stay crisp at any size
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Add,
    Extract,
    ExtractHere,
    Test,
    View,
    Delete,
    Find,
    Info,
    Convert,
    Back,
    Up,
    Home,
    Desktop,
    Documents,
    Download,
    Pictures,
    Drive,
    Recent,
    Sun,
    Moon,
    Lock,
    Folder,
    File,
    Archive,
    FolderOpen,
}

fn st(c: Color32, w: f32) -> Stroke {
    Stroke::new(w, c)
}

fn poly(p: &Painter, pts: Vec<Pos2>, fill: Color32, stroke: Stroke) {
    p.add(Shape::convex_polygon(pts, fill, stroke));
}

fn line(p: &Painter, pts: Vec<Pos2>, s: Stroke) {
    p.add(Shape::line(pts, PathStroke::from(s)));
}

/// Draw `icon` filling `r` (square) with colour `c`.
pub fn draw(p: &Painter, r: Rect, icon: Icon, c: Color32) {
    let s = r.width();
    let w = (s / 12.0).max(1.4);
    let at = |x: f32, y: f32| Pos2::new(r.left() + x * s, r.top() + y * s);
    let stroke = st(c, w);
    match icon {
        Icon::Add => {
            draw_box(p, r, c, w);
            line(p, vec![at(0.5, 0.36), at(0.5, 0.72)], stroke);
            line(p, vec![at(0.32, 0.54), at(0.68, 0.54)], stroke);
        }
        Icon::Extract | Icon::ExtractHere => {
            // open tray with an arrow coming out
            line(p, vec![at(0.12, 0.55), at(0.12, 0.86), at(0.88, 0.86), at(0.88, 0.55)], stroke);
            line(p, vec![at(0.5, 0.66), at(0.5, 0.1)], stroke);
            line(p, vec![at(0.3, 0.3), at(0.5, 0.1), at(0.7, 0.3)], stroke);
            if icon == Icon::ExtractHere {
                p.circle_filled(at(0.82, 0.2), s * 0.09, c);
            }
        }
        Icon::Test => {
            p.circle_stroke(at(0.5, 0.5), s * 0.38, stroke);
            line(p, vec![at(0.32, 0.52), at(0.45, 0.65), at(0.7, 0.38)], st(c, w * 1.1));
        }
        Icon::View => {
            let mut pts = Vec::new();
            for i in 0..=16 {
                let t = i as f32 / 16.0;
                pts.push(at(0.08 + 0.84 * t, 0.5 - 0.28 * (t * std::f32::consts::PI).sin()));
            }
            for i in (0..=16).rev() {
                let t = i as f32 / 16.0;
                pts.push(at(0.08 + 0.84 * t, 0.5 + 0.28 * (t * std::f32::consts::PI).sin()));
            }
            p.add(Shape::closed_line(pts, PathStroke::from(stroke)));
            p.circle_filled(at(0.5, 0.5), s * 0.12, c);
        }
        Icon::Delete => {
            line(p, vec![at(0.16, 0.26), at(0.84, 0.26)], stroke);
            line(p, vec![at(0.38, 0.26), at(0.4, 0.14), at(0.6, 0.14), at(0.62, 0.26)], stroke);
            line(p, vec![at(0.24, 0.26), at(0.3, 0.88), at(0.7, 0.88), at(0.76, 0.26)], stroke);
            line(p, vec![at(0.43, 0.42), at(0.44, 0.74)], st(c, w * 0.8));
            line(p, vec![at(0.57, 0.42), at(0.56, 0.74)], st(c, w * 0.8));
        }
        Icon::Find => {
            p.circle_stroke(at(0.42, 0.42), s * 0.26, stroke);
            line(p, vec![at(0.62, 0.62), at(0.86, 0.86)], st(c, w * 1.4));
        }
        Icon::Info => {
            p.circle_stroke(at(0.5, 0.5), s * 0.38, stroke);
            p.circle_filled(at(0.5, 0.32), s * 0.05, c);
            line(p, vec![at(0.5, 0.45), at(0.5, 0.7)], st(c, w * 1.1));
        }
        Icon::Convert => {
            line(p, vec![at(0.16, 0.36), at(0.82, 0.36)], stroke);
            line(p, vec![at(0.64, 0.2), at(0.82, 0.36), at(0.64, 0.52)], stroke);
            line(p, vec![at(0.84, 0.66), at(0.18, 0.66)], stroke);
            line(p, vec![at(0.36, 0.5), at(0.18, 0.66), at(0.36, 0.82)], stroke);
        }
        Icon::Back => line(p, vec![at(0.62, 0.2), at(0.32, 0.5), at(0.62, 0.8)], st(c, w * 1.2)),
        Icon::Up => {
            line(p, vec![at(0.2, 0.55), at(0.5, 0.25), at(0.8, 0.55)], st(c, w * 1.2));
            line(p, vec![at(0.5, 0.25), at(0.5, 0.82)], st(c, w * 1.2));
        }
        Icon::Home => {
            line(p, vec![at(0.12, 0.5), at(0.5, 0.16), at(0.88, 0.5)], stroke);
            line(p, vec![at(0.24, 0.42), at(0.24, 0.86), at(0.76, 0.86), at(0.76, 0.42)], stroke);
            line(p, vec![at(0.42, 0.86), at(0.42, 0.62), at(0.58, 0.62), at(0.58, 0.86)], stroke);
        }
        Icon::Desktop => {
            p.rect_stroke(Rect::from_min_max(at(0.1, 0.16), at(0.9, 0.68)), Rounding::same(s * 0.06), stroke);
            line(p, vec![at(0.5, 0.68), at(0.5, 0.84)], stroke);
            line(p, vec![at(0.3, 0.86), at(0.7, 0.86)], stroke);
        }
        Icon::Documents => {
            draw_file(p, r.shrink(s * 0.06), c, w, false);
            line(p, vec![at(0.34, 0.5), at(0.66, 0.5)], st(c, w * 0.8));
            line(p, vec![at(0.34, 0.64), at(0.66, 0.64)], st(c, w * 0.8));
        }
        Icon::Download => {
            line(p, vec![at(0.5, 0.12), at(0.5, 0.66)], stroke);
            line(p, vec![at(0.28, 0.45), at(0.5, 0.67), at(0.72, 0.45)], stroke);
            line(p, vec![at(0.16, 0.86), at(0.84, 0.86)], stroke);
        }
        Icon::Pictures => {
            p.rect_stroke(Rect::from_min_max(at(0.1, 0.18), at(0.9, 0.82)), Rounding::same(s * 0.08), stroke);
            line(p, vec![at(0.16, 0.76), at(0.4, 0.5), at(0.56, 0.66), at(0.68, 0.56), at(0.86, 0.74)], stroke);
            p.circle_filled(at(0.66, 0.36), s * 0.07, c);
        }
        Icon::Drive => {
            p.rect_stroke(Rect::from_min_max(at(0.1, 0.3), at(0.9, 0.72)), Rounding::same(s * 0.1), stroke);
            p.circle_filled(at(0.74, 0.51), s * 0.05, c);
            line(p, vec![at(0.22, 0.51), at(0.5, 0.51)], st(c, w * 0.8));
        }
        Icon::Recent => {
            p.circle_stroke(at(0.5, 0.5), s * 0.38, stroke);
            line(p, vec![at(0.5, 0.28), at(0.5, 0.5), at(0.66, 0.6)], stroke);
        }
        Icon::Sun => {
            p.circle_stroke(at(0.5, 0.5), s * 0.17, stroke);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (sn, cs) = a.sin_cos();
                line(p, vec![at(0.5 + 0.29 * cs, 0.5 + 0.29 * sn), at(0.5 + 0.4 * cs, 0.5 + 0.4 * sn)], stroke);
            }
        }
        Icon::Moon => {
            let mut pts = Vec::new();
            for i in 0..=20 {
                let a = -2.2 + 4.4 * i as f32 / 20.0;
                pts.push(at(0.5 + 0.36 * a.cos(), 0.5 + 0.36 * a.sin()));
            }
            for i in (0..=20).rev() {
                let a = -1.75 + 3.5 * i as f32 / 20.0;
                pts.push(at(0.36 + 0.3 * a.cos(), 0.42 + 0.3 * a.sin()));
            }
            line(p, pts, stroke);
        }
        Icon::Lock => {
            p.rect_filled(Rect::from_min_max(at(0.2, 0.44), at(0.8, 0.88)), Rounding::same(s * 0.08), c);
            line(p, arc(at(0.5, 0.44), s * 0.2, std::f32::consts::PI, std::f32::consts::TAU), stroke);
        }
        Icon::Folder | Icon::FolderOpen => {
            let body = Rect::from_min_max(at(0.06, 0.26), at(0.94, 0.86));
            poly(
                p,
                vec![at(0.06, 0.2), at(0.38, 0.2), at(0.46, 0.28), at(0.94, 0.28), at(0.94, 0.4), at(0.06, 0.4)],
                c.gamma_multiply(0.75),
                Stroke::NONE,
            );
            p.rect_filled(body.translate(Vec2::new(0.0, s * 0.06)), Rounding::same(s * 0.08), c);
        }
        Icon::File => draw_file(p, r, c, w, true),
        Icon::Archive => {
            let body = Rect::from_min_max(at(0.14, 0.1), at(0.86, 0.92));
            p.rect_filled(body, Rounding::same(s * 0.1), c);
            let z = Color32::from_white_alpha(230);
            for i in 0..5 {
                let y = 0.18 + i as f32 * 0.09;
                let x = if i % 2 == 0 { 0.44 } else { 0.56 };
                p.rect_filled(Rect::from_center_size(at(x, y), Vec2::new(s * 0.12, s * 0.05)), 1.0, z);
            }
            p.rect_filled(Rect::from_min_max(at(0.4, 0.62), at(0.6, 0.8)), Rounding::same(s * 0.04), z);
        }
    }
}

fn arc(center: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
    (0..=16)
        .map(|i| {
            let a = from + (to - from) * i as f32 / 16.0;
            center + Vec2::new(radius * a.cos(), radius * a.sin())
        })
        .collect()
}

fn draw_box(p: &Painter, r: Rect, c: Color32, w: f32) {
    let s = r.width();
    let at = |x: f32, y: f32| Pos2::new(r.left() + x * s, r.top() + y * s);
    p.rect_stroke(Rect::from_min_max(at(0.14, 0.26), at(0.86, 0.86)), Rounding::same(s * 0.08), st(c, w));
    line(p, vec![at(0.14, 0.26), at(0.24, 0.1), at(0.76, 0.1), at(0.86, 0.26)], st(c, w));
}

fn draw_file(p: &Painter, r: Rect, c: Color32, w: f32, filled: bool) {
    let s = r.width();
    let at = |x: f32, y: f32| Pos2::new(r.left() + x * s, r.top() + y * s);
    let pts = vec![at(0.2, 0.06), at(0.6, 0.06), at(0.82, 0.28), at(0.82, 0.94), at(0.2, 0.94)];
    if filled {
        p.add(Shape::convex_polygon(pts, c, Stroke::NONE));
        poly(p, vec![at(0.6, 0.06), at(0.82, 0.28), at(0.6, 0.28)], Color32::from_white_alpha(120), Stroke::NONE);
    } else {
        p.add(Shape::closed_line(pts, PathStroke::from(st(c, w))));
        line(p, vec![at(0.6, 0.06), at(0.6, 0.28), at(0.82, 0.28)], st(c, w));
    }
}

/// Colour for a file by its extension, so lists are easy to scan.
pub fn file_color(name: &str, pal: &Palette) -> Color32 {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "heic" => Color32::from_rgb(0x3d, 0xc7, 0xa0),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" => Color32::from_rgb(0xff, 0x7a, 0xa8),
        "mp4" | "mkv" | "avi" | "mov" | "webm" => Color32::from_rgb(0xff, 0x8a, 0x4c),
        "pdf" => Color32::from_rgb(0xf0, 0x52, 0x52),
        "doc" | "docx" | "odt" | "rtf" | "txt" | "md" => Color32::from_rgb(0x4c, 0x9a, 0xff),
        "xls" | "xlsx" | "ods" | "csv" => Color32::from_rgb(0x2e, 0xb8, 0x6b),
        "exe" | "msi" | "dll" | "bat" | "sh" | "app" | "deb" => Color32::from_rgb(0x9a, 0xa4, 0xb8),
        "rs" | "js" | "ts" | "py" | "c" | "cpp" | "h" | "java" | "json" | "html" | "css" | "toml" | "xml" => {
            Color32::from_rgb(0xc0, 0x8b, 0xff)
        }
        _ => pal.dim,
    }
}

/// Pixels of the OpenRar logo (used for the window icon and the installers' icons).
pub fn logo_rgba(size: u32) -> Vec<u8> {
    let n = size as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    let ss = 4; // supersampling for smooth edges
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0f32; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let u = (x as f32 + (sx as f32 + 0.5) / ss as f32) / n;
                    let v = (y as f32 + (sy as f32 + 0.5) / ss as f32) / n;
                    let c = logo_sample(u, v);
                    for k in 0..4 {
                        acc[k] += c[k];
                    }
                }
            }
            let i = ((y * size + x) * 4) as usize;
            let cnt = (ss * ss) as f32;
            let a = acc[3] / cnt;
            for k in 0..3 {
                out[i + k] = if a > 0.0 { (acc[k] / cnt / a * 255.0).clamp(0.0, 255.0) as u8 } else { 0 };
            }
            out[i + 3] = (a * 255.0).clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn rounded_box(u: f32, v: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    let cx = u.clamp(x0 + r, x1 - r);
    let cy = v.clamp(y0 + r, y1 - r);
    (u - cx).powi(2) + (v - cy).powi(2) <= r * r && u >= x0 && u <= x1 && v >= y0 && v <= y1
}

/// Straight (unpremultiplied) RGBA with coverage in alpha, each 0..1.
fn logo_sample(u: f32, v: f32) -> [f32; 4] {
    if !rounded_box(u, v, 0.04, 0.04, 0.96, 0.96, 0.22) {
        return [0.0; 4];
    }
    // diagonal gradient violet → sky blue
    let t = ((u + v) / 2.0).clamp(0.0, 1.0);
    let a = [0x7c as f32, 0x5c as f32, 0xff as f32];
    let b = [0x2f as f32, 0xb4 as f32, 0xff as f32];
    let mut c = [0.0; 3];
    for k in 0..3 {
        c[k] = (a[k] + (b[k] - a[k]) * t) / 255.0;
    }
    // white archive box with a zipper
    let white = [1.0, 1.0, 1.0];
    let mut col = c;
    if rounded_box(u, v, 0.27, 0.22, 0.73, 0.80, 0.07) {
        col = white;
        // zipper teeth cut into the box
        let rows = 5;
        for i in 0..rows {
            let y = 0.28 + i as f32 * 0.065;
            let x = if i % 2 == 0 { 0.465 } else { 0.535 };
            if (u - x).abs() < 0.045 && (v - y).abs() < 0.018 {
                col = c;
            }
        }
        if rounded_box(u, v, 0.43, 0.6, 0.57, 0.72, 0.025) {
            col = c;
        }
    }
    [col[0], col[1], col[2], 1.0]
}
