//! DAKSLE 사양 부품 (버튼·꼬리표·안내 줄·진행 막대·입력칸·목록 선택 막대·로고)

// 라이브러리형 API: 화면에서 아직 쓰지 않는 기능(테스트·향후 확장용) 포함
#![allow(dead_code)]

use crate::theme::{self, BRAND, INK, Palette, R_CONTROL, R_SURFACE, T_BODY, T_CAPTION};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

#[derive(Clone, Copy, PartialEq)]
pub enum BtnKind {
    /// 노랑 바탕 + 먹색 굵은 글자 (화면당 1개)
    Primary,
    /// 카드색 바탕 + 회색 테두리
    Standard,
    /// 바탕 없음, 마우스 올리면 옅은 회색
    Subtle,
    /// 빨간 글자, 마우스 올리면 옅은 빨강
    Danger,
}

/// 아이콘(선택) + 글자 버튼. 높이 32px, 좌우 여백 12px, 모서리 4px
pub fn button(ui: &mut Ui, p: &Palette, kind: BtnKind, icon: Option<char>, label: &str, enabled: bool) -> Response {
    let icon_font = theme::icon_font(16.0);
    let font = if kind == BtnKind::Primary { theme::semibold(T_BODY) } else { theme::regular(T_BODY) };
    let label = if label.is_empty() && !crate::app::icons_available() { icon.map(theme::icon::fallback).unwrap_or("") } else { label };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE);
    let has_icon = icon.is_some() && crate::app::icons_available();
    let icon_w = if has_icon { 16.0 + if label.is_empty() { 0.0 } else { 8.0 } } else { 0.0 };
    let pad = if label.is_empty() { 8.0 } else { 12.0 };
    let size = vec2((pad * 2.0 + icon_w + galley.size().x).max(32.0), 32.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if enabled {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let pressed = enabled && resp.is_pointer_button_down_on();
        let (bg, fg, stroke) = match kind {
            BtnKind::Primary => {
                let bg = if !enabled {
                    p.surface_alt
                } else if hovered || pressed {
                    p.accent_hover
                } else {
                    BRAND
                };
                (bg, if enabled { INK } else { p.disabled }, Stroke::NONE)
            }
            BtnKind::Standard => (
                if hovered { p.hover } else if pressed { p.surface_alt } else { p.surface },
                if enabled { p.text } else { p.disabled },
                Stroke::new(1.0, p.border),
            ),
            BtnKind::Subtle => (
                if pressed { p.border } else if hovered { p.hover } else { Color32::TRANSPARENT },
                if enabled { p.text } else { p.disabled },
                Stroke::NONE,
            ),
            BtnKind::Danger => (
                if hovered || pressed { p.danger_soft } else { Color32::TRANSPARENT },
                if enabled { p.danger } else { p.disabled },
                Stroke::NONE,
            ),
        };
        let painter = ui.painter();
        painter.rect(rect, CornerRadius::same(R_CONTROL), bg, stroke, StrokeKind::Inside);
        let content_w = icon_w + galley.size().x;
        let mut x = rect.center().x - content_w / 2.0;
        if let (true, Some(ic)) = (has_icon, icon) {
            painter.text(pos2(x + 8.0, rect.center().y), Align2::CENTER_CENTER, ic, icon_font, fg);
            x += icon_w;
        }
        if !label.is_empty() {
            painter.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, label, font, fg);
        }
        if resp.has_focus() {
            painter.rect_stroke(rect.expand(1.0), CornerRadius::same(R_CONTROL), Stroke::new(2.0, p.focus), StrokeKind::Outside);
        }
    }
    resp
}

/// 도구막대용 토글 버튼 (켜짐: 옅은 회색 바탕 + 아래 노란 막대)
pub fn toggle_button(ui: &mut Ui, p: &Palette, icon: char, label: &str, on: bool) -> Response {
    let resp = button(ui, p, BtnKind::Subtle, Some(icon), label, true);
    if on {
        let r = resp.rect;
        ui.painter().rect_filled(r, CornerRadius::same(R_CONTROL), p.selected);
        let bar = Rect::from_center_size(pos2(r.center().x, r.bottom() - 1.5), vec2(16.0, 3.0));
        ui.painter().rect_filled(bar, CornerRadius::same(2), p.select_bar);
    }
    resp
}

