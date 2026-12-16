use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use std::f32::consts::PI;

pub fn draw_play(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.44;
    let offset_x = size * 0.06; // optical centering
    let pts = vec![
        Pos2::new(center.x - r * 0.75 + offset_x, center.y - r * 0.92),
        Pos2::new(center.x + r * 1.0 + offset_x, center.y),
        Pos2::new(center.x - r * 0.75 + offset_x, center.y + r * 0.92),
    ];
    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn draw_pause(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let bar_w = size * 0.22;
    let bar_h = size * 0.76;
    let gap = size * 0.16;
    let left = Rect::from_center_size(
        Pos2::new(center.x - gap * 0.5 - bar_w * 0.5, center.y),
        Vec2::new(bar_w, bar_h),
    );
    let right = Rect::from_center_size(
        Pos2::new(center.x + gap * 0.5 + bar_w * 0.5, center.y),
        Vec2::new(bar_w, bar_h),
    );
    let cr = CornerRadius::same((bar_w * 0.45).max(1.0) as u8);
    painter.rect_filled(left, cr, color);
    painter.rect_filled(right, cr, color);
}

pub fn draw_prev(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.36;
    let bar_w = size * 0.12;
    let bar = Rect::from_center_size(
        Pos2::new(center.x - r * 0.95, center.y),
        Vec2::new(bar_w, r * 1.65),
    );
    painter.rect_filled(bar, CornerRadius::same(1), color);

    let pts = vec![
        Pos2::new(center.x + r * 0.95, center.y - r * 0.82),
        Pos2::new(center.x - r * 0.62, center.y),
        Pos2::new(center.x + r * 0.95, center.y + r * 0.82),
    ];
    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn draw_next(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.36;
    let bar_w = size * 0.12;
    let bar = Rect::from_center_size(
        Pos2::new(center.x + r * 0.95, center.y),
        Vec2::new(bar_w, r * 1.65),
    );
    painter.rect_filled(bar, CornerRadius::same(1), color);

    let pts = vec![
        Pos2::new(center.x - r * 0.95, center.y - r * 0.82),
        Pos2::new(center.x + r * 0.62, center.y),
        Pos2::new(center.x - r * 0.95, center.y + r * 0.82),
    ];
    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn draw_shuffle(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let w = size * 0.44;
    let h = size * 0.28;
    let stroke = Stroke::new(1.75, color);

    // Top-left to bottom-right path
    let p1 = vec![
        Pos2::new(center.x - w, center.y - h),
        Pos2::new(center.x - w * 0.32, center.y - h),
        Pos2::new(center.x + w * 0.32, center.y + h),
        Pos2::new(center.x + w, center.y + h),
    ];
    // Bottom-left to top-right path
    let p2 = vec![
        Pos2::new(center.x - w, center.y + h),
        Pos2::new(center.x - w * 0.32, center.y + h),
        Pos2::new(center.x + w * 0.32, center.y - h),
        Pos2::new(center.x + w, center.y - h),
    ];
    painter.add(Shape::line(p1, stroke));
    painter.add(Shape::line(p2, stroke));

    // Tiny crisp arrowheads on the right
    let aw = size * 0.14;
    for dy in [-h, h] {
        let tip = Pos2::new(center.x + w + 1.0, center.y + dy);
        painter.line_segment(
            [Pos2::new(tip.x - aw, tip.y - aw * 0.85), tip],
            stroke,
        );
        painter.line_segment(
            [Pos2::new(tip.x - aw, tip.y + aw * 0.85), tip],
            stroke,
        );
    }
}

pub fn draw_repeat(painter: &Painter, center: Pos2, size: f32, color: Color32, repeat_one: bool) {
    let w = size * 0.42;
    let h = size * 0.26;
    let stroke = Stroke::new(1.75, color);

    // Top bar going right -> down-right
    painter.add(Shape::line(
        vec![
            Pos2::new(center.x - w, center.y),
            Pos2::new(center.x - w, center.y - h),
            Pos2::new(center.x + w, center.y - h),
        ],
        stroke,
    ));
    // Top-right arrowhead
    let aw = size * 0.13;
    let tip_top = Pos2::new(center.x + w + 1.0, center.y - h);
    painter.line_segment(
        [Pos2::new(tip_top.x - aw, tip_top.y - aw * 0.85), tip_top],
        stroke,
    );
    painter.line_segment(
        [Pos2::new(tip_top.x - aw, tip_top.y + aw * 0.85), tip_top],
        stroke,
    );

    // Bottom bar going left
    painter.add(Shape::line(
        vec![
            Pos2::new(center.x + w, center.y),
            Pos2::new(center.x + w, center.y + h),
            Pos2::new(center.x - w, center.y + h),
        ],
        stroke,
    ));
    // Bottom-left arrowhead
    let tip_bot = Pos2::new(center.x - w - 1.0, center.y + h);
    painter.line_segment(
        [Pos2::new(tip_bot.x + aw, tip_bot.y - aw * 0.85), tip_bot],
        stroke,
    );
    painter.line_segment(
        [Pos2::new(tip_bot.x + aw, tip_bot.y + aw * 0.85), tip_bot],
        stroke,
    );

    if repeat_one {
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            "1",
            egui::FontId::proportional(size * 0.42),
            color,
        );
    }
}

pub fn draw_volume(painter: &Painter, center: Pos2, size: f32, level: f32, muted: bool, color: Color32) {
    let s = size * 0.42;
    let left = center.x - s;
    // Speaker body polygon
    let pts = vec![
        Pos2::new(left, center.y - s * 0.36),
        Pos2::new(left + s * 0.45, center.y - s * 0.36),
        Pos2::new(left + s * 0.95, center.y - s * 0.82),
        Pos2::new(left + s * 0.95, center.y + s * 0.82),
        Pos2::new(left + s * 0.45, center.y + s * 0.36),
        Pos2::new(left, center.y + s * 0.36),
    ];
    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));

    let stroke = Stroke::new(1.6, color);
    if muted || level <= 0.01 {
        let x0 = center.x + s * 0.25;
        let x1 = center.x + s * 0.95;
        let y0 = center.y - s * 0.36;
        let y1 = center.y + s * 0.36;
        painter.line_segment([Pos2::new(x0, y0), Pos2::new(x1, y1)], stroke);
        painter.line_segment([Pos2::new(x0, y1), Pos2::new(x1, y0)], stroke);
    } else {
        let arc_origin = Pos2::new(left + s * 0.9, center.y);
        let waves = if level > 0.55 { 2 } else { 1 };
        for w_idx in 0..waves {
            let rad = s * (0.45 + w_idx as f32 * 0.38);
            let mut pts = Vec::with_capacity(9);
            for step in 0..=8 {
                let a = -PI * 0.34 + (step as f32 / 8.0) * (PI * 0.68);
                pts.push(Pos2::new(
                    arc_origin.x + a.cos() * rad,
                    arc_origin.y + a.sin() * rad,
                ));
            }
            painter.add(Shape::line(pts, stroke));
        }
    }
}

