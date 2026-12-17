//! 기존 텍스트(일반 텍스트 + OCR 투명 텍스트 레이어) 분석과 수정
//!
//! - 페이지 콘텐츠 스트림을 해석해 글자 묶음(TextSpan)의 위치·글꼴·크기·색상·렌더링 모드를 얻는다.
//! - 수정 시 원본 글자는 "그리지 않고 같은 폭만큼 전진"하는 TJ로 바꿔 뒤 글자 위치가 흔들리지 않게 하고,
//!   새 글자는 원래 기준선 위치·회전·크기·색상·렌더링 모드(OCR 투명 포함) 그대로 다시 쓴다.
//! - 글꼴 우선순위: ① 원본 PDF 내장 글꼴 재사용 ② PC의 같은 글꼴 ③ 대체 글꼴

// 라이브러리형 API: 화면에서 아직 쓰지 않는 기능(테스트·향후 확장용) 포함
#![allow(dead_code)]

use anyhow::{Result, anyhow, bail};
use lopdf::content::{Content, Operation};
use lopdf::Encoding;
use lopdf::{Document, Object, ObjectId, StringFormat};
use std::rc::Rc;
use std::collections::HashMap;

use crate::core::PdfDoc;
use crate::font::{FaceRef, FontIndex, FontSource, decode_base_font, is_subset_name};

pub type Mat = [f32; 6];
pub const IDENT: Mat = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// a를 먼저 적용하고 b를 적용하는 행렬 곱 (PDF 행벡터 규약 a × b)
pub fn mul(a: &Mat, b: &Mat) -> Mat {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

pub fn apply(m: &Mat, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

#[derive(Clone, Debug)]
pub struct ShowOp {
    pub index: usize,
    pub operator: String,
    pub operands: Vec<Object>,
    /// 텍스트 공간 x 전진량 (Tfs·Th 반영)
    pub advance: f32,
    pub tfs_th: f32,
}

#[derive(Clone, Debug)]
pub struct TextSpan {
    pub ops: Vec<ShowOp>,
    pub text: String,
    pub font_res: Vec<u8>,
    /// 원본 글꼴 이름 (서브셋 접두어 제거)
    pub font_name: String,
    pub font_subset: bool,
    pub font_embedded: bool,
    pub tfs: f32,
    pub th: f32,
    pub tc: f32,
    pub tw: f32,
    pub ts: f32,
    pub tr: i64,
    /// Tm × CTM (글꼴 크기 제외)
    pub base: Mat,
    /// 텍스트 공간 x 전체 길이
    pub advance: f32,
    pub color: [f32; 3],
    /// (코드 바이트, 유니코드) — 원본 글꼴 재사용 판단용
    pub codes: Vec<(Vec<u8>, String)>,
    /// 글자가 들어 있는 양식 개체(Form XObject). None 이면 페이지 콘텐츠
    pub source: Option<ObjectId>,
    /// 글꼴 객체 번호 (같은 글꼴 판단, 양식 개체 글꼴을 페이지에서 다시 쓸 때)
    pub font_id: Option<ObjectId>,
}

impl TextSpan {
    /// 실제 표시 크기(pt)
    pub fn size(&self) -> f32 {
        self.tfs * self.base[2].hypot(self.base[3])
    }
    pub fn invisible(&self) -> bool {
        self.tr == 3 || self.tr == 7
    }
    /// 페이지 좌표 사각형 꼭짓점 4개
    pub fn quad(&self) -> [(f32, f32); 4] {
        let y0 = self.ts - 0.22 * self.tfs;
        let y1 = self.ts + 0.88 * self.tfs;
        let a = self.advance.max(self.tfs * 0.3);
        [apply(&self.base, 0.0, y0), apply(&self.base, a, y0), apply(&self.base, a, y1), apply(&self.base, 0.0, y1)]
    }
    pub fn bbox(&self) -> [f32; 4] {
        let q = self.quad();
        let xs = q.iter().map(|p| p.0);
        let ys = q.iter().map(|p| p.1);
        [
            xs.clone().fold(f32::MAX, f32::min),
            ys.clone().fold(f32::MAX, f32::min),
            xs.fold(f32::MIN, f32::max),
            ys.fold(f32::MIN, f32::max),
        ]
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let b = self.bbox();
        x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]
    }
    fn end_point(&self) -> (f32, f32) {
        apply(&self.base, self.advance, 0.0)
    }
    /// 같은 글꼴인지 (같은 글꼴 객체, 또는 같은 콘텐츠 안의 같은 이름)
    pub fn same_font(&self, other: &TextSpan) -> bool {
        match (self.font_id, other.font_id) {
            (Some(a), Some(b)) => a == b,
            _ => self.source == other.source && self.font_res == other.font_res,
        }
    }
    /// 글자 영역을 좌우 pad_x, 위아래 pad_y(pt)만큼 넓힌 사각형 꼭짓점 (스캔 글자 덮기용)
    pub fn cover_quad(&self, pad_x: f32, pad_y: f32) -> [(f32, f32); 4] {
        let vscale = self.base[2].hypot(self.base[3]).max(1e-6);
        let hscale = self.base[0].hypot(self.base[1]).max(1e-6);
        let (py, px) = (pad_y / vscale, pad_x / hscale);
        let y0 = self.ts - 0.22 * self.tfs - py;
        let y1 = self.ts + 0.88 * self.tfs + py;
        let a = self.advance.max(self.tfs * 0.3) + px;
        [apply(&self.base, -px, y0), apply(&self.base, a, y0), apply(&self.base, a, y1), apply(&self.base, -px, y1)]
    }
}

#[derive(Clone)]
struct GState {
    ctm: Mat,
    color: [f32; 3],
    tc: f32,
    tw: f32,
    th: f32,
    tl: f32,
    font: Vec<u8>,
    tfs: f32,
    tr: i64,
    ts: f32,
}

impl Default for GState {
    fn default() -> Self {
        Self { ctm: IDENT, color: [0.0; 3], tc: 0.0, tw: 0.0, th: 1.0, tl: 0.0, font: Vec::new(), tfs: 0.0, tr: 0, ts: 0.0 }
    }
}

struct FontMetrics<'a> {
    enc: Option<Encoding<'a>>,
    two_byte: bool,
    first_char: i64,
    widths: Vec<f32>,
    missing: f32,
    cid_w: HashMap<u32, f32>,
    dw: f32,
    name: String,
    subset: bool,
    embedded: bool,
}

