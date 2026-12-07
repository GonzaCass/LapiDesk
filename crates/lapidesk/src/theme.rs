use egui::{
    Align2, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Margin, Rect,
    Response, Rounding, Sense, Stroke, TextEdit, Ui, Vec2,
};

// --- Calm Native Neutral Palette (TailRemote / macOS Dark / Fluent inspired — zero neon/AI glow) ---
pub const BG_CANVAS: Color32 = Color32::from_rgb(20, 20, 22);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(24, 24, 27);
pub const BG_SURFACE: Color32 = Color32::from_rgb(29, 29, 33);
pub const BG_INSET: Color32 = Color32::from_rgb(17, 17, 19);

/// Ultra-subtle translucent hairline (never a heavy artificial outline)
pub const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 16);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 242, 245);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(152, 152, 160);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(106, 106, 114);

pub const ACCENT: Color32 = Color32::from_rgb(47, 124, 246);
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(242, 242, 245); // clean crisp white for IDs

pub const SUCCESS: Color32 = Color32::from_rgb(48, 209, 88);
pub const WARNING: Color32 = Color32::from_rgb(255, 184, 56);
pub const DANGER: Color32 = Color32::from_rgb(255, 89, 94);
pub const DANGER_BG: Color32 = Color32::from_rgb(214, 48, 56);

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)).round() as u8
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        lerp_u8(a.r(), b.r(), t),
        lerp_u8(a.g(), b.g(), t),
        lerp_u8(a.b(), b.b(), t),
        lerp_u8(a.a(), b.a(), t),
    )
}

/// Installs native Windows Segoe UI + Cascadia Mono / Consolas fonts and calm dark visuals.
pub fn setup_fonts_and_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe_ui".to_owned(), FontData::from_owned(bytes));
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
            fam.insert(0, "segoe_ui".to_owned());
        }
    }

    let mono_bytes = std::fs::read(r"C:\Windows\Fonts\CascadiaMono.ttf")
        .or_else(|_| std::fs::read(r"C:\Windows\Fonts\consola.ttf"));
    if let Ok(bytes) = mono_bytes {
        fonts
            .font_data
            .insert("win_mono".to_owned(), FontData::from_owned(bytes));
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Monospace) {
            fam.insert(0, "win_mono".to_owned());
        }
    }

    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.window_margin = Margin::same(0.0);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CANVAS;
    visuals.window_fill = BG_SURFACE;
    visuals.extreme_bg_color = BG_INSET;
    visuals.faint_bg_color = Color32::from_rgb(38, 38, 43);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(47, 124, 246, 75);
    visuals.selection.stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    style.visuals = visuals;
    ctx.set_style(style);
}

#[derive(Clone, Copy)]
pub enum BtnVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Native borderless button with smooth 60 FPS animated hover/press transitions.
pub fn button(
    ui: &mut Ui,
    width: Option<f32>,
    height: f32,
    label: &str,
    variant: BtnVariant,
) -> Response {
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), TEXT_PRIMARY);
    let w = width.unwrap_or_else(|| (galley.size().x + 24.0).max(56.0));

    let (rect, response) = ui.allocate_exact_size(Vec2::new(w, height), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    // Smooth animated hover & press factors
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(response.id.with("hov"), response.hovered(), 0.12);
    let press_t = ui.ctx().animate_bool_with_time(
        response.id.with("prs"),
        response.is_pointer_button_down_on(),
        0.08,
    );

    let (bg, text_col) = match variant {
        BtnVariant::Primary => {
            // Crisp monochrome light primary CTA (Linear / macOS style — zero heavy outline)
            let base = Color32::from_rgb(240, 240, 244);
            let hov = Color32::from_rgb(255, 255, 255);
            let prs = Color32::from_rgb(212, 212, 218);
            let c = lerp_color(lerp_color(base, hov, hover_t), prs, press_t);
            (c, Color32::from_rgb(18, 18, 20))
        }
        BtnVariant::Secondary => {
            // Soft translucent zinc fill — NO harsh outline
            let base = Color32::from_rgb(42, 42, 47);
            let hov = Color32::from_rgb(54, 54, 60);
            let prs = Color32::from_rgb(64, 64, 71);
            let c = lerp_color(lerp_color(base, hov, hover_t), prs, press_t);
            (c, TEXT_PRIMARY)
        }
        BtnVariant::Ghost => {
            let base = Color32::from_rgba_unmultiplied(255, 255, 255, 0);
            let hov = Color32::from_rgba_unmultiplied(255, 255, 255, 16);
            let prs = Color32::from_rgba_unmultiplied(255, 255, 255, 26);
            let c = lerp_color(lerp_color(base, hov, hover_t), prs, press_t);
            let tc = lerp_color(TEXT_SECONDARY, TEXT_PRIMARY, hover_t);
            (c, tc)
        }
        BtnVariant::Danger => {
            let base = DANGER_BG;
            let hov = Color32::from_rgb(232, 62, 70);
            let prs = Color32::from_rgb(180, 36, 44);
            let c = lerp_color(lerp_color(base, hov, hover_t), prs, press_t);
            (c, Color32::WHITE)
        }
    };

    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(7.0), bg);
    p.text(rect.center(), Align2::CENTER_CENTER, label, font, text_col);

    response
}