pub fn draw_search(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.30;
    let c = Pos2::new(center.x - size * 0.08, center.y - size * 0.08);
    let stroke = Stroke::new(1.6, color);
    painter.circle_stroke(c, r, stroke);
    painter.line_segment(
        [
            Pos2::new(c.x + r * 0.72, c.y + r * 0.72),
            Pos2::new(center.x + size * 0.38, center.y + size * 0.38),
        ],
        stroke,
    );
}

pub fn draw_refresh(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.36;
    let stroke = Stroke::new(1.55, color);
    // Clean 275-degree arc ending at top-right (-35 deg)
    let start_a = 0.25 * PI;
    let end_a = 1.78 * PI;
    let steps = 20;
    let mut pts = Vec::with_capacity(steps + 1);
    for step in 0..=steps {
        let a = start_a + (step as f32 / steps as f32) * (end_a - start_a);
        pts.push(Pos2::new(center.x + a.cos() * r, center.y + a.sin() * r));
    }
    painter.add(Shape::line(pts, stroke));

    // Compact tangential triangle arrowhead right at the end of the arc
    let tip = Pos2::new(center.x + end_a.cos() * r, center.y + end_a.sin() * r);
    let tx = -end_a.sin(); // unit tangent in clockwise direction
    let ty = end_a.cos();
    let nx = end_a.cos(); // outward normal
    let ny = end_a.sin();
    let ah = size * 0.24;
    let aw = size * 0.16;
    let arrow = vec![
        Pos2::new(tip.x + tx * (ah * 0.55), tip.y + ty * (ah * 0.55)),
        Pos2::new(tip.x - tx * (ah * 0.55) + nx * aw, tip.y - ty * (ah * 0.55) + ny * aw),
        Pos2::new(tip.x - tx * (ah * 0.55) - nx * aw, tip.y - ty * (ah * 0.55) - ny * aw),
    ];
    painter.add(Shape::convex_polygon(arrow, color, Stroke::NONE));
}

