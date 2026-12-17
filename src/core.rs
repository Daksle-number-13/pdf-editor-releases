//! PDF 편집 엔진 (lopdf 기반)
//!
//! 문서를 불러오면 페이지 트리를 "루트 Pages 1개 + Kids 평탄 배열" 구조로 정규화한다.
//! 이렇게 해두면 페이지 순서 변경·삭제·삽입·병합이 모두 Kids 배열 조작으로 단순해진다.
//! 상속 속성(Resources, MediaBox, CropBox, Rotate)은 각 페이지에 직접 복사한다.

// 라이브러리형 API: 화면에서 아직 쓰지 않는 기능(테스트·향후 확장용) 포함
#![allow(dead_code)]

use anyhow::{Context, Result, anyhow, bail};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use std::path::Path;

use crate::font::{FaceRef, FontSource};

const INHERITABLE: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

/// A4 (pt)
pub const A4: (f32, f32) = (595.0, 842.0);

#[derive(Clone)]
pub struct PdfDoc {
    pub doc: Document,
    pub(crate) pages_root: ObjectId,
}

#[derive(Clone, Debug)]
pub struct TextSpec {
    pub text: String,
    pub size: f32,
    /// 0.0~1.0 RGB
    pub color: [f32; 3],
    /// 0.0~1.0
    pub opacity: f32,
    /// 반시계 방향 회전 각도(도)
    pub rotation: f32,
}

/// 텍스트 배치 기준점
#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    /// 지정 좌표가 텍스트 블록의 왼쪽 위
    TopLeft,
    /// 지정 좌표가 텍스트 블록의 중앙
    Center,
}