/// Clean inset text input with smooth animated focus highlight and true vertical centering.
pub fn text_input(
    ui: &mut Ui,
    width: f32,
    height: f32,
    value: &mut String,
    hint: &str,
    password: bool,
    mono: bool,
    font_size: f32,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());

    let pad_x = 11.0;
    let text_h = font_size + 5.0;
    let inner_y = rect.center().y - text_h * 0.5;
    let inner_rect = Rect::from_min_size(
        egui::pos2(rect.left() + pad_x, inner_y),
        Vec2::new((rect.width() - pad_x * 2.0).max(10.0), text_h),
    );

    ui.painter()
        .rect_filled(rect, Rounding::same(7.0), BG_INSET);

    let font = if mono {
        FontId::monospace(font_size)
    } else {
        FontId::proportional(font_size)
    };

    let mut child_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let resp = child_ui.add_sized(
        inner_rect.size(),
        TextEdit::singleline(value)
            .frame(false)
            .password(password)
            .font(font)
            .text_color(TEXT_PRIMARY)
            .hint_text(egui::RichText::new(hint).color(TEXT_MUTED)),
    );

    // Smooth animated focus ring (invisible when unfocused, subtle calm ring on focus)
    let focus_t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("foc"), resp.has_focus(), 0.14);
    let border_col = lerp_color(
        Color32::from_rgba_unmultiplied(255, 255, 255, 14),
        Color32::from_rgba_unmultiplied(255, 255, 255, 95),
        focus_t,
    );
    ui.painter().rect_stroke(
        rect,
        Rounding::same(7.0),
        Stroke::new(1.0_f32 + focus_t * 0.5, border_col),
    );

    resp
}

/// Minimal native status dot + label (no heavy pill border).
pub fn status_pill(ui: &mut Ui, label: &str, color: Color32) {
    let font = FontId::proportional(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), color);
    let h = 22.0;
    let w = 8.0 + 7.0 + 6.0 + galley.size().x + 8.0;

    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let bg = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 22);

    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(11.0), bg);
    p.circle_filled(egui::pos2(rect.left() + 11.0, rect.center().y), 3.2, color);
    p.text(
        egui::pos2(rect.left() + 20.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        color,
    );
}

/// Animated segmented control with a smoothly gliding active pill (TailRemote / macOS style).
pub fn segmented_control(
    ui: &mut Ui,
    options: &[&str],
    selected: usize,
    height: f32,
) -> Option<usize> {
    let mut clicked = None;
    let font = FontId::proportional(12.0);
    let mut widths = Vec::with_capacity(options.len());
    for opt in options {
        let g = ui
            .painter()
            .layout_no_wrap((*opt).to_string(), font.clone(), TEXT_PRIMARY);
        widths.push(g.size().x + 20.0);
    }
    let total_w: f32 = widths.iter().sum::<f32>() + 6.0;
    let (outer, _) = ui.allocate_exact_size(Vec2::new(total_w, height), Sense::hover());

    // Calm dark track, NO border
    ui.painter()
        .rect_filled(outer, Rounding::same(8.0), BG_INSET);

    // Compute target pill X and width for the selected index
    let mut target_x = 3.0_f32;
    let mut target_w = widths.first().copied().unwrap_or(40.0);
    for (i, &w) in widths.iter().enumerate() {
        if i == selected {
            target_w = w;
            break;
        }
        target_x += w;
    }

    let anim_id = ui.id().with(("seg_anim", options.len(), options.first().copied().unwrap_or("")));
    let anim_x = ui
        .ctx()
        .animate_value_with_time(anim_id.with("x"), target_x, 0.18);
    let anim_w = ui
        .ctx()
        .animate_value_with_time(anim_id.with("w"), target_w, 0.18);

    // Draw smoothly gliding active pill
    let pill_rect = Rect::from_min_size(
        egui::pos2(outer.left() + anim_x, outer.top() + 3.0),
        Vec2::new(anim_w, height - 6.0),
    );
    ui.painter().rect_filled(
        pill_rect,
        Rounding::same(6.0),
        Color32::from_rgb(46, 46, 52),
    );

    // Draw labels and hit areas
    let mut x = outer.left() + 3.0;
    for (i, (opt, w)) in options.iter().zip(widths.iter()).enumerate() {
        let item_rect = Rect::from_min_size(
            egui::pos2(x, outer.top() + 3.0),
            Vec2::new(*w, height - 6.0),
        );
        let resp = ui.interact(item_rect, anim_id.with(("item", i)), Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let is_sel = i == selected;
        let col = if is_sel {
            TEXT_PRIMARY
        } else if resp.hovered() {
            Color32::from_rgb(205, 205, 212)
        } else {
            TEXT_SECONDARY
        };
        ui.painter().text(
            item_rect.center(),
            Align2::CENTER_CENTER,
            *opt,
            font.clone(),
            col,
        );
        if resp.clicked() {
            clicked = Some(i);
        }
        x += *w;
    }

    clicked
}

/// Smoothly animated native toggle switch (gliding knob + smooth color transition).
pub fn toggle_row(ui: &mut Ui, label: &str, value: &mut bool) -> bool {
    let w = ui.available_width();
    let h = 32.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let changed = resp.clicked();
    if changed {
        *value = !*value;
    }

    let t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("tog"), *value, 0.16);

    let p = ui.painter();
    p.text(
        egui::pos2(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        TEXT_PRIMARY,
    );

    let sw_w = 38.0;
    let sw_h = 22.0;
    let sw_rect = Rect::from_center_size(
        egui::pos2(rect.right() - sw_w * 0.5, rect.center().y),
        Vec2::new(sw_w, sw_h),
    );
    let track_col = lerp_color(Color32::from_rgb(56, 56, 62), SUCCESS, t);
    p.rect_filled(sw_rect, Rounding::same(11.0), track_col);

    let knob_x = (sw_rect.left() + 11.0) + t * (sw_w - 22.0);
    p.circle_filled(egui::pos2(knob_x, sw_rect.center().y), 8.2, Color32::WHITE);

    changed
}