pub fn draw_focus_toggle(painter: &Painter, center: Pos2, size: f32, focused: bool, color: Color32) {
    let r = size * 0.34;
    let stroke = Stroke::new(1.6, color);
    if !focused {
        // Expand corners
        let c1 = Pos2::new(center.x - r, center.y - r);
        let c2 = Pos2::new(center.x + r, center.y + r);
        let arm = r * 0.65;
        painter.add(Shape::line(
            vec![Pos2::new(c1.x, c1.y + arm), c1, Pos2::new(c1.x + arm, c1.y)],
            stroke,
        ));
        painter.add(Shape::line(
            vec![Pos2::new(c2.x, c2.y - arm), c2, Pos2::new(c2.x - arm, c2.y)],
            stroke,
        ));
    } else {
        // Sidebar icon
        let rect = Rect::from_center_size(center, Vec2::splat(r * 2.0));
        painter.rect_stroke(rect, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
        let split_x = rect.left() + rect.width() * 0.36;
        painter.line_segment(
            [Pos2::new(split_x, rect.top()), Pos2::new(split_x, rect.bottom())],
            stroke,
        );
    }
}

pub fn draw_music_note(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.14;
    let head = Pos2::new(center.x - size * 0.1, center.y + size * 0.22);
    painter.circle_filled(head, r, color);
    let stem_x = head.x + r * 0.85;
    let top_y = center.y - size * 0.26;
    let stroke = Stroke::new((size * 0.08).max(1.5), color);
    painter.line_segment([Pos2::new(stem_x, head.y), Pos2::new(stem_x, top_y)], stroke);
    painter.line_segment(
        [
            Pos2::new(stem_x, top_y),
            Pos2::new(stem_x + size * 0.22, top_y + size * 0.10),
        ],
        stroke,
    );
}

pub fn draw_equalizer(painter: &Painter, center: Pos2, size: f32, time: f64, energy: f32, playing: bool, color: Color32) {
    let bar_w = (size * 0.19).max(2.5);
    let gap = bar_w * 0.7;
    let max_h = size * 0.85;
    let t = time as f32;

    for i in 0..3 {
        let phase = i as f32 * 2.1;
        let h_frac = if playing {
            let wave = (t * (5.2 + i as f32 * 1.4) + phase).sin() * 0.5 + 0.5;
            (0.24 + wave * (0.42 + energy * 0.34)).clamp(0.2, 1.0)
        } else {
            0.22
        };
        let h = max_h * h_frac;
        let x = center.x + (i as f32 - 1.0) * (bar_w + gap);
        let rect = Rect::from_min_max(
            Pos2::new(x - bar_w * 0.5, center.y + max_h * 0.5 - h),
            Pos2::new(x + bar_w * 0.5, center.y + max_h * 0.5),
        );
        painter.rect_filled(rect, CornerRadius::same(2), color);
    }
}

pub fn draw_heart(painter: &Painter, center: Pos2, size: f32, filled: bool, color: Color32) {
    let r = size * 0.245;
    let lobe_y = center.y - size * 0.11;
    let lobe_dx = size * 0.195;
    let bot_y = center.y + size * 0.42;

    if filled {
        painter.circle_filled(Pos2::new(center.x - lobe_dx, lobe_y), r, color);
        painter.circle_filled(Pos2::new(center.x + lobe_dx, lobe_y), r, color);
        let tri = vec![
            Pos2::new(center.x - lobe_dx - r * 0.86, lobe_y + r * 0.34),
            Pos2::new(center.x + lobe_dx + r * 0.86, lobe_y + r * 0.34),
            Pos2::new(center.x, bot_y),
        ];
        painter.add(Shape::convex_polygon(tri, color, Stroke::NONE));
    } else {
        // Draw left & right halves as separate smooth strokes so the top cleft & bottom tip NEVER produce miter spikes
        let stroke = Stroke::new(1.45, color);
        let mut left = Vec::with_capacity(18);
        // Top cleft -> left lobe arc -> bottom tip
        left.push(Pos2::new(center.x, lobe_y + r * 0.18));
        for i in 0..=12 {
            let a = -0.15 * PI - (i as f32 / 12.0) * (1.05 * PI);
            left.push(Pos2::new(
                center.x - lobe_dx + a.cos() * r,
                lobe_y + a.sin() * r,
            ));
        }
        left.push(Pos2::new(center.x, bot_y));

        let mut right = Vec::with_capacity(18);
        right.push(Pos2::new(center.x, lobe_y + r * 0.18));
        for i in 0..=12 {
            let a = 1.15 * PI + (i as f32 / 12.0) * (1.05 * PI);
            right.push(Pos2::new(
                center.x + lobe_dx + a.cos() * r,
                lobe_y + a.sin() * r,
            ));
        }
        right.push(Pos2::new(center.x, bot_y));

        painter.add(Shape::line(left, stroke));
        painter.add(Shape::line(right, stroke));
        // Tiny dot at bottom tip to cap cleanly
        painter.circle_filled(Pos2::new(center.x, bot_y), 0.75, color);
    }
}

pub fn draw_eq_sliders(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let h = size * 0.44;
    let spacing = size * 0.32;
    let stroke = Stroke::new(1.55, color);
    let knob_y = [-0.28, 0.22, -0.10];

    for (i, ky) in knob_y.iter().enumerate() {
        let x = center.x + (i as f32 - 1.0) * spacing;
        painter.line_segment(
            [Pos2::new(x, center.y - h), Pos2::new(x, center.y + h)],
            stroke,
        );
        painter.circle_filled(Pos2::new(x, center.y + h * ky), size * 0.13, color);
    }
}

pub fn draw_folder_plus(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let w = size * 0.46;
    let h = size * 0.36;
    let stroke = Stroke::new(1.55, color);
    let pts = vec![
        Pos2::new(center.x - w, center.y - h),
        Pos2::new(center.x - w * 0.15, center.y - h),
        Pos2::new(center.x + w * 0.05, center.y - h * 0.55),
        Pos2::new(center.x + w, center.y - h * 0.55),
        Pos2::new(center.x + w, center.y + h),
        Pos2::new(center.x - w, center.y + h),
    ];
    painter.add(Shape::closed_line(pts, stroke));

    // Tiny centered '+' inside folder
    let pr = size * 0.14;
    let pc = Pos2::new(center.x, center.y + h * 0.18);
    painter.line_segment([Pos2::new(pc.x - pr, pc.y), Pos2::new(pc.x + pr, pc.y)], stroke);
    painter.line_segment([Pos2::new(pc.x, pc.y - pr), Pos2::new(pc.x, pc.y + pr)], stroke);
}

pub fn draw_dots(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = (size * 0.10).max(1.5);
    let dx = size * 0.30;
    for i in -1..=1 {
        painter.circle_filled(Pos2::new(center.x + i as f32 * dx, center.y), r, color);
    }
}

pub fn draw_close(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.30;
    let stroke = Stroke::new(1.7, color);
    painter.line_segment(
        [Pos2::new(center.x - r, center.y - r), Pos2::new(center.x + r, center.y + r)],
        stroke,
    );
    painter.line_segment(
        [Pos2::new(center.x + r, center.y - r), Pos2::new(center.x - r, center.y + r)],
        stroke,
    );
}

pub fn draw_sun(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.23;
    let stroke = Stroke::new(1.5, color);
    painter.circle_stroke(center, r, stroke);
    let r_in = size * 0.34;
    let r_out = size * 0.48;
    for i in 0..8 {
        let a = (i as f32) * (PI * 0.25);
        let p0 = Pos2::new(center.x + a.cos() * r_in, center.y + a.sin() * r_in);
        let p1 = Pos2::new(center.x + a.cos() * r_out, center.y + a.sin() * r_out);
        painter.line_segment([p0, p1], stroke);
    }
}

pub fn draw_moon(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.38;
    let stroke = Stroke::new(1.6, color);
    // Clean crescent arc
    let mut pts = Vec::with_capacity(20);
    for i in 0..=18 {
        let t = i as f32 / 18.0;
        let a = -PI * 0.35 + t * PI * 1.45;
        pts.push(Pos2::new(center.x + a.cos() * r, center.y + a.sin() * r));
    }
    let inner_c = Pos2::new(center.x + r * 0.42, center.y - r * 0.28);
    let r2 = r * 0.78;
    for i in (0..=10).rev() {
        let t = i as f32 / 10.0;
        let a = PI * 0.12 + t * PI * 0.92;
        pts.push(Pos2::new(inner_c.x + a.cos() * r2, inner_c.y + a.sin() * r2));
    }
    painter.add(Shape::closed_line(pts, stroke));
}

pub fn draw_chevron_left(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.32;
    let stroke = Stroke::new(2.0, color);
    let pts = vec![
        Pos2::new(center.x + r * 0.55, center.y - r),
        Pos2::new(center.x - r * 0.55, center.y),
        Pos2::new(center.x + r * 0.55, center.y + r),
    ];
    painter.add(Shape::line(pts, stroke));
}