impl FontMetrics<'_> {
    fn width(&self, code: u32) -> f32 {
        if self.two_byte {
            return self.cid_w.get(&code).copied().unwrap_or(self.dw);
        }
        let i = code as i64 - self.first_char;
        if i >= 0 && (i as usize) < self.widths.len() {
            self.widths[i as usize]
        } else if self.widths.is_empty() {
            // 표준 14 글꼴 등 폭 정보 없음 → 평균 폭 근사(추정)
            if code == 32 { 278.0 } else { 556.0 }
        } else {
            self.missing
        }
    }
}

fn num(doc: &Document, o: &Object) -> Option<f32> {
    match o {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r as f32),
        Object::Reference(r) => doc.get_object(*r).ok().and_then(|o| num(doc, o)),
        _ => None,
    }
}

fn load_metrics<'a>(doc: &'a Document, font: &'a lopdf::Dictionary) -> FontMetrics<'a> {
    let deref = |o: &'a Object| -> Option<&'a Object> {
        match o {
            Object::Reference(r) => doc.get_object(*r).ok(),
            o => Some(o),
        }
    };
    let subtype = font.get(b"Subtype").and_then(|o| o.as_name()).unwrap_or(b"");
    let two_byte = subtype == b"Type0";
    let raw_name = font.get(b"BaseFont").and_then(|o| o.as_name()).unwrap_or(b"");
    let mut m = FontMetrics {
        enc: font.get_font_encoding(doc).ok(),
        two_byte,
        first_char: 0,
        widths: Vec::new(),
        missing: 0.0,
        cid_w: HashMap::new(),
        dw: 1000.0,
        name: if raw_name.is_empty() {
            format!("({} 글꼴)", String::from_utf8_lossy(subtype))
        } else {
            decode_base_font(raw_name)
        },
        subset: is_subset_name(raw_name),
        embedded: false,
    };
    let has_file = |desc: Option<&'a Object>| -> bool {
        desc.and_then(deref)
            .and_then(|d| d.as_dict().ok())
            .is_some_and(|d| d.has(b"FontFile") || d.has(b"FontFile2") || d.has(b"FontFile3"))
    };
    if two_byte {
        let desc = font
            .get(b"DescendantFonts")
            .ok()
            .and_then(deref)
            .and_then(|a| a.as_array().ok())
            .and_then(|a| a.first())
            .and_then(deref)
            .and_then(|d| d.as_dict().ok());
        if let Some(d) = desc {
            m.embedded = has_file(d.get(b"FontDescriptor").ok());
            if let Some(dw) = d.get(b"DW").ok().and_then(|o| num(doc, o)) {
                m.dw = dw;
            }
            if let Some(w) = d.get(b"W").ok().and_then(deref).and_then(|o| o.as_array().ok()) {
                let mut i = 0;
                while i < w.len() {
                    let Some(c0) = num(doc, &w[i]) else { break };
                    match w.get(i + 1).and_then(deref) {
                        Some(Object::Array(arr)) => {
                            for (k, v) in arr.iter().enumerate() {
                                if let Some(v) = num(doc, v) {
                                    m.cid_w.insert(c0 as u32 + k as u32, v);
                                }
                            }
                            i += 2;
                        }
                        Some(o) => {
                            let (Some(c1), Some(v)) = (num(doc, o), w.get(i + 2).and_then(|o| num(doc, o))) else { break };
                            if c1 - c0 < 70000.0 {
                                for c in c0 as u32..=c1 as u32 {
                                    m.cid_w.insert(c, v);
                                }
                            }
                            i += 3;
                        }
                        None => break,
                    }
                }
            }
        }
    } else {
        m.embedded = has_file(font.get(b"FontDescriptor").ok());
        m.first_char = font.get(b"FirstChar").ok().and_then(|o| num(doc, o)).unwrap_or(0.0) as i64;
        if let Some(w) = font.get(b"Widths").ok().and_then(deref).and_then(|o| o.as_array().ok()) {
            m.widths = w.iter().map(|o| num(doc, o).unwrap_or(0.0)).collect();
        }
        m.missing = font
            .get(b"FontDescriptor")
            .ok()
            .and_then(deref)
            .and_then(|d| d.as_dict().ok())
            .and_then(|d| d.get(b"MissingWidth").ok())
            .and_then(|o| num(doc, o))
            .unwrap_or(0.0);
        if subtype == b"Type3" {
            // Type3: 폭은 글리프 공간 단위 → FontMatrix로 1000 단위 환산
            let fx = font
                .get(b"FontMatrix")
                .ok()
                .and_then(deref)
                .and_then(|o| o.as_array().ok())
                .and_then(|a| a.first())
                .and_then(|o| num(doc, o))
                .unwrap_or(0.001);
            for w in m.widths.iter_mut() {
                *w *= fx * 1000.0;
            }
            m.missing *= fx * 1000.0;
        }
    }
    m
}

fn page_content(doc: &Document, page_id: ObjectId) -> Result<Vec<Operation>> {
    Ok(doc.get_and_decode_page_content(page_id).map_err(|e| anyhow!("콘텐츠 해석 실패: {e}"))?.operations)
}

type Fonts<'a> = HashMap<Vec<u8>, Rc<(FontMetrics<'a>, Option<ObjectId>)>>;

fn deref<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Object> {
    match o {
        Object::Reference(r) => doc.get_object(*r).ok(),
        o => Some(o),
    }
}