impl PdfDoc {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("파일을 읽을 수 없습니다: {}", path.display()))?;
        Self::load_mem(&bytes)
    }

    pub fn load_mem(bytes: &[u8]) -> Result<Self> {
        let mut doc = Document::load_mem(bytes).map_err(|e| anyhow!("PDF 해석 실패: {e}"))?;
        if doc.is_encrypted() {
            // 사용자 암호가 없는(소유자 암호만 있는) 문서는 빈 암호로 해제 시도
            doc.decrypt("").map_err(|_| anyhow!("암호로 보호된 PDF는 열 수 없습니다"))?;
        }
        let pages_root = normalize_page_tree(&mut doc)?;
        Ok(Self { doc, pages_root })
    }

    /// 빈 A4 1페이지 문서
    pub fn new_blank() -> Self {
        let mut doc = Document::with_version("1.7");
        let pages_root = doc.new_object_id();
        let content = doc.add_object(Stream::new(Dictionary::new(), Vec::new()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_root,
            "MediaBox" => vec![0.into(), 0.into(), A4.0.into(), A4.1.into()],
            "Resources" => Dictionary::new(),
            "Contents" => content,
        });
        doc.objects.insert(
            pages_root,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![Object::Reference(page)],
                "Count" => 1,
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_root });
        doc.trailer.set("Root", catalog);
        Self { doc, pages_root }
    }

    // ---------------------------------------------------------------- 페이지 목록

    pub fn page_ids(&self) -> Vec<ObjectId> {
        self.doc
            .get_dictionary(self.pages_root)
            .ok()
            .and_then(|d| d.get(b"Kids").ok())
            .and_then(|k| k.as_array().ok())
            .map(|arr| arr.iter().filter_map(|o| o.as_reference().ok()).collect())
            .unwrap_or_default()
    }

    pub fn page_count(&self) -> usize {
        self.page_ids().len()
    }

    fn set_page_ids(&mut self, ids: &[ObjectId]) -> Result<()> {
        let root = self.doc.get_dictionary_mut(self.pages_root)?;
        root.set("Kids", ids.iter().map(|&id| Object::Reference(id)).collect::<Vec<_>>());
        root.set("Count", ids.len() as i64);
        Ok(())
    }

    fn page_dict(&self, idx: usize) -> Result<&Dictionary> {
        let id = *self.page_ids().get(idx).ok_or_else(|| anyhow!("페이지 번호 오류: {}", idx + 1))?;
        Ok(self.doc.get_dictionary(id)?)
    }

    fn page_dict_mut(&mut self, idx: usize) -> Result<&mut Dictionary> {
        let id = *self.page_ids().get(idx).ok_or_else(|| anyhow!("페이지 번호 오류: {}", idx + 1))?;
        Ok(self.doc.get_dictionary_mut(id)?)
    }

    /// 페이지 표시 영역(CropBox 우선, 없으면 MediaBox) [x0, y0, x1, y1]
    pub fn page_box(&self, idx: usize) -> [f32; 4] {
        let Ok(d) = self.page_dict(idx) else { return [0.0, 0.0, A4.0, A4.1] };
        let get_box = |key: &[u8]| -> Option<[f32; 4]> {
            let obj = d.get(key).ok()?;
            let arr = match obj {
                Object::Reference(r) => self.doc.get_object(*r).ok()?.as_array().ok()?,
                o => o.as_array().ok()?,
            };
            if arr.len() != 4 {
                return None;
            }
            let v: Vec<f32> = arr.iter().filter_map(|o| self.num(o)).collect();
            (v.len() == 4).then(|| [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
        };
        get_box(b"CropBox").or_else(|| get_box(b"MediaBox")).unwrap_or([0.0, 0.0, A4.0, A4.1])
    }

    pub fn page_rotation(&self, idx: usize) -> i64 {
        self.page_dict(idx)
            .ok()
            .and_then(|d| d.get(b"Rotate").ok())
            .and_then(|o| self.num(o))
            .map(|r| (((r as i64) % 360) + 360) % 360)
            .unwrap_or(0)
    }

    fn num(&self, o: &Object) -> Option<f32> {
        match o {
            Object::Integer(i) => Some(*i as f32),
            Object::Real(r) => Some(*r as f32),
            Object::Reference(r) => self.doc.get_object(*r).ok().and_then(|o| self.num(o)),
            _ => None,
        }
    }

    // ---------------------------------------------------------------- 페이지 편집

    /// 선택 페이지를 delta(90의 배수)만큼 시계 방향 회전
    pub fn rotate(&mut self, indices: &[usize], delta: i64) -> Result<()> {
        for &i in indices {
            let new = (((self.page_rotation(i) + delta) % 360) + 360) % 360;
            self.page_dict_mut(i)?.set("Rotate", new);
        }
        Ok(())
    }

    pub fn delete(&mut self, indices: &[usize]) -> Result<()> {
        let ids = self.page_ids();
        let keep: Vec<ObjectId> = ids.iter().enumerate().filter(|(i, _)| !indices.contains(i)).map(|(_, &id)| id).collect();
        if keep.is_empty() {
            bail!("모든 페이지를 삭제할 수는 없습니다 (최소 1페이지 필요)");
        }
        self.set_page_ids(&keep)
    }

    /// 선택 페이지들을 한 칸 위(-1) 또는 아래(+1)로 이동. 이동 후 새 인덱스 반환
    pub fn shift(&mut self, indices: &[usize], dir: i32) -> Result<Vec<usize>> {
        let mut ids = self.page_ids();
        let mut sel: Vec<usize> = indices.to_vec();
        sel.sort_unstable();
        sel.dedup();
        let n = ids.len();
        if sel.is_empty() || (dir < 0 && sel[0] == 0) || (dir > 0 && *sel.last().unwrap() + 1 >= n) {
            return Ok(sel);
        }
        if dir < 0 {
            for &i in &sel {
                ids.swap(i, i - 1);
            }
        } else {
            for &i in sel.iter().rev() {
                ids.swap(i, i + 1);
            }
        }
        self.set_page_ids(&ids)?;
        Ok(sel.iter().map(|&i| (i as i64 + dir as i64) as usize).collect())
    }

    /// 페이지 하나를 from → to 위치로 이동 (드래그 정렬용)
    pub fn move_page(&mut self, from: usize, to: usize) -> Result<()> {
        let mut ids = self.page_ids();
        if from >= ids.len() {
            return Ok(());
        }
        let id = ids.remove(from);
        ids.insert(to.min(ids.len()), id);
        self.set_page_ids(&ids)
    }

    /// at 위치에 빈 페이지 삽입 (크기 지정)
    pub fn insert_blank(&mut self, at: usize, size: (f32, f32)) -> Result<()> {
        let content = self.doc.add_object(Stream::new(Dictionary::new(), Vec::new()));
        let page = self.doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => self.pages_root,
            "MediaBox" => vec![0.into(), 0.into(), size.0.into(), size.1.into()],
            "Resources" => Dictionary::new(),
            "Contents" => content,
        });
        let mut ids = self.page_ids();
        ids.insert(at.min(ids.len()), page);
        self.set_page_ids(&ids)
    }

    /// 다른 PDF의 전체 페이지를 at 위치에 삽입 (병합). 삽입된 페이지 수 반환
    pub fn insert_document(&mut self, at: usize, other: PdfDoc) -> Result<usize> {
        let mut other_doc = other.doc;
        other_doc.renumber_objects_with(self.doc.max_id + 1);
        let other_root = other_doc
            .catalog()
            .and_then(|c| c.get(b"Pages"))
            .and_then(|p| p.as_reference())
            .map_err(|_| anyhow!("병합할 PDF의 페이지 트리를 찾을 수 없습니다"))?;
        let new_ids: Vec<ObjectId> = other_doc
            .get_dictionary(other_root)?
            .get(b"Kids")?
            .as_array()?
            .iter()
            .filter_map(|o| o.as_reference().ok())
            .collect();
        self.doc.max_id = self.doc.max_id.max(other_doc.max_id);
        for (id, obj) in other_doc.objects {
            self.doc.objects.insert(id, obj);
        }
        for &pid in &new_ids {
            self.doc.get_dictionary_mut(pid)?.set("Parent", self.pages_root);
        }
        let mut ids = self.page_ids();
        let at = at.min(ids.len());
        for (k, pid) in new_ids.iter().enumerate() {
            ids.insert(at + k, *pid);
        }
        self.set_page_ids(&ids)?;
        Ok(new_ids.len())
    }

    /// 선택 페이지만 담은 새 문서
    pub fn extract(&self, indices: &[usize]) -> Result<PdfDoc> {
        let ids = self.page_ids();
        let mut sel: Vec<usize> = indices.to_vec();
        sel.sort_unstable();
        sel.dedup();
        let keep: Vec<ObjectId> = sel.iter().filter_map(|&i| ids.get(i).copied()).collect();
        if keep.is_empty() {
            bail!("추출할 페이지를 선택하세요");
        }
        let mut out = self.clone();
        // 원본 문서의 개요(북마크)는 삭제된 페이지를 가리킬 수 있으므로 제거
        if let Ok(cat) = out.doc.catalog_mut() {
            cat.remove(b"Outlines");
        }
        out.set_page_ids(&keep)?;
        out.doc.prune_objects();
        Ok(out)
    }

    // ---------------------------------------------------------------- 텍스트 삽입

    /// 페이지에 텍스트 스탬프 추가.
    /// (x, y)는 PDF 좌표(pt). font가 None이면 표준 Helvetica(영문/숫자만) 사용.
    pub fn add_text(&mut self, idx: usize, spec: &TextSpec, x: f32, y: f32, anchor: Anchor, font: Option<&FaceRef>) -> Result<()> {
        if spec.text.trim().is_empty() {
            bail!("텍스트를 입력하세요");
        }
        let page_id = *self.page_ids().get(idx).ok_or_else(|| anyhow!("페이지 번호 오류"))?;

        // 1) 폰트 객체 준비 + 텍스트 인코딩
        let lines: Vec<&str> = spec.text.lines().collect();
        let (font_obj, encoded_lines, widths) = match font {
            Some(face) => {
                let src = FontSource::load(face)?;
                let inst = src.embed(&mut self.doc, &spec.text)?;
                let enc: Vec<Vec<u8>> = lines.iter().map(|l| inst.encode(l)).collect();
                let w: Vec<f32> = lines.iter().map(|l| inst.text_width(l, spec.size)).collect();
                (Object::Reference(inst.id), enc, w)
            }
            None => {
                if !spec.text.is_ascii() {
                    bail!("한글 등 비영문 문자를 쓰려면 TTF 폰트가 필요합니다 (설정에서 폰트 지정)");
                }
                let f = self.doc.add_object(dictionary! {
                    "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
                });
                let enc: Vec<Vec<u8>> = lines.iter().map(|l| l.as_bytes().to_vec()).collect();
                // Helvetica 평균 폭 근사 (0.55em) — 추정치, 중앙정렬 용도
                let w: Vec<f32> = lines.iter().map(|l| l.chars().count() as f32 * spec.size * 0.55).collect();
                (Object::Reference(f), enc, w)
            }
        };

        // 2) 리소스 등록 (페이지 전용 사본으로 만들어 다른 페이지에 영향 없게)
        let font_name = format!("FStamp{}", self.doc.max_id + 1);
        let gs_name = format!("GStamp{}", self.doc.max_id + 1);
        let gs_id = (spec.opacity < 0.999).then(|| {
            self.doc.add_object(dictionary! {
                "Type" => "ExtGState", "ca" => spec.opacity, "CA" => spec.opacity,
            })
        });
        let mut res = self.resolved_dict(self.doc.get_dictionary(page_id)?.get(b"Resources").ok());
        let mut fonts = self.resolved_dict(res.get(b"Font").ok());
        fonts.set(font_name.as_bytes(), font_obj);
        res.set("Font", fonts);
        if let Some(gs) = gs_id {
            let mut gss = self.resolved_dict(res.get(b"ExtGState").ok());
            gss.set(gs_name.as_bytes(), gs);
            res.set("ExtGState", gss);
        }

        // 3) 콘텐츠 스트림 생성
        let line_h = spec.size * 1.2;
        let block_w = widths.iter().cloned().fold(0.0f32, f32::max);
        let block_h = line_h * (lines.len() as f32 - 1.0) + spec.size;
        // 회전 좌표계 기준, 첫 줄 베이스라인 시작점
        let (ox, oy) = match anchor {
            Anchor::TopLeft => (0.0, -spec.size * 0.85),
            Anchor::Center => (-block_w / 2.0, block_h / 2.0 - spec.size * 0.85),
        };
        let (s, c) = spec.rotation.to_radians().sin_cos();
        let mut ops = String::new();
        ops.push_str("q\n");
        if gs_id.is_some() {
            ops.push_str(&format!("/{gs_name} gs\n"));
        }
        let [r, g, b] = spec.color;
        ops.push_str(&format!("{r:.3} {g:.3} {b:.3} rg\n"));
        ops.push_str(&format!("{c:.5} {s:.5} {:.5} {c:.5} {x:.3} {y:.3} cm\n", -s));
        ops.push_str("BT\n");
        ops.push_str(&format!("/{font_name} {:.2} Tf\n", spec.size));
        ops.push_str(&format!("{ox:.3} {oy:.3} Td\n"));
        let mut body: Vec<u8> = ops.into_bytes();
        for (k, enc) in encoded_lines.iter().enumerate() {
            if k > 0 {
                body.extend_from_slice(format!("0 {:.3} Td\n", -line_h).as_bytes());
            }
            body.push(b'<');
            for byte in enc {
                body.extend_from_slice(format!("{byte:02X}").as_bytes());
            }
            body.extend_from_slice(b"> Tj\n");
        }
        body.extend_from_slice(b"ET\nQ\n");

        // 기존 콘텐츠를 q/Q로 감싸서 그래픽 상태 오염을 막는다
        let q_id = self.doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
        let mut stamp = b"Q\n".to_vec();
        stamp.extend_from_slice(&body);
        let stamp_id = self.doc.add_object(Stream::new(Dictionary::new(), stamp));

        let page = self.doc.get_dictionary(page_id)?;
        let mut contents: Vec<Object> = vec![Object::Reference(q_id)];
        match page.get(b"Contents") {
            Ok(Object::Reference(r)) => match self.doc.get_object(*r) {
                Ok(Object::Array(a)) => contents.extend(a.iter().cloned()),
                _ => contents.push(Object::Reference(*r)),
            },
            Ok(Object::Array(a)) => contents.extend(a.iter().cloned()),
            _ => {}
        }
        contents.push(Object::Reference(stamp_id));

        let page = self.doc.get_dictionary_mut(page_id)?;
        page.set("Contents", contents);
        page.set("Resources", res);
        Ok(())
    }

    pub fn geom(&self, idx: usize) -> PageGeom {
        PageGeom { bbox: self.page_box(idx), rot: self.page_rotation(idx) }
    }

    /// 화면 좌표(페이지 미리보기 내 0~1 정규화, 좌상단 원점) → PDF 좌표 변환 (페이지 회전 반영)
    pub fn view_to_pdf(&self, idx: usize, u: f32, v: f32) -> (f32, f32) {
        self.geom(idx).view_to_pdf(u, v)
    }

    /// PDF 좌표 → 화면 정규화 좌표 (view_to_pdf의 역변환)
    pub fn pdf_to_view(&self, idx: usize, x: f32, y: f32) -> (f32, f32) {
        self.geom(idx).pdf_to_view(x, y)
    }

    /// 페이지 중심 PDF 좌표
    pub fn page_center(&self, idx: usize) -> (f32, f32) {
        let [x0, y0, x1, y1] = self.page_box(idx);
        ((x0 + x1) / 2.0, (y0 + y1) / 2.0)
    }

    pub(crate) fn resolved_dict(&self, obj: Option<&Object>) -> Dictionary {
        match obj {
            Some(Object::Dictionary(d)) => d.clone(),
            Some(Object::Reference(r)) => self.doc.get_dictionary(*r).cloned().unwrap_or_default(),
            _ => Dictionary::new(),
        }
    }

    // ---------------------------------------------------------------- 저장

    /// 저장용 바이트 (미사용 객체 정리 + 스트림 압축)
    pub fn to_bytes_clean(&self) -> Result<Vec<u8>> {
        let mut d = self.doc.clone();
        d.prune_objects();
        d.compress();
        let mut buf = Vec::new();
        d.save_to(&mut buf).map_err(|e| anyhow!("PDF 저장 실패: {e}"))?;
        Ok(buf)
    }

    /// 미리보기 렌더링용 바이트 (빠름, 압축 생략)
    pub fn to_bytes_fast(&self) -> Result<Vec<u8>> {
        let mut d = self.doc.clone();
        let mut buf = Vec::new();
        d.save_to(&mut buf).map_err(|e| anyhow!("PDF 직렬화 실패: {e}"))?;
        Ok(buf)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let bytes = self.to_bytes_clean()?;
        // 원본 덮어쓰기 시 중간 실패로 파일이 깨지지 않도록 임시파일 → 교체
        let tmp = path.with_extension("pdf.tmp");
        std::fs::write(&tmp, &bytes).with_context(|| format!("저장 실패: {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("저장 실패: {}", path.display()))?;
        Ok(())
    }
}

/// 페이지 표시 영역 + 회전 (좌표 변환용)
#[derive(Clone, Copy, Debug)]
pub struct PageGeom {
    pub bbox: [f32; 4],
    pub rot: i64,
}

impl PageGeom {
    pub fn view_to_pdf(&self, u: f32, v: f32) -> (f32, f32) {
        let [x0, y0, x1, y1] = self.bbox;
        let (w, h) = (x1 - x0, y1 - y0);
        match self.rot {
            90 => (x0 + v * w, y0 + u * h),
            180 => (x1 - u * w, y0 + v * h),
            270 => (x1 - v * w, y1 - u * h),
            _ => (x0 + u * w, y1 - v * h),
        }
    }

    pub fn pdf_to_view(&self, x: f32, y: f32) -> (f32, f32) {
        let [x0, y0, x1, y1] = self.bbox;
        let (w, h) = ((x1 - x0).max(1e-3), (y1 - y0).max(1e-3));
        match self.rot {
            90 => ((y - y0) / h, (x - x0) / w),
            180 => ((x1 - x) / w, (y - y0) / h),
            270 => ((y1 - y) / h, (x1 - x) / w),
            _ => ((x - x0) / w, (y1 - y) / h),
        }
    }
}

/// 페이지 트리를 평탄화하고 루트 Pages id를 반환
fn normalize_page_tree(doc: &mut Document) -> Result<ObjectId> {
    let root = doc
        .catalog()
        .and_then(|c| c.get(b"Pages"))
        .and_then(|p| p.as_reference())
        .map_err(|_| anyhow!("PDF 페이지 트리를 찾을 수 없습니다"))?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    if pages.is_empty() {
        bail!("페이지가 없는 PDF입니다");
    }
    for &pid in &pages {
        // 상속 속성 수집
        let mut inherited: Vec<(&[u8], Object)> = Vec::new();
        for key in INHERITABLE {
            if doc.get_dictionary(pid)?.has(key) {
                continue;
            }
            let mut cur = doc.get_dictionary(pid)?.get(b"Parent").and_then(|p| p.as_reference()).ok();
            let mut guard = 0;
            while let Some(pid2) = cur {
                guard += 1;
                if guard > 64 {
                    break;
                }
                let Ok(d) = doc.get_dictionary(pid2) else { break };
                if let Ok(v) = d.get(key) {
                    inherited.push((key, v.clone()));
                    break;
                }
                cur = d.get(b"Parent").and_then(|p| p.as_reference()).ok();
            }
        }
        let page = doc.get_dictionary_mut(pid)?;
        for (k, v) in inherited {
            page.set(k, v);
        }
        if !page.has(b"MediaBox") {
            page.set("MediaBox", vec![0.into(), 0.into(), A4.0.into(), A4.1.into()]);
        }
        if !page.has(b"Resources") {
            page.set("Resources", Dictionary::new());
        }
        page.set("Parent", root);
    }
    let root_dict = doc.get_dictionary_mut(root)?;
    root_dict.set("Kids", pages.iter().map(|&id| Object::Reference(id)).collect::<Vec<_>>());
    root_dict.set("Count", pages.len() as i64);
    for key in INHERITABLE {
        root_dict.remove(key);
    }
    Ok(root)
}

pub fn parse_page_ranges(s: &str, max: usize) -> Result<Vec<usize>> {
    // "1-3, 5, 8-" 형식 → 0-based 인덱스
    let mut out = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => {
                let a: usize = if a.trim().is_empty() { 1 } else { a.trim().parse()? };
                let b: usize = if b.trim().is_empty() { max } else { b.trim().parse()? };
                (a, b)
            }
            None => {
                let n: usize = part.parse()?;
                (n, n)
            }
        };
        if a == 0 || b == 0 || a > max || b > max || a > b {
            bail!("페이지 범위 오류: {part} (총 {max}페이지)");
        }
        out.extend((a - 1)..b);
    }
    out.dedup();
    Ok(out)
}