pub fn separator_v(ui: &mut Ui, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 32.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range().shrink(6.0), Stroke::new(1.0, p.border));
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TagKind {
    Neutral,
    Progress,
    Danger,
    Success,
}

/// 꼬리표: 높이 20px, 12px 굵은 글자
pub fn tag(ui: &mut Ui, p: &Palette, kind: TagKind, text: &str) -> Response {
    let font = theme::semibold(T_CAPTION);
    let (bg, fg) = match kind {
        TagKind::Neutral => (p.surface_alt, p.muted),
        TagKind::Progress => (p.accent_soft, p.accent_ink),
        TagKind::Danger => (p.danger_soft, p.danger),
        TagKind::Success => (p.surface_alt, p.success),
    };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(R_CONTROL), bg);
    ui.painter().galley(pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0), galley, fg);
    resp
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum NoticeKind {
    Info,
    Success,
    Error,
}

/// 안내 줄: 옅은 바탕 + 왼쪽 3px 막대. 닫기 누르면 true
pub fn notice(ui: &mut Ui, p: &Palette, kind: NoticeKind, text: &str, closable: bool) -> bool {
    let (bg, bar, icon) = match kind {
        NoticeKind::Info => (p.accent_soft, p.select_bar, theme::icon::INFO),
        NoticeKind::Success => (p.surface, p.success, theme::icon::SUCCESS),
        NoticeKind::Error => (p.danger_soft, p.danger, theme::icon::ERROR),
    };
    let mut closed = false;
    let frame = egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(R_CONTROL))
        .stroke(if kind == NoticeKind::Success { Stroke::new(1.0, p.border) } else { Stroke::NONE })
        .inner_margin(egui::Margin { left: 16, right: 8, top: 8, bottom: 8 });
    let resp = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            if crate::app::icons_available() {
                let c = match kind {
                    NoticeKind::Info => p.accent_ink,
                    NoticeKind::Success => p.success,
                    NoticeKind::Error => p.danger,
                };
                ui.label(egui::RichText::new(icon.to_string()).font(theme::icon_font(16.0)).color(c));
            }
            ui.add(egui::Label::new(egui::RichText::new(text).color(p.text)).wrap());
            if closable {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if button(ui, p, BtnKind::Subtle, Some(theme::icon::CLOSE), "", true)
                        .on_hover_text("닫기")
                        .clicked()
                    {
                        closed = true;
                    }
                });
            }
        });
    });
    let r = resp.response.rect;
    ui.painter().rect_filled(
        Rect::from_min_size(r.min, vec2(3.0, r.height())),
        CornerRadius { nw: R_CONTROL, sw: R_CONTROL, ne: 0, se: 0 },
        bar,
    );
    closed
}

/// 진행 막대: 4px, 노란 채움
pub fn progress(ui: &mut Ui, p: &Palette, frac: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(2), p.border);
    let mut fill = rect;
    fill.set_width(rect.width() * frac.clamp(0.0, 1.0));
    ui.painter().rect_filled(fill, CornerRadius::same(2), BRAND);
}

/// 입력칸: 높이 32px, 모서리 4px, 아래 테두리 진하게, 입력 중 2px 포커스색
pub fn text_input(ui: &mut Ui, p: &Palette, text: &mut String, hint: &str, width: f32, multiline: bool) -> Response {
    let frame = egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(R_CONTROL))
        .inner_margin(egui::Margin { left: 12, right: 12, top: if multiline { 6 } else { 0 }, bottom: if multiline { 6 } else { 0 } });
    let inner = frame.show(ui, |ui| {
        ui.set_width(width - 24.0);
        let te = if multiline {
            egui::TextEdit::multiline(text).desired_rows(3)
        } else {
            egui::TextEdit::singleline(text)
        };
        let te = te.frame(egui::Frame::NONE).hint_text(egui::RichText::new(hint).color(p.muted)).desired_width(width - 24.0).font(theme::regular(T_BODY));
        if multiline {
            ui.add(te)
        } else {
            ui.add(te.min_size(vec2(width - 24.0, 30.0)).align(egui::Align2::LEFT_CENTER))
        }
    });
    let r = inner.response.rect;
    let focused = inner.inner.has_focus();
    let (w, c) = if focused { (2.0, p.focus) } else { (1.0, p.muted) };
    ui.painter().hline(r.x_range().shrink(1.0), r.bottom() - w / 2.0, Stroke::new(w, c));
    inner.inner
}