/// 자원 사전의 글꼴을 부모 범위 글꼴 위에 덧붙임
fn scope_fonts<'a>(doc: &'a Document, res: Option<&'a lopdf::Dictionary>, parent: &Fonts<'a>) -> Fonts<'a> {
    let mut m = parent.clone();
    if let Some(fd) = res.and_then(|r| r.get(b"Font").ok()).and_then(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()) {
        for (name, v) in fd.iter() {
            let id = if let Object::Reference(r) = v { Some(*r) } else { None };
            if let Some(d) = deref(doc, v).and_then(|o| o.as_dict().ok()) {
                m.insert(name.clone(), Rc::new((load_metrics(doc, d), id)));
            }
        }
    }
    m
}

/// 페이지의 텍스트 묶음 추출 (같은 줄·같은 서식의 연속 글자는 하나로 합침)
/// 양식 개체(Form XObject) 안의 글자도 포함
pub fn extract_spans(pd: &PdfDoc, page_idx: usize) -> Result<Vec<TextSpan>> {
    Ok(extract_page(pd, page_idx)?.0)
}

/// 페이지 그림(이미지)이 덮는 비율 0~1 (스캔 페이지 판단용)
pub fn image_coverage(pd: &PdfDoc, page_idx: usize) -> f32 {
    let Ok((_, area)) = extract_page(pd, page_idx) else { return 0.0 };
    let [x0, y0, x1, y1] = pd.page_box(page_idx);
    let page = ((x1 - x0) * (y1 - y0)).abs().max(1.0);
    (area / page).min(1.0)
}

/// 글자 묶음 + 그림이 차지하는 면적(pt²)
fn extract_page(pd: &PdfDoc, page_idx: usize) -> Result<(Vec<TextSpan>, f32)> {
    let doc = &pd.doc;
    let page_id = *pd.page_ids().get(page_idx).ok_or_else(|| anyhow!("페이지 번호 오류"))?;
    let ops = page_content(doc, page_id)?;
    let res = doc.get_dictionary(page_id)?.get(b"Resources").ok().and_then(|o| deref(doc, o)).and_then(|o| o.as_dict().ok());
    let fonts = scope_fonts(doc, res, &HashMap::new());
    let mut raw: Vec<TextSpan> = Vec::new();
    let mut visiting = Vec::new();
    let mut img = 0.0f32;
    interpret(doc, &ops, GState::default(), res, &fonts, None, &mut visiting, &mut raw, &mut img);
    Ok((merge_spans(raw), img))
}

