//! DAKSLE 디자인 사양서 v1.0 테마 (Fluent 2 뼈대 + DAKSLE 노랑 포인트)
//! - 노랑(#FFD60A)은 주 버튼·선택 막대·진행 막대·찾기 결과에만. 밝은 화면에서 노란 글자 금지
//! - 모서리 4px(작은 부품)/8px(카드·메뉴·대화상자), 간격 4의 배수, 글자 28/20/18/14/12
//! - 글꼴: Segoe UI Variable → Segoe UI → 맑은 고딕, 아이콘: Segoe Fluent Icons

// 라이브러리형 API: 화면에서 아직 쓰지 않는 기능(테스트·향후 확장용) 포함
#![allow(dead_code)]

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Visuals,
};
use std::sync::Arc;

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// 브랜드 색 (공통)
pub const BRAND: Color32 = hex(0xFFD60A);
pub const INK: Color32 = hex(0x1A1C20);
pub const CLOSE_RED: Color32 = hex(0xC42B1C);
/// 찾기 결과(옅은 노랑) — 문서 위 강조용
pub const FIND_SOFT: Color32 = hex(0xFFF0A0);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub surface: Color32,
    pub surface_alt: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent_hover: Color32,
    pub accent_soft: Color32,
    pub accent_ink: Color32,
    pub focus: Color32,
    pub select_bar: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
    /// 선택 행 바탕 (무채색 5%/8%)
    pub selected: Color32,
    pub danger_soft: Color32,
    pub disabled: Color32,
}

impl Palette {
    pub fn light() -> Self {
        Self {
            dark: false,
            bg: hex(0xF6F6F3),
            surface: hex(0xFFFFFF),
            surface_alt: hex(0xF2F2EE),
            hover: hex(0xEAEAE4),
            border: hex(0xDCDCD4),
            text: hex(0x1A1C20),
            muted: hex(0x6A6D74),
            accent_hover: hex(0xF2C700),
            accent_soft: hex(0xFFF3BF),
            accent_ink: hex(0x735700),
            focus: hex(0xB08600),
            select_bar: hex(0xF2B200),
            danger: hex(0xC4322B),
            success: hex(0x178347),
            warning: hex(0xA15C00),
            selected: Color32::from_rgba_unmultiplied(0, 0, 0, 13),
            danger_soft: hex(0xFDECEA),
            disabled: hex(0xA6A8AD),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            bg: hex(0x121316),
            surface: hex(0x1A1C20),
            surface_alt: hex(0x222429),
            hover: hex(0x2C2F35),
            border: hex(0x383B42),
            text: hex(0xF4F4F1),
            muted: hex(0xA0A3AA),
            accent_hover: hex(0xFFE14D),
            accent_soft: hex(0x37300F),
            accent_ink: hex(0xFFD60A),
            focus: hex(0xFFD60A),
            select_bar: hex(0xFFD60A),
            danger: hex(0xFF7B72),
            success: hex(0x4CCB7F),
            warning: hex(0xF6B94A),
            selected: Color32::from_rgba_unmultiplied(255, 255, 255, 20),
            danger_soft: hex(0x3A1F1E),
            disabled: hex(0x5E6168),
        }
    }
}

pub const R_CONTROL: u8 = 4;
pub const R_SURFACE: u8 = 8;

/// 글자 단계
pub const T_TITLE: f32 = 28.0;
pub const T_SUBTITLE: f32 = 20.0;
pub const T_LEAD: f32 = 18.0;
pub const T_BODY: f32 = 14.0;
pub const T_CAPTION: f32 = 12.0;

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn apply(ctx: &egui::Context, p: &Palette) {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.faint_bg_color = p.surface_alt;
    v.extreme_bg_color = p.surface;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(R_SURFACE);
    v.menu_corner_radius = CornerRadius::same(R_SURFACE);
    v.window_shadow = Shadow { offset: [0, 8], blur: 32, spread: 0, color: Color32::from_black_alpha(if p.dark { 120 } else { 40 }) };
    v.popup_shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if p.dark { 100 } else { 30 }) };
    v.hyperlink_color = p.accent_ink;
    // 텍스트 선택: 옅은 노랑 바탕 (글자색은 본문색 유지)
    v.selection.bg_fill = if p.dark { hex(0x5A4A0A) } else { hex(0xFFE57A) };
    v.selection.stroke = Stroke::new(2.0, p.focus);
    v.override_text_color = Some(p.text);
    v.text_cursor.stroke = Stroke::new(2.0, p.text);

    let r = CornerRadius::same(R_CONTROL);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = r;

    // 보통 버튼: 카드색 바탕 + 회색 테두리, 마우스 올리면 무채색으로 살짝 어둡게
    w.inactive.bg_fill = p.surface;
    w.inactive.weak_bg_fill = p.surface;
    w.inactive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r;
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = p.hover;
    w.hovered.weak_bg_fill = p.hover;
    w.hovered.bg_stroke = Stroke::new(1.0, p.border);
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.surface_alt;
    w.active.weak_bg_fill = p.surface_alt;
    w.active.bg_stroke = Stroke::new(2.0, p.focus);
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open = w.hovered;
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 4.0);
        s.spacing.interact_size = egui::vec2(32.0, 32.0);
        s.spacing.window_margin = Margin::same(24);
        s.spacing.menu_margin = Margin::same(4);
        s.spacing.slider_rail_height = 4.0;
        s.spacing.scroll.bar_width = 7.0;
        s.spacing.scroll.floating = true;
        s.text_styles = [
            (TextStyle::Small, regular(T_CAPTION)),
            (TextStyle::Body, regular(T_BODY)),
            (TextStyle::Button, regular(T_BODY)),
            (TextStyle::Monospace, FontId::new(T_BODY, FontFamily::Monospace)),
            (TextStyle::Heading, semibold(T_SUBTITLE)),
        ]
        .into();
    });
}