/// 목록 행 선택 표시: 무채색 옅은 바탕 + 왼쪽 3×16px 노란 막대
pub fn paint_selection(ui: &Ui, p: &Palette, rect: Rect, selected: bool, hovered: bool) {
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(R_CONTROL), p.selected);
        let bar = Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, 16.0));
        ui.painter().rect_filled(bar, CornerRadius::same(2), p.select_bar);
    } else if hovered {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(R_CONTROL),
            if p.dark { Color32::from_white_alpha(13) } else { Color32::from_black_alpha(8) },
        );
    }
}

/// 앱 로고: 먹색 둥근 사각 + 노란 문서 (플랫)
pub fn paint_logo(painter: &egui::Painter, rect: Rect) {
    let s = rect.width();
    painter.rect_filled(rect, CornerRadius::same((s * 0.22) as u8), INK);
    let doc = Rect::from_min_size(rect.min + vec2(s * 0.27, s * 0.18), vec2(s * 0.46, s * 0.64));
    let fold = s * 0.16;
    let pts = vec![
        doc.left_top(),
        pos2(doc.right() - fold, doc.top()),
        pos2(doc.right(), doc.top() + fold),
        doc.right_bottom(),
        doc.left_bottom(),
    ];
    painter.add(egui::Shape::convex_polygon(pts, BRAND, Stroke::NONE));
    // 글줄 (먹색)
    for i in 0..3 {
        let y = doc.top() + s * (0.30 + 0.11 * i as f32);
        let w = if i == 2 { 0.18 } else { 0.28 };
        painter.line_segment([pos2(doc.left() + s * 0.07, y), pos2(doc.left() + s * (0.07 + w), y)], Stroke::new((s * 0.05).max(1.0), INK));
    }
}

/// 창 아이콘 이미지 (64×64 RGBA)
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let ink = [0x1A, 0x1C, 0x20, 0xFF];
    let yel = [0xFF, 0xD6, 0x0A, 0xFF];
    let r = s * 0.22;
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // 둥근 사각
            let dx = (r - fx).max(fx - (s - r)).max(0.0);
            let dy = (r - fy).max(fy - (s - r)).max(0.0);
            if dx * dx + dy * dy > r * r {
                continue;
            }
            let mut c = ink;
            let (l, t, rr, b) = (s * 0.27, s * 0.18, s * 0.73, s * 0.82);
            let fold = s * 0.16;
            if fx >= l && fx <= rr && fy >= t && fy <= b && !(fx > rr - fold && fy < t + fold && (fx - (rr - fold)) > (fy - t)) {
                c = yel;
                for i in 0..3 {
                    let ly = t + s * (0.30 + 0.11 * i as f32);
                    let w = if i == 2 { 0.18 } else { 0.28 };
                    if (fy - ly).abs() < s * 0.028 && fx >= l + s * 0.07 && fx <= l + s * (0.07 + w) {
                        c = ink;
                    }
                }
            }
            let i = ((y * size + x) * 4) as usize;
            buf[i..i + 4].copy_from_slice(&c);
        }
    }
    buf
}

/// 카드(큰 판): 카드색 + 1px 테두리 + 모서리 8px + 안쪽 16px
pub fn card(p: &Palette) -> egui::Frame {
    egui::Frame::new().fill(p.surface).stroke(Stroke::new(1.0, p.border)).corner_radius(CornerRadius::same(R_SURFACE)).inner_margin(16)
}

pub fn caption(ui: &mut Ui, p: &Palette, text: &str) -> Response {
    ui.label(egui::RichText::new(text).font(theme::regular(T_CAPTION)).color(p.muted))
}

pub fn lead(ui: &mut Ui, p: &Palette, text: &str) -> Response {
    ui.label(egui::RichText::new(text).font(theme::semibold(theme::T_LEAD)).color(p.text))
}