#[allow(clippy::too_many_arguments)]
fn interpret<'a>(
    doc: &'a Document,
    ops: &[Operation],
    start: GState,
    res: Option<&'a lopdf::Dictionary>,
    metrics: &Fonts<'a>,
    source: Option<ObjectId>,
    visiting: &mut Vec<ObjectId>,
    raw: &mut Vec<TextSpan>,
    img: &mut f32,
) {
    let mut stack: Vec<GState> = Vec::new();
    let mut gs = start.clone();
    let mut tm = IDENT;
    let mut tlm = IDENT;
    let n = |o: &Object| num(doc, o).unwrap_or(0.0);

    for (index, op) in ops.iter().enumerate() {
        let a = &op.operands;
        match op.operator.as_str() {
            "q" => stack.push(gs.clone()),
            "Q" => gs = stack.pop().unwrap_or_else(|| start.clone()),
            "Do" if !a.is_empty() && visiting.len() < 8 => {
                let Some(name) = a[0].as_name().ok() else { continue };
                let Some(Object::Reference(id)) = res
                    .and_then(|r| r.get(b"XObject").ok())
                    .and_then(|o| deref(doc, o))
                    .and_then(|o| o.as_dict().ok())
                    .and_then(|d| d.get(name).ok())
                else {
                    continue;
                };
                let id = *id;
                if visiting.contains(&id) {
                    continue;
                }
                let Ok(Object::Stream(st)) = doc.get_object(id) else { continue };
                let subtype = st.dict.get(b"Subtype").and_then(|o| o.as_name()).ok();
                if subtype == Some(b"Image".as_slice()) {
                    // 그림은 단위 정사각형을 CTM으로 그림 → 면적 = |행렬식|
                    let m = gs.ctm;
                    *img += (m[0] * m[3] - m[1] * m[2]).abs();
                    continue;
                }
                if subtype != Some(b"Form".as_slice()) {
                    continue;
                }
                let Ok(content) = st.get_plain_content() else { continue };
                let Ok(fops) = lopdf::content::Content::decode(&content) else { continue };
                let matrix = st
                    .dict
                    .get(b"Matrix")
                    .ok()
                    .and_then(|o| deref(doc, o))
                    .and_then(|o| o.as_array().ok())
                    .filter(|a| a.len() == 6)
                    .map(|a| [n(&a[0]), n(&a[1]), n(&a[2]), n(&a[3]), n(&a[4]), n(&a[5])])
                    .unwrap_or(IDENT);
                let own_res = st.dict.get(b"Resources").ok().and_then(|o| deref(doc, o)).and_then(|o| o.as_dict().ok());
                let fres = own_res.or(res);
                let fmetrics = scope_fonts(doc, own_res, metrics);
                let mut fgs = gs.clone();
                fgs.ctm = mul(&matrix, &gs.ctm);
                visiting.push(id);
                interpret(doc, &fops.operations, fgs, fres, &fmetrics, Some(id), visiting, raw, img);
                visiting.pop();
            }
            "cm" if a.len() == 6 => {
                let m = [n(&a[0]), n(&a[1]), n(&a[2]), n(&a[3]), n(&a[4]), n(&a[5])];
                gs.ctm = mul(&m, &gs.ctm);
            }
            "rg" | "sc" | "scn" if a.len() == 3 => gs.color = [n(&a[0]), n(&a[1]), n(&a[2])],
            "g" | "sc" | "scn" if a.len() == 1 => {
                let v = n(&a[0]);
                gs.color = [v, v, v];
            }
            "k" | "sc" | "scn" if a.len() == 4 => {
                let (c, m, y, k) = (n(&a[0]), n(&a[1]), n(&a[2]), n(&a[3]));
                gs.color = [(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)];
            }
            "cs" => gs.color = [0.0; 3],
            "BT" => {
                tm = IDENT;
                tlm = IDENT;
            }
            "Tf" if a.len() == 2 => {
                gs.font = a[0].as_name().map(|s| s.to_vec()).unwrap_or_default();
                gs.tfs = n(&a[1]);
            }
            "Tc" if !a.is_empty() => gs.tc = n(&a[0]),
            "Tw" if !a.is_empty() => gs.tw = n(&a[0]),
            "Tz" if !a.is_empty() => gs.th = n(&a[0]) / 100.0,
            "TL" if !a.is_empty() => gs.tl = n(&a[0]),
            "Tr" if !a.is_empty() => gs.tr = n(&a[0]) as i64,
            "Ts" if !a.is_empty() => gs.ts = n(&a[0]),
            "Td" | "TD" if a.len() == 2 => {
                let (tx, ty) = (n(&a[0]), n(&a[1]));
                if op.operator == "TD" {
                    gs.tl = -ty;
                }
                tlm = mul(&[1.0, 0.0, 0.0, 1.0, tx, ty], &tlm);
                tm = tlm;
            }
            "Tm" if a.len() == 6 => {
                tlm = [n(&a[0]), n(&a[1]), n(&a[2]), n(&a[3]), n(&a[4]), n(&a[5])];
                tm = tlm;
            }
            "T*" => {
                tlm = mul(&[1.0, 0.0, 0.0, 1.0, 0.0, -gs.tl], &tlm);
                tm = tlm;
            }
            "Tj" | "TJ" | "'" | "\"" => {
                if op.operator == "'" || op.operator == "\"" {
                    if op.operator == "\"" && a.len() == 3 {
                        gs.tw = n(&a[0]);
                        gs.tc = n(&a[1]);
                    }
                    tlm = mul(&[1.0, 0.0, 0.0, 1.0, 0.0, -gs.tl], &tlm);
                    tm = tlm;
                }
                let Some(fm_rc) = metrics.get(&gs.font) else { continue };
                let (fm, font_id) = (&fm_rc.0, fm_rc.1);
                let items: Vec<&Object> = match op.operator.as_str() {
                    "TJ" => a.first().and_then(|o| o.as_array().ok()).map(|v| v.iter().collect()).unwrap_or_default(),
                    _ => a.last().into_iter().collect(),
                };
                let start = mul(&tm, &gs.ctm);
                let mut adv = 0.0f32;
                let mut text = String::new();
                let mut codes = Vec::new();
                for it in items {
                    match it {
                        Object::String(bytes, _) => {
                            let step = if fm.two_byte { 2 } else { 1 };
                            for code in bytes.chunks(step) {
                                let c = if code.len() == 2 { u16::from_be_bytes([code[0], code[1]]) as u32 } else { code[0] as u32 };
                                let w0 = fm.width(c) / 1000.0;
                                let space = code.len() == 1 && code[0] == 32;
                                adv += (w0 * gs.tfs + gs.tc + if space { gs.tw } else { 0.0 }) * gs.th;
                                let u = fm.enc.as_ref().and_then(|e| Document::decode_text(e, code).ok()).unwrap_or_default();
                                text.push_str(&u);
                                codes.push((code.to_vec(), u));
                            }
                        }
                        o => {
                            if let Some(v) = num(doc, o) {
                                adv += -v / 1000.0 * gs.tfs * gs.th;
                                if v < -180.0 && !text.ends_with(' ') && !text.is_empty() {
                                    text.push(' ');
                                }
                            }
                        }
                    }
                }
                tm = mul(&[1.0, 0.0, 0.0, 1.0, adv, 0.0], &tm);
                raw.push(TextSpan {
                    ops: vec![ShowOp { index, operator: op.operator.clone(), operands: a.clone(), advance: adv, tfs_th: gs.tfs * gs.th }],
                    text,
                    font_res: gs.font.clone(),
                    font_name: fm.name.clone(),
                    font_subset: fm.subset,
                    font_embedded: fm.embedded,
                    tfs: gs.tfs,
                    th: gs.th,
                    tc: gs.tc,
                    tw: gs.tw,
                    ts: gs.ts,
                    tr: gs.tr,
                    base: start,
                    advance: adv,
                    color: gs.color,
                    codes,
                    source,
                    font_id,
                });
            }
            _ => {}
        }
    }
}

fn merge_spans(raw: Vec<TextSpan>) -> Vec<TextSpan> {
    let mut out: Vec<TextSpan> = Vec::new();
    for s in raw {
        if let Some(last) = out.last_mut() {
            let same_fmt = last.source == s.source
                && last.font_res == s.font_res
                && (last.tfs - s.tfs).abs() < 0.01
                && last.tr == s.tr
                && last.color == s.color
                && (0..4).all(|i| (last.base[i] - s.base[i]).abs() < 1e-3);
            if same_fmt {
                let size = last.size().max(1.0);
                let (ex, ey) = last.end_point();
                let (sx, sy) = apply(&s.base, 0.0, 0.0);
                // 기준선 방향 단위벡터
                let len = last.base[0].hypot(last.base[1]).max(1e-6);
                let (ux, uy) = (last.base[0] / len, last.base[1] / len);
                let (dx, dy) = (sx - ex, sy - ey);
                let along = dx * ux + dy * uy;
                let perp = (-dx * uy + dy * ux).abs();
                if perp < size * 0.15 && along > -size * 0.3 && along < size * 1.2 {
                    if along > size * 0.2 && !last.text.ends_with(' ') && !s.text.starts_with(' ') {
                        last.text.push(' ');
                    }
                    last.text.push_str(&s.text);
                    let (fx, fy) = s.end_point();
                    let (ox, oy) = apply(&last.base, 0.0, 0.0);
                    last.advance = ((fx - ox) * ux + (fy - oy) * uy) / len;
                    last.ops.extend(s.ops);
                    last.codes.extend(s.codes);
                    continue;
                }
            }
        }
        out.push(s);
    }
    out
}

// ------------------------------------------------------------------ 글꼴 계획