/// 시스템 글꼴 로드. 아이콘 글꼴 로드 성공 여부 반환
pub fn install_fonts(ctx: &egui::Context) -> bool {
    let mut fonts = FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let f = |name: &str| format!("{windir}\\Fonts\\{name}");
    let load = |paths: &[String]| paths.iter().find_map(|p| std::fs::read(p).ok());

    let mut regular_fonts: Vec<String> = Vec::new();
    let mut semibold_fonts: Vec<String> = Vec::new();

    // 사양: Segoe UI Variable → Segoe UI → (Pretendard) → 맑은 고딕
    // Segoe UI Variable(SegUIVar.ttf)은 가변 글꼴이라 기본 굵기만 쓰임 (추정: egui 가변축 미지원)
    if let Some(d) = load(&[f("segoeui.ttf"), f("SegUIVar.ttf")]) {
        fonts.font_data.insert("segoe".into(), Arc::new(FontData::from_owned(d)));
        regular_fonts.push("segoe".into());
    }
    if let Some(d) = load(&[f("seguisb.ttf"), f("segoeuib.ttf")]) {
        fonts.font_data.insert("segoe_sb".into(), Arc::new(FontData::from_owned(d)));
        semibold_fonts.push("segoe_sb".into());
    }
    if let Some(d) = load(&[f("malgun.ttf"), "/tmp/fonts/ng.ttf".into()]) {
        fonts.font_data.insert("malgun".into(), Arc::new(FontData::from_owned(d)));
        regular_fonts.push("malgun".into());
    }
    if let Some(d) = load(&[f("malgunbd.ttf")]) {
        fonts.font_data.insert("malgun_bd".into(), Arc::new(FontData::from_owned(d)));
        semibold_fonts.push("malgun_bd".into());
    } else if regular_fonts.iter().any(|n| n == "malgun") {
        semibold_fonts.push("malgun".into());
    }
    if let Some(d) = load(&[f("CascadiaMono.ttf"), f("consola.ttf")]) {
        fonts.font_data.insert("mono".into(), Arc::new(FontData::from_owned(d)));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "mono".into());
    }

    let icons = if let Some(d) = load(&[f("SegoeIcons.ttf"), f("segmdl2.ttf")]) {
        fonts.font_data.insert("icons".into(), Arc::new(FontData::from_owned(d)));
        fonts.families.insert(FontFamily::Name("icons".into()), vec!["icons".into()]);
        true
    } else {
        fonts.families.insert(FontFamily::Name("icons".into()), fonts.families[&FontFamily::Proportional].clone());
        false
    };

    let prop = fonts.families.entry(FontFamily::Proportional).or_default();
    for (i, n) in regular_fonts.iter().enumerate() {
        prop.insert(i, n.clone());
    }
    let mut sb = semibold_fonts.clone();
    sb.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts.families.insert(FontFamily::Name("semibold".into()), sb);
    // 한글이 고정폭 글꼴에 없으면 맑은 고딕으로
    let prop_list = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.entry(FontFamily::Monospace).or_default().extend(prop_list);

    ctx.set_fonts(fonts);
    icons
}

/// Segoe Fluent Icons 코드포인트
pub mod icon {
    pub const OPEN: char = '\u{E8E5}';
    pub const SAVE: char = '\u{E74E}';
    pub const SAVE_AS: char = '\u{E792}';
    pub const UNDO: char = '\u{E7A7}';
    pub const REDO: char = '\u{E7A6}';
    pub const ROTATE_LEFT: char = '\u{E80C}';
    pub const ROTATE_RIGHT: char = '\u{E80D}';
    pub const DELETE: char = '\u{E74D}';
    pub const UP: char = '\u{E74A}';
    pub const DOWN: char = '\u{E74B}';
    pub const ADD: char = '\u{E710}';
    pub const MERGE: char = '\u{ECC8}';
    pub const EXPORT: char = '\u{EDE1}';
    pub const EDIT: char = '\u{E70F}';
    pub const TEXT: char = '\u{E8D2}';
    pub const FONT: char = '\u{E8D2}';
    pub const SCAN: char = '\u{E8FE}';
    pub const SEARCH: char = '\u{E721}';
    pub const ZOOM_IN: char = '\u{E8A3}';
    pub const ZOOM_OUT: char = '\u{E71F}';
    pub const FIT: char = '\u{E9A6}';
    pub const INFO: char = '\u{E946}';
    pub const SUCCESS: char = '\u{E930}';
    pub const WARNING: char = '\u{E7BA}';
    pub const ERROR: char = '\u{EA39}';
    pub const CLOSE: char = '\u{E8BB}';
    pub const MINIMIZE: char = '\u{E921}';
    pub const MAXIMIZE: char = '\u{E922}';
    pub const RESTORE: char = '\u{E923}';
    pub const THEME: char = '\u{E793}';
    pub const PREV: char = '\u{E76B}';
    pub const NEXT: char = '\u{E76C}';
    pub const LAYER: char = '\u{E81E}';
    pub const UPDATE: char = '\u{E895}';

    /// 아이콘 글꼴이 없을 때 대신 쓸 글자
    pub fn fallback(c: char) -> &'static str {
        match c {
            UNDO => "실행 취소",
            REDO => "다시 실행",
            PREV => "이전",
            NEXT => "다음",
            CLOSE => "닫기",
            FIT => "맞춤",
            ZOOM_IN => "+",
            ZOOM_OUT => "-",
            _ => "",
        }
    }
}