#[derive(Clone, Debug, PartialEq)]
pub enum PlanKind {
    /// 원본 PDF에 들어있는 글꼴 그대로
    Original,
    /// PC에 설치된 같은 글꼴
    SameSystemFont,
    /// 일부 또는 전체 글자를 대체 글꼴로
    Substitute,
    /// 스캔(이미지) 글자: 원래 자리를 덮고 고른 글꼴로 보이게 씀
    Scan,
}

#[derive(Clone, Debug)]
pub enum RunFont {
    /// 원본 글꼴 재사용 (글자 → 코드)
    Original(HashMap<char, Vec<u8>>),
    Embed(FaceRef),
}

impl RunFont {
    fn same(&self, other: &RunFont) -> bool {
        match (self, other) {
            (RunFont::Original(_), RunFont::Original(_)) => true,
            (RunFont::Embed(a), RunFont::Embed(b)) => a == b,
            _ => false,
        }
    }
}

/// 같은 글꼴로 쓰는 연속 글자
#[derive(Clone, Debug)]
pub struct Run {
    pub font: RunFont,
    pub text: String,
}

pub type FontPlan = Vec<Run>;

pub fn single_font_plan(face: &FaceRef, text: &str) -> FontPlan {
    vec![Run { font: RunFont::Embed(face.clone()), text: text.to_string() }]
}

#[derive(Clone, Debug)]
pub struct Planned {
    pub plan: FontPlan,
    pub kind: PlanKind,
    pub note: String,
    /// 대체 글꼴로 쓰인 글자
    pub substituted: String,
}

/// 해당 글꼴로 이 페이지에서 이미 쓰인 글자 → 코드 (원본 글꼴에 글리프가 확실히 있는 글자)
fn known_codes(spans: &[TextSpan], span: &TextSpan) -> HashMap<char, Vec<u8>> {
    let mut m = HashMap::new();
    // 양식 개체 안의 직접 정의 글꼴(객체 번호 없음)은 페이지에서 다시 쓸 수 없음
    if span.source.is_some() && span.font_id.is_none() {
        return m;
    }
    for s in spans.iter().filter(|s| s.same_font(span)) {
        for (code, u) in &s.codes {
            let mut it = u.chars();
            if let (Some(c), None) = (it.next(), it.next())
                && c != '\u{FFFD}'
                && !c.is_control()
            {
                m.entry(c).or_insert_with(|| code.clone());
            }
        }
    }
    m
}

pub fn show_chars(chars: &str) -> String {
    let mut v: Vec<char> = chars.chars().collect();
    v.sort_unstable();
    v.dedup();
    v.iter()
        .map(|c| if c.is_alphanumeric() || c.is_ascii_punctuation() || ('\u{AC00}'..='\u{D7A3}').contains(c) { c.to_string() } else { format!("U+{:04X}", *c as u32) })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 글꼴 결정: 원본 글꼴 → PC의 같은 글꼴 → 대체 글꼴 (글자 단위로 나눠 적용)
pub fn plan_font(page_spans: &[TextSpan], span: &TextSpan, new_text: &str, index: &FontIndex, substitute: Option<&FaceRef>) -> Result<Planned> {
    let known = known_codes(page_spans, span);
    let text: String = new_text.chars().filter(|c| !c.is_control()).collect();
    if text.chars().all(|c| c == ' ' || known.contains_key(&c)) {
        return Ok(Planned {
            plan: vec![Run { font: RunFont::Original(known), text }],
            kind: PlanKind::Original,
            note: format!("원본 글꼴 유지: {}", span.font_name),
            substituted: String::new(),
        });
    }

    // 1순위 글꼴: PC의 같은 글꼴, 없으면 원본 글꼴(이미 쓰인 글자만)
    let same = index.find(&span.font_name).and_then(|f| FontSource::load(f).ok().map(|s| (f.clone(), s)));
    let sub = substitute.and_then(|f| FontSource::load(f).ok().map(|s| (f.clone(), s)));

    let mut runs: Vec<Run> = Vec::new();
    let mut substituted = String::new();
    let mut unknown = String::new();
    for c in text.chars() {
        let primary: Option<RunFont> = match &same {
            Some((f, src)) => (c == ' ' || src.has_char(c)).then(|| RunFont::Embed(f.clone())),
            None => (c == ' ' || known.contains_key(&c)).then(|| RunFont::Original(known.clone())),
        };
        let font = match primary {
            Some(f) => f,
            None => match &sub {
                Some((f, src)) if src.has_char(c) => {
                    substituted.push(c);
                    RunFont::Embed(f.clone())
                }
                _ => {
                    unknown.push(c);
                    continue;
                }
            },
        };
        match runs.last_mut() {
            Some(r) if r.font.same(&font) => r.text.push(c),
            _ => runs.push(Run { font, text: c.to_string() }),
        }
    }
    if !unknown.is_empty() {
        let sub_name = substitute.map(|f| f.display.clone()).unwrap_or_else(|| "없음".into());
        bail!("원본 글꼴과 대체 글꼴({sub_name}) 모두에 없는 글자: {}", show_chars(&unknown));
    }

    let same_name = same.as_ref().map(|(f, _)| f.display.clone());
    let (kind, note) = match (&same_name, substituted.is_empty()) {
        (Some(n), true) => (PlanKind::SameSystemFont, format!("PC의 같은 글꼴 사용: {} → {n}", span.font_name)),
        (Some(n), false) => (
            PlanKind::Substitute,
            format!("PC의 같은 글꼴({n})에 없는 글자 [{}]만 '{}'로 대체", show_chars(&substituted), substitute.map(|f| f.display.as_str()).unwrap_or("")),
        ),
        (None, _) => (
            PlanKind::Substitute,
            format!(
                "원본 글꼴 '{}'이(가) PC에 없음. 원본에 이미 있는 글자는 원본 글꼴로, 나머지 [{}]는 '{}'로 대체",
                span.font_name,
                show_chars(&substituted),
                substitute.map(|f| f.display.as_str()).unwrap_or("")
            ),
        ),
    };
    Ok(Planned { plan: runs, kind, note, substituted })
}

// ------------------------------------------------------------------ 수정 적용

#[derive(Clone, Debug)]
pub struct SpanEdit {
    pub span: TextSpan,
    /// 표시 크기(pt)
    pub size: f32,
    pub color: [f32; 3],
    pub plan: FontPlan,
    /// 원래 글자 폭에 맞춰 장평(Tz) 조정 (모든 글자가 임베딩 글꼴일 때만 적용)
    pub fit_width: bool,
    /// 스캔(이미지) 글자 수정: 원래 글자 영역을 이 색으로 덮음
    pub cover: Option<[f32; 3]>,
    /// 렌더링 모드 바꾸기 (스캔 글자 수정 시 0 = 보이는 글자)
    pub tr: Option<i64>,
}

fn blank_ops(op: &ShowOp) -> Vec<Operation> {
    let mut v = Vec::new();
    match op.operator.as_str() {
        "'" => v.push(Operation::new("T*", vec![])),
        "\"" => {
            if op.operands.len() == 3 {
                v.push(Operation::new("Tw", vec![op.operands[0].clone()]));
                v.push(Operation::new("Tc", vec![op.operands[1].clone()]));
            }
            v.push(Operation::new("T*", vec![]));
        }
        _ => {}
    }
    if op.tfs_th.abs() > 1e-6 && op.advance.abs() > 1e-6 {
        let n = -op.advance * 1000.0 / op.tfs_th;
        v.push(Operation::new("TJ", vec![Object::Array(vec![Object::Real(n as f64)])]));
    }
    v
}

fn hex(bytes: &[u8]) -> Object {
    Object::String(bytes.to_vec(), StringFormat::Hexadecimal)
}

fn real(v: f32) -> Object {
    Object::Real(v as f64)
}

/// 한 페이지에 여러 수정 적용
pub fn apply_edits(pd: &mut PdfDoc, page_idx: usize, edits: Vec<SpanEdit>) -> Result<()> {
    if edits.is_empty() {
        return Ok(());
    }
    let page_id = *pd.page_ids().get(page_idx).ok_or_else(|| anyhow!("페이지 번호 오류"))?;
    let ops = page_content(&pd.doc, page_id)?;

    // 1) 원본 글자 지우기 (전진 폭은 유지해 뒤 글자 위치 보존)
    //    페이지 콘텐츠와 양식 개체(Form XObject) 각각에서
    let mut replace: HashMap<usize, &ShowOp> = HashMap::new();
    let mut form_replace: HashMap<ObjectId, HashMap<usize, &ShowOp>> = HashMap::new();
    for e in &edits {
        for op in &e.span.ops {
            match e.span.source {
                None => {
                    replace.insert(op.index, op);
                }
                Some(fid) => {
                    form_replace.entry(fid).or_default().insert(op.index, op);
                }
            }
        }
    }
    // 여러 페이지가 같이 쓰는 양식 개체(머리글·바닥글 등)는 이 페이지용 사본을 만들어 고침
    //  (원본을 고치면 다른 페이지의 같은 글자까지 지워지므로)
    let mut res = pd.resolved_dict(pd.doc.get_dictionary(page_id)?.get(b"Resources").ok());
    let mut xobjs = pd.resolved_dict(res.get(b"XObject").ok());
    let mut targets: HashMap<ObjectId, ObjectId> = HashMap::new();
    for fid in form_replace.keys() {
        let name = xobjs.iter().find(|(_, v)| matches!(v, Object::Reference(r) if r == fid)).map(|(k, _)| k.clone());
        match name {
            Some(name) => {
                let copy = pd.doc.get_object(*fid).map_err(|e| anyhow!("양식 개체를 찾을 수 없습니다: {e}"))?.clone();
                let nid = pd.doc.add_object(copy);
                xobjs.set(name, Object::Reference(nid));
                targets.insert(*fid, nid);
            }
            // 양식 개체 안의 양식 개체: 그 자리에서 고침
            None => {
                targets.insert(*fid, *fid);
            }
        }
    }
    if !targets.is_empty() {
        res.set("XObject", xobjs);
    }
    for (fid, rep) in &form_replace {
        let fid = &targets[fid];
        let st = pd.doc.get_object(*fid).and_then(|o| o.as_stream()).map_err(|e| anyhow!("양식 개체를 찾을 수 없습니다: {e}"))?;
        let content = st.get_plain_content().map_err(|e| anyhow!("양식 개체 해석 실패: {e}"))?;
        let fops = Content::decode(&content).map_err(|e| anyhow!("양식 개체 해석 실패: {e}"))?.operations;
        let mut fout = Vec::with_capacity(fops.len());
        for (i, op) in fops.into_iter().enumerate() {
            match rep.get(&i) {
                Some(show) => fout.extend(blank_ops(show)),
                None => fout.push(op),
            }
        }
        let bytes = Content { operations: fout }.encode().map_err(|e| anyhow!("콘텐츠 인코딩 실패: {e}"))?;
        let st = pd.doc.get_object_mut(*fid).and_then(|o| o.as_stream_mut()).map_err(|e| anyhow!("{e}"))?;
        st.set_plain_content(bytes);
    }
    let mut out: Vec<Operation> = vec![Operation::new("q", vec![])];
    for (i, op) in ops.into_iter().enumerate() {
        match replace.get(&i) {
            Some(show) => out.extend(blank_ops(show)),
            None => out.push(op),
        }
    }
    out.push(Operation::new("Q", vec![]));

    // 2) 임베딩 글꼴 준비 (서체별로 한 번만, 쓰인 글자만 서브셋)
    let mut fonts = pd.resolved_dict(res.get(b"Font").ok());
    let mut faces: Vec<(FaceRef, String)> = Vec::new();
    for e in &edits {
        for r in &e.plan {
            if let RunFont::Embed(f) = &r.font {
                match faces.iter_mut().find(|(g, _)| g == f) {
                    Some((_, t)) => t.push_str(&r.text),
                    None => faces.push((f.clone(), r.text.clone())),
                }
            }
        }
    }
    let mut instances = Vec::new();
    let tag = pd.doc.max_id + 1;
    for (k, (face, text)) in faces.iter().enumerate() {
        let src = FontSource::load(face)?;
        let inst = src.embed(&mut pd.doc, text)?;
        let name = format!("FEd{tag}_{k}");
        fonts.set(name.as_bytes(), Object::Reference(inst.id));
        instances.push((face.clone(), name, inst));
    }
    // 양식 개체 안 원본 글꼴을 페이지에서 다시 쓰기 위해 등록
    let mut form_font_names: HashMap<ObjectId, Vec<u8>> = HashMap::new();
    for e in &edits {
        if e.span.source.is_some()
            && let Some(fid) = e.span.font_id
            && e.plan.iter().any(|r| matches!(r.font, RunFont::Original(_)))
        {
            let name = format!("FOr{}_{}", fid.0, fid.1).into_bytes();
            fonts.set(name.clone(), Object::Reference(fid));
            form_font_names.insert(fid, name);
        }
    }
    res.set("Font", fonts);

    // 2.5) 스캔 글자 덮기 (배경색 사각형)
    for e in &edits {
        let Some([r, g, b]) = e.cover else { continue };
        // OCR 상자 오차 대비: 좌우는 글자 크기의 12% + 0.8pt, 위아래 0.6pt 더 덮음
        let q = e.span.cover_quad(0.8 + 0.12 * e.span.size().min(60.0) / 1.15, 0.6);
        out.push(Operation::new("q", vec![]));
        out.push(Operation::new("rg", vec![real(r), real(g), real(b)]));
        out.push(Operation::new("m", vec![real(q[0].0), real(q[0].1)]));
        for p in &q[1..] {
            out.push(Operation::new("l", vec![real(p.0), real(p.1)]));
        }
        out.push(Operation::new("h", vec![]));
        out.push(Operation::new("f", vec![]));
        out.push(Operation::new("Q", vec![]));
    }

    // 3) 새 글자 쓰기 (원래 기준선·회전·색·렌더링 모드 유지)
    for e in &edits {
        if e.plan.iter().all(|r| r.text.is_empty()) {
            continue;
        }
        let s = &e.span;
        let vscale = s.base[2].hypot(s.base[3]).max(1e-6);
        let tfs = e.size / vscale;
        let all_embed = e.plan.iter().all(|r| matches!(r.font, RunFont::Embed(_)));
        let total_w: f32 = e
            .plan
            .iter()
            .filter_map(|r| match &r.font {
                RunFont::Embed(f) => instances.iter().find(|(g, _, _)| g == f).map(|(_, _, i)| i.text_width(&r.text, tfs)),
                _ => None,
            })
            .sum();
        let fit = e.fit_width && all_embed && total_w > 1e-3 && s.advance > 1e-3;
        let th = if fit { (s.advance / total_w).clamp(0.3, 3.0) } else { s.th };
        let [r, g, b] = e.color;
        out.push(Operation::new("q", vec![]));
        out.push(Operation::new("rg", vec![real(r), real(g), real(b)]));
        out.push(Operation::new("RG", vec![real(r), real(g), real(b)]));
        out.push(Operation::new("BT", vec![]));
        out.push(Operation::new("Tr", vec![Object::Integer(e.tr.unwrap_or(s.tr))]));
        out.push(Operation::new("Tz", vec![real(th * 100.0)]));
        out.push(Operation::new("Tc", vec![real(if fit { 0.0 } else { s.tc })]));
        out.push(Operation::new("Tw", vec![real(if fit { 0.0 } else { s.tw })]));
        out.push(Operation::new("Ts", vec![real(s.ts)]));
        out.push(Operation::new("Tm", s.base.iter().map(|v| real(*v)).collect()));
        for run in &e.plan {
            if run.text.is_empty() {
                continue;
            }
            let (font_name, items): (Vec<u8>, Vec<Object>) = match &run.font {
                RunFont::Original(map) => {
                    let mut items = Vec::new();
                    let mut buf = Vec::new();
                    for c in run.text.chars() {
                        match map.get(&c) {
                            Some(code) => buf.extend_from_slice(code),
                            None if c == ' ' => {
                                if !buf.is_empty() {
                                    items.push(hex(&buf));
                                    buf.clear();
                                }
                                items.push(Object::Integer(-250));
                            }
                            None => {}
                        }
                    }
                    if !buf.is_empty() {
                        items.push(hex(&buf));
                    }
                    let name = match (s.source, s.font_id) {
                        (Some(_), Some(fid)) => form_font_names.get(&fid).cloned().unwrap_or_else(|| s.font_res.clone()),
                        _ => s.font_res.clone(),
                    };
                    (name, items)
                }
                RunFont::Embed(face) => {
                    let (_, name, inst) = instances.iter().find(|(f, _, _)| f == face).expect("준비된 글꼴");
                    (name.as_bytes().to_vec(), vec![hex(&inst.encode(&run.text))])
                }
            };
            out.push(Operation::new("Tf", vec![Object::Name(font_name), real(tfs)]));
            out.push(Operation::new("TJ", vec![Object::Array(items)]));
        }
        out.push(Operation::new("ET", vec![]));
        out.push(Operation::new("Q", vec![]));
    }

    let bytes = Content { operations: out }.encode().map_err(|e| anyhow!("콘텐츠 인코딩 실패: {e}"))?;
    let content_id = pd.doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), bytes));
    let page = pd.doc.get_dictionary_mut(page_id)?;
    page.set("Contents", Object::Reference(content_id));
    page.set("Resources", res);
    Ok(())
}

/// 일괄 변경 결과
#[derive(Debug, Default, Clone, Copy)]
pub struct ReplaceStats {
    /// 바꾼 텍스트 묶음 수
    pub done: usize,
    /// 그중 고른 글꼴에 없는 글자를 보조 글꼴로 채운 수
    pub mixed: usize,
    /// 두 글꼴 모두에 없는 글자가 있어 원본을 유지한 수
    pub skipped: usize,
    /// 글자 정보(유니코드)를 알 수 없어 바꿀 수 없는 수
    pub unknown: usize,
}

/// 문서 전체의 보이는 텍스트를 지정 글꼴로 일괄 변경 (OCR 투명 레이어는 그대로 유지)
/// 고른 글꼴에 없는 글자는 fallback 글꼴로 채움
pub fn replace_all_fonts(pd: &mut PdfDoc, face: &FaceRef, fallback: Option<&FaceRef>, mut progress: impl FnMut(usize, usize)) -> Result<ReplaceStats> {
    let src = FontSource::load(face)?;
    let fb = fallback.filter(|f| *f != face).and_then(|f| FontSource::load(f).ok().map(|s| (f.clone(), s)));
    let n = pd.page_count();
    let mut st = ReplaceStats::default();
    for p in 0..n {
        progress(p, n);
        let spans = extract_spans(pd, p)?;
        let mut edits = Vec::new();
        for s in spans {
            if s.invisible() {
                continue;
            }
            if s.text.trim().is_empty() {
                // 글자는 그려지는데 유니코드를 알 수 없는 경우
                if s.codes.iter().any(|(_, u)| u.is_empty() || u.contains('\u{FFFD}')) {
                    st.unknown += 1;
                }
                continue;
            }
            let plan = if src.missing_chars(&s.text).is_empty() {
                single_font_plan(face, &s.text)
            } else {
                // 글자 단위로 고른 글꼴 / 보조 글꼴 나눔
                let Some((fb_face, fb_src)) = &fb else {
                    st.skipped += 1;
                    continue;
                };
                let mut runs: Vec<Run> = Vec::new();
                let mut ok = true;
                for c in s.text.chars() {
                    let f = if c.is_whitespace() || src.has_char(c) {
                        face
                    } else if fb_src.has_char(c) {
                        fb_face
                    } else {
                        ok = false;
                        break;
                    };
                    match runs.last_mut() {
                        Some(r) if matches!(&r.font, RunFont::Embed(g) if g == f) => r.text.push(c),
                        _ => runs.push(Run { font: RunFont::Embed(f.clone()), text: c.to_string() }),
                    }
                }
                if !ok {
                    st.skipped += 1;
                    continue;
                }
                st.mixed += 1;
                runs
            };
            edits.push(SpanEdit { plan, size: s.size(), color: s.color, fit_width: true, cover: None, tr: None, span: s });
        }
        st.done += edits.len();
        apply_edits(pd, p, edits)?;
    }
    Ok(st)
}

/// 페이지에 OCR 결과(단어 단위)를 투명 텍스트로 추가
pub struct OcrWord {
    pub text: String,
    /// 페이지 좌표: 기준선 시작점
    pub origin: (f32, f32),
    /// 기준선 방향 길이(pt)
    pub width: f32,
    /// 글자 높이(pt)
    pub height: f32,
    /// 반시계 회전(도)
    pub angle: f32,
}

pub fn add_ocr_layer(pd: &mut PdfDoc, page_idx: usize, words: &[OcrWord], face: &FaceRef) -> Result<()> {
    if words.is_empty() {
        return Ok(());
    }
    let page_id = *pd.page_ids().get(page_idx).ok_or_else(|| anyhow!("페이지 번호 오류"))?;
    let all: String = words.iter().map(|w| w.text.as_str()).collect();
    let src = FontSource::load(face)?;
    let inst = src.embed(&mut pd.doc, &all)?;
    let name = format!("FOcr{}", pd.doc.max_id);
    let mut res = pd.resolved_dict(pd.doc.get_dictionary(page_id)?.get(b"Resources").ok());
    let mut fonts = pd.resolved_dict(res.get(b"Font").ok());
    fonts.set(name.as_bytes(), Object::Reference(inst.id));
    res.set("Font", fonts);

    let mut ops = vec![Operation::new("BT", vec![])];
    ops.push(Operation::new("Tr", vec![Object::Integer(3)]));
    for w in words {
        let size = (w.height * 1.15).max(1.0);
        let tw = inst.text_width(&w.text, size);
        let tz = if tw > 1e-3 { (w.width / tw * 100.0).clamp(10.0, 1000.0) } else { 100.0 };
        let (s, c) = w.angle.to_radians().sin_cos();
        ops.push(Operation::new("Tf", vec![Object::Name(name.as_bytes().to_vec()), Object::Real(size as f64)]));
        ops.push(Operation::new("Tz", vec![Object::Real(tz as f64)]));
        ops.push(Operation::new(
            "Tm",
            vec![Object::Real((c) as f64), Object::Real((s) as f64), Object::Real((-s) as f64), Object::Real((c) as f64), Object::Real((w.origin.0) as f64), Object::Real((w.origin.1) as f64)],
        ));
        ops.push(Operation::new("Tj", vec![hex(&inst.encode(&w.text))]));
    }
    ops.push(Operation::new("ET", vec![]));
    let mut body = b"q\n".to_vec();
    body.extend(Content { operations: ops }.encode().map_err(|e| anyhow!("{e}"))?);
    body.extend_from_slice(b"\nQ\n");

    // 기존 콘텐츠 뒤에 추가 (기존 콘텐츠는 q/Q로 감쌈)
    let q_id = pd.doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), b"q\n".to_vec()));
    let mut tail = b"Q\n".to_vec();
    tail.extend(body);
    let tail_id = pd.doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), tail));
    let mut contents = vec![Object::Reference(q_id)];
    match pd.doc.get_dictionary(page_id)?.get(b"Contents") {
        Ok(Object::Reference(r)) => match pd.doc.get_object(*r) {
            Ok(Object::Array(a)) => contents.extend(a.iter().cloned()),
            _ => contents.push(Object::Reference(*r)),
        },
        Ok(Object::Array(a)) => contents.extend(a.iter().cloned()),
        _ => {}
    }
    contents.push(Object::Reference(tail_id));
    let page = pd.doc.get_dictionary_mut(page_id)?;
    page.set("Contents", contents);
    page.set("Resources", res);
    Ok(())
}
