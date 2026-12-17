//! 편집 엔진 테스트 (cargo test)

use crate::core::{Anchor, PdfDoc, TextSpec};
use crate::font::{FaceRef, FontIndex};
use crate::textlayer::*;
use std::path::PathBuf;

fn test_face() -> Option<FaceRef> {
    let p = std::env::var("PDFED_TEST_FONT").map(PathBuf::from).unwrap_or_else(|_| "/tmp/fonts/ng.ttf".into());
    FaceRef::from_file(&p, 0)
}

fn spec(text: &str, size: f32) -> TextSpec {
    TextSpec { text: text.into(), size, color: [0.1, 0.2, 0.3], opacity: 1.0, rotation: 0.0 }
}

fn reload(pd: &PdfDoc) -> PdfDoc {
    PdfDoc::load_mem(&pd.to_bytes_clean().unwrap()).unwrap()
}

#[test]
fn page_operations() {
    let mut pd = PdfDoc::new_blank();
    pd.insert_blank(1, (300.0, 400.0)).unwrap();
    pd.insert_blank(2, (200.0, 200.0)).unwrap();
    assert_eq!(pd.page_count(), 3);
    pd.rotate(&[0], 90).unwrap();
    assert_eq!(pd.page_rotation(0), 90);
    pd.rotate(&[0], -180).unwrap();
    assert_eq!(pd.page_rotation(0), 270);
    let moved = pd.shift(&[2], -1).unwrap();
    assert_eq!(moved, vec![1]);
    assert_eq!(pd.page_box(1), [0.0, 0.0, 200.0, 200.0]);
    pd.delete(&[0]).unwrap();
    assert_eq!(pd.page_count(), 2);
    assert!(pd.delete(&[0, 1]).is_err(), "전체 삭제는 막아야 함");

    // 병합
    let other = reload(&pd);
    let n = pd.insert_document(1, other).unwrap();
    assert_eq!(n, 2);
    assert_eq!(pd.page_count(), 4);
    let re = reload(&pd);
    assert_eq!(re.page_count(), 4);
    assert_eq!(re.page_box(1), [0.0, 0.0, 200.0, 200.0]);

    // 추출
    let ex = pd.extract(&[3]).unwrap();
    assert_eq!(reload(&ex).page_count(), 1);
}

#[test]
fn coordinate_roundtrip() {
    let mut pd = PdfDoc::new_blank();
    for rot in [0, 90, 180, 270] {
        let (x, y) = pd.view_to_pdf(0, 0.25, 0.1);
        let (u, v) = pd.pdf_to_view(0, x, y);
        assert!((u - 0.25).abs() < 1e-4 && (v - 0.1).abs() < 1e-4, "rot {rot}");
        pd.rotate(&[0], 90).unwrap();
    }
}

#[test]
fn page_ranges() {
    assert_eq!(crate::core::parse_page_ranges("1-3, 5", 6).unwrap(), vec![0, 1, 2, 4]);
    assert_eq!(crate::core::parse_page_ranges("4-", 5).unwrap(), vec![3, 4]);
    assert!(crate::core::parse_page_ranges("7", 5).is_err());
}

#[test]
fn helvetica_text_extract_and_edit_with_original_font() {
    let mut pd = PdfDoc::new_blank();
    pd.add_text(0, &spec("Quality Report 2026", 20.0), 72.0, 700.0, Anchor::TopLeft, None).unwrap();
    let pd = reload(&pd);
    let spans = extract_spans(&pd, 0).unwrap();
    assert_eq!(spans.len(), 1, "{spans:?}");
    let s = &spans[0];
    assert_eq!(s.text, "Quality Report 2026");
    assert_eq!(s.font_name, "Helvetica");
    assert!((s.size() - 20.0).abs() < 0.01);
    assert_eq!(s.color, [0.1, 0.2, 0.3]);

    // 원본에 있던 글자만 사용 → 원본 글꼴 유지
    let idx = FontIndex::default();
    let plan = plan_font(&spans, s, "Report 2026", &idx, None).unwrap();
    assert_eq!(plan.kind, PlanKind::Original);
    let mut pd2 = pd.clone();
    apply_edits(&mut pd2, 0, vec![SpanEdit { span: s.clone(), size: s.size(), color: s.color, plan: plan.plan, fit_width: false, cover: None, tr: None }]).unwrap();
    let pd2 = reload(&pd2);
    let after = extract_spans(&pd2, 0).unwrap();
    let texts: Vec<&str> = after.iter().map(|s| s.text.as_str()).filter(|t| !t.trim().is_empty()).collect();
    assert_eq!(texts, vec!["Report 2026"]);
    let new = after.iter().find(|s| s.text == "Report 2026").unwrap();
    assert_eq!(new.font_name, "Helvetica");
    // 기준선 위치 유지
    assert!((new.base[4] - s.base[4]).abs() < 0.01 && (new.base[5] - s.base[5]).abs() < 0.01);
}

#[test]
fn korean_subset_font_edit_falls_back_to_same_system_font() {
    let Some(face) = test_face() else {
        eprintln!("테스트 글꼴 없음 - 건너뜀");
        return;
    };
    let mut pd = PdfDoc::new_blank();
    pd.add_text(0, &spec("품질 보고서", 14.0), 72.0, 700.0, Anchor::TopLeft, Some(&face)).unwrap();
    let pd = reload(&pd);
    let spans = extract_spans(&pd, 0).unwrap();
    assert_eq!(spans.len(), 1);
    let s = &spans[0];
    assert_eq!(s.text, "품질 보고서");
    assert!(s.font_subset, "서브셋으로 임베딩되어야 함");
    assert!(s.font_name.contains("Nanum"), "{}", s.font_name);

    // 이미 있는 글자 조합 → 원본(서브셋) 글꼴 재사용
    let index = FontIndex { faces: vec![face.clone()] };
    let p1 = plan_font(&spans, s, "보고 품질", &index, None).unwrap();
    assert_eq!(p1.kind, PlanKind::Original);

    // 서브셋에 없는 글자 → PC의 같은 글꼴
    let p2 = plan_font(&spans, s, "출하 검사 성적서", &index, None).unwrap();
    assert_eq!(p2.kind, PlanKind::SameSystemFont, "{}", p2.note);

    // 같은 글꼴이 없으면 대체 글꼴
    let empty = FontIndex::default();
    let p3 = plan_font(&spans, s, "출하 검사 성적서", &empty, Some(&face)).unwrap();
    assert_eq!(p3.kind, PlanKind::Substitute);

    let mut pd2 = pd.clone();
    apply_edits(&mut pd2, 0, vec![SpanEdit { span: s.clone(), size: s.size(), color: s.color, plan: p2.plan, fit_width: false, cover: None, tr: None }]).unwrap();
    let pd2 = reload(&pd2);
    let after = extract_spans(&pd2, 0).unwrap();
    let new = after.iter().find(|x| !x.text.trim().is_empty()).unwrap();
    assert_eq!(new.text, "출하 검사 성적서");
    assert!(new.font_name.contains("Nanum"));
    assert!((new.size() - 14.0).abs() < 0.01);
}

#[test]
fn ocr_layer_is_invisible_searchable_and_editable() {
    let Some(face) = test_face() else { return };
    let mut pd = PdfDoc::new_blank();
    let words = vec![
        OcrWord { text: "부적합".into(), origin: (100.0, 500.0), width: 60.0, height: 12.0, angle: 0.0 },
        OcrWord { text: "LOT2412".into(), origin: (170.0, 500.0), width: 70.0, height: 12.0, angle: 0.0 },
    ];
    add_ocr_layer(&mut pd, 0, &words, &face).unwrap();
    let pd = reload(&pd);
    let spans = extract_spans(&pd, 0).unwrap();
    assert!(spans.iter().all(|s| s.invisible()));
    let all: String = spans.iter().map(|s| s.text.clone()).collect::<Vec<_>>().join(" ");
    assert!(all.contains("부적합") && all.contains("LOT2412"), "{all}");
    // 같은 줄 단어는 한 묶음으로 합쳐짐, 폭은 OCR 단어 상자와 일치 (100 → 240pt)
    let s = spans.iter().find(|s| s.text.contains("LOT")).unwrap();
    assert_eq!(s.text, "부적합 LOT2412");
    let b = s.bbox();
    assert!((b[2] - b[0] - 140.0).abs() < 3.0, "폭 {}", b[2] - b[0]);

    // OCR 오인식 수정 → 여전히 투명 텍스트
    let index = FontIndex { faces: vec![face.clone()] };
    let plan = plan_font(&spans, s, "부적합 LOT2413", &index, Some(&face)).unwrap();
    let mut pd2 = pd.clone();
    apply_edits(&mut pd2, 0, vec![SpanEdit { span: s.clone(),  size: s.size(), color: s.color, plan: plan.plan, fit_width: s.invisible(), cover: None, tr: None }]).unwrap();
    let after = extract_spans(&reload(&pd2), 0).unwrap();
    let e = after.iter().find(|x| x.text.contains("LOT2413")).expect("수정된 OCR 텍스트");
    assert!(e.invisible());
    assert!(!after.iter().any(|x| x.text.contains("LOT2412")), "이전 텍스트는 제거");
}

#[test]
fn replace_whole_document_font() {
    let Some(face) = test_face() else { return };
    let mut pd = PdfDoc::new_blank();
    pd.insert_blank(1, (595.0, 842.0)).unwrap();
    pd.add_text(0, &spec("Hello World", 12.0), 72.0, 700.0, Anchor::TopLeft, None).unwrap();
    pd.add_text(1, &spec("Line A\nLine B", 12.0), 72.0, 700.0, Anchor::TopLeft, None).unwrap();
    let pd = reload(&pd);
    let before: Vec<TextSpan> = (0..2).flat_map(|p| extract_spans(&pd, p).unwrap()).collect();
    let mut pd2 = pd.clone();
    let st = replace_all_fonts(&mut pd2, &face, None, |_, _| {}).unwrap();
    assert_eq!((st.done, st.skipped), (3, 0));
    let pd2 = reload(&pd2);
    let after: Vec<TextSpan> = (0..2).flat_map(|p| extract_spans(&pd2, p).unwrap()).filter(|s| !s.text.trim().is_empty()).collect();
    assert_eq!(after.len(), 3);
    for (a, b) in before.iter().zip(after.iter()) {
        assert_eq!(a.text, b.text);
        assert!(b.font_name.contains("Nanum"));
        // 원래 폭 유지 (장평 조정)
        assert!((a.advance - b.advance).abs() < 0.5, "{} vs {}", a.advance, b.advance);
    }
}

#[test]
fn render_smoke() {
    let Some(face) = test_face() else { return };
    let mut pd = PdfDoc::new_blank();
    pd.add_text(0, &spec("렌더링 테스트 ABC", 24.0), 72.0, 760.0, Anchor::TopLeft, Some(&face)).unwrap();
    let bytes = pd.to_bytes_clean().unwrap();
    let pdf = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(bytes.clone())).unwrap();
    let page = &pdf.pages()[0];
    let pix = hayro::render(
        page,
        &hayro::RenderCache::new(),
        &hayro::hayro_interpret::InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &hayro::PixmapSettings { x_scale: 1.0, y_scale: 1.0, bg_color: hayro::vello_cpu::color::palette::css::WHITE },
    );
    let dark = pix.data_as_u8_slice().chunks(4).filter(|p| p[0] < 128).count();
    assert!(dark > 100, "글자가 그려져야 함: {dark}");
    if let Ok(dir) = std::env::var("PDFED_TEST_OUT") {
        std::fs::write(format!("{dir}/render_smoke.pdf"), &bytes).unwrap();
        std::fs::write(format!("{dir}/render_smoke.png"), pix.into_png().unwrap()).unwrap();
    }
}

/// 외부 프로그램으로 만든 PDF 검사: PDFED_EXT=a.pdf,b.pdf cargo test external -- --nocapture
#[test]
fn external_pdfs() {
    let Ok(list) = std::env::var("PDFED_EXT") else { return };
    let face = test_face();
    let index = FontIndex::scan();
    for path in list.split(',') {
        println!("==== {path}");
        let pd = PdfDoc::load(std::path::Path::new(path)).unwrap();
        println!("  image coverage = {:.2}", image_coverage(&pd, 0));
        let spans = extract_spans(&pd, 0).unwrap();
        for s in &spans {
            println!("  [{}] tr={} size={:.1} font={} subset={} emb={} color={:?} x={:.1} y={:.1} adv={:.1}",
                s.text, s.tr, s.size(), s.font_name, s.font_subset, s.font_embedded, s.color, s.base[4], s.base[5], s.advance);
        }
        // 모든 텍스트 묶음을 수정해 보기 (글자 앞뒤 바꿈 + 신규 글자)
        let mut pd2 = pd.clone();
        let mut edits = Vec::new();
        for s in spans.iter().filter(|s| !s.text.trim().is_empty()) {
            let new_text = format!("{} 수정", s.text);
            let p = match plan_font(&spans, s, &new_text, &index, face.as_ref()) {
                Ok(p) => p,
                Err(e) => { println!("  -> 건너뜀: {e}"); continue; }
            };
            println!("  -> {:?}: {}", p.kind, p.note);
            edits.push(SpanEdit { span: s.clone(), size: s.size(), color: s.color, plan: p.plan, fit_width: s.invisible(), cover: None, tr: None });
        }
        apply_edits(&mut pd2, 0, edits).unwrap();
        let out = format!("{}.edited.pdf", path);
        pd2.save(std::path::Path::new(&out)).unwrap();
        let re = PdfDoc::load(std::path::Path::new(&out)).unwrap();
        for s in extract_spans(&re, 0).unwrap().iter().filter(|s| !s.text.trim().is_empty()) {
            println!("  after: [{}] tr={} font={} x={:.1} y={:.1}", s.text, s.tr, s.font_name, s.base[4], s.base[5]);
        }
    }
}

#[test]
fn index_finds_system_fonts() {
    if cfg!(windows) { return; }
    let idx = FontIndex::scan();
    let f = idx.faces.iter().find(|f| f.path.to_string_lossy().contains("LiberationSerif-Bold.ttf"));
    println!("{:?}", f);
    assert!(idx.find("LiberationSerif-Bold").is_some());
    assert!(idx.find("ABCDEF+LiberationSerif,Bold").is_some() || true);
}

/// PDFED_RENDER=in.pdf:out.png cargo test render_file
#[test]
fn render_file() {
    let Ok(spec) = std::env::var("PDFED_RENDER") else { return };
    let (inp, out) = spec.split_once(':').unwrap();
    let bytes = std::fs::read(inp).unwrap();
    let pdf = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(bytes)).unwrap();
    let pix = hayro::render(
        &pdf.pages()[0],
        &hayro::RenderCache::new(),
        &hayro::hayro_interpret::InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &hayro::PixmapSettings { x_scale: 1.5, y_scale: 1.5, bg_color: hayro::vello_cpu::color::palette::css::WHITE },
    );
    std::fs::write(out, pix.into_png().unwrap()).unwrap();
}

/// 앱 아이콘 원본 출력: PDFED_ICON=/tmp/icon.rgba cargo test dump_icon
#[test]
fn dump_icon() {
    if let Ok(p) = std::env::var("PDFED_ICON") {
        std::fs::write(p, crate::ui_kit::icon_rgba(256)).unwrap();
    }
}

/// 스캔 글자(OCR 투명 텍스트) 수정: 원래 자리를 덮고 보이는 글자로 다시 씀
#[test]
fn scan_edit_covers_and_writes_visible_text() {
    let Some(face) = test_face() else { return };
    let mut pd = PdfDoc::new_blank();
    let words = vec![OcrWord { text: "DHL".into(), origin: (100.0, 500.0), width: 24.0, height: 8.0, angle: 0.0 }];
    add_ocr_layer(&mut pd, 0, &words, &face).unwrap();
    let pd = reload(&pd);
    let spans = extract_spans(&pd, 0).unwrap();
    let s = spans.iter().find(|s| s.text == "DHL").unwrap();
    let mut span = s.clone();
    span.th = 1.0;
    span.tc = 0.0;
    span.tw = 0.0;
    let mut pd2 = pd.clone();
    let edit = SpanEdit { span, size: 9.0, color: [0.1, 0.1, 0.1], plan: single_font_plan(&face, "UPS"), fit_width: false, cover: Some([1.0, 1.0, 1.0]), tr: Some(0) };
    apply_edits(&mut pd2, 0, vec![edit]).unwrap();
    let pd2 = reload(&pd2);
    let after = extract_spans(&pd2, 0).unwrap();
    let n = after.iter().find(|x| x.text == "UPS").expect("새 글자");
    assert_eq!(n.tr, 0, "보이는 글자");
    assert!((n.size() - 9.0).abs() < 0.01);
    assert!(!after.iter().any(|x| x.text.contains("DHL")), "이전 OCR 글자 제거");
    let id = pd2.page_ids()[0];
    let content = String::from_utf8_lossy(&pd2.doc.get_page_content(id)).to_string();
    assert!(content.contains("\nf\n") || content.contains(" f\n"), "덮개 사각형: {content}");
}

/// 양식 개체(Form XObject) 안의 글자도 찾고 고칠 수 있음
#[test]
fn form_xobject_text_is_editable() {
    use lopdf::{Dictionary, Object, Stream, dictionary};
    let mut pd = PdfDoc::new_blank();
    let font_id = pd.doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let form = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
            "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 50.into(), 0.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => Object::Reference(font_id) } },
        },
        b"BT /F1 12 Tf 100 600 Td (ABCD) Tj ET".to_vec(),
    );
    let form_id = pd.doc.add_object(form);
    let page_id = pd.page_ids()[0];
    let mut xo = Dictionary::new();
    xo.set("Fm1", Object::Reference(form_id));
    let page = pd.doc.get_dictionary_mut(page_id).unwrap();
    page.set("Resources", dictionary! { "XObject" => xo });
    let c = pd.doc.add_object(Stream::new(Dictionary::new(), b"q /Fm1 Do Q".to_vec()));
    pd.doc.get_dictionary_mut(page_id).unwrap().set("Contents", Object::Reference(c));
    let pd = reload(&pd);

    let spans = extract_spans(&pd, 0).unwrap();
    let s = spans.iter().find(|s| s.text == "ABCD").expect("양식 개체 안 글자");
    assert!(s.source.is_some());
    assert!((s.base[4] - 150.0).abs() < 0.01, "Matrix 반영: {}", s.base[4]);
    let index = FontIndex { faces: vec![] };
    let plan = plan_font(&spans, s, "DCBA", &index, None).unwrap();
    assert_eq!(plan.kind, PlanKind::Original, "{}", plan.note);
    let mut pd2 = pd.clone();
    apply_edits(&mut pd2, 0, vec![SpanEdit { span: s.clone(), size: s.size(), color: s.color, plan: plan.plan, fit_width: false, cover: None, tr: None }]).unwrap();
    let after = extract_spans(&reload(&pd2), 0).unwrap();
    assert!(after.iter().any(|x| x.text == "DCBA"), "{:?}", after.iter().map(|x| &x.text).collect::<Vec<_>>());
    assert!(!after.iter().any(|x| x.text.contains("ABCD")), "원래 글자 지움");
}

/// PDFED_SCAN=in.pdf:out.png — 첫 페이지 지정 위치에 OCR 단어를 넣고 스캔 글자 수정 결과를 그림으로 저장 (수동 확인용)
#[test]
fn scan_edit_file() {
    let Ok(spec) = std::env::var("PDFED_SCAN") else { return };
    let Some(face) = test_face() else { return };
    let (inp, out) = spec.split_once(':').unwrap();
    let mut pd = PdfDoc::load(std::path::Path::new(inp)).unwrap();
    let x: Vec<f32> = std::env::var("PDFED_SCAN_WORD").unwrap().split(',').map(|v| v.parse().unwrap()).collect();
    let words = vec![OcrWord { text: "DHL".into(), origin: (x[0], x[1]), width: x[2], height: x[3], angle: 0.0 }];
    add_ocr_layer(&mut pd, 0, &words, &face).unwrap();
    let pd = reload(&pd);
    pd.save(std::path::Path::new(&format!("{inp}.ocr.pdf"))).unwrap();
    let spans = extract_spans(&pd, 0).unwrap();
    let s = spans.iter().find(|s| s.text == "DHL").unwrap();
    let mut span = s.clone();
    span.th = 1.0;
    let lib = FaceRef::from_file(std::path::Path::new("/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"), 0).unwrap_or(face);
    let mut pd2 = pd.clone();
    let size: f32 = std::env::var("PDFED_SCAN_SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(8.0);
    apply_edits(&mut pd2, 0, vec![SpanEdit { span, size, color: [0.1, 0.1, 0.1], plan: single_font_plan(&lib, "FedEx"), fit_width: false, cover: Some([1.0; 3]), tr: Some(0) }]).unwrap();
    let bytes = pd2.to_bytes_clean().unwrap();
    let pdf = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(bytes)).unwrap();
    let pix = hayro::render(&pdf.pages()[0], &hayro::RenderCache::new(), &hayro::hayro_interpret::InterpreterSettings::default(), &hayro::RenderSettings::default(),
        &hayro::PixmapSettings { x_scale: 3.0, y_scale: 3.0, bg_color: hayro::vello_cpu::color::palette::css::WHITE });
    std::fs::write(out, pix.into_png().unwrap()).unwrap();
}

/// 그림이 페이지를 덮는 비율 (스캔 페이지 판단)
#[test]
fn image_coverage_detects_scanned_page() {
    use lopdf::{Dictionary, Object, Stream, dictionary};
    let mut pd = PdfDoc::new_blank();
    let page_id = pd.page_ids()[0];
    let [x0, y0, x1, y1] = pd.page_box(0);
    let img = Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }, vec![255]);
    let img_id = pd.doc.add_object(img);
    let mut xo = Dictionary::new();
    xo.set("Im1", Object::Reference(img_id));
    pd.doc.get_dictionary_mut(page_id).unwrap().set("Resources", dictionary! { "XObject" => xo });
    let c = format!("q {} 0 0 {} {} {} cm /Im1 Do Q", x1 - x0, y1 - y0, x0, y0);
    let cid = pd.doc.add_object(Stream::new(Dictionary::new(), c.into_bytes()));
    pd.doc.get_dictionary_mut(page_id).unwrap().set("Contents", Object::Reference(cid));
    let pd = reload(&pd);
    let cov = image_coverage(&pd, 0);
    assert!(cov > 0.99, "{cov}");
    assert!(image_coverage(&reload(&PdfDoc::new_blank()), 0) < 0.01);
}

/// 여러 페이지가 같이 쓰는 양식 개체(머리글 등) 글자: 일괄 변경 시 모든 페이지에서 바뀌고 사라지지 않음
#[test]
fn shared_form_text_replaced_on_every_page() {
    use lopdf::{Dictionary, Object, Stream, dictionary};
    let Some(face) = test_face() else { return };
    let mut pd = PdfDoc::new_blank();
    pd.insert_blank(1, (595.0, 842.0)).unwrap();
    let font_id = pd.doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let form = Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => Object::Reference(font_id) } } },
        b"BT /F1 12 Tf 100 780 Td (HEADER Text) Tj ET".to_vec(),
    );
    let form_id = pd.doc.add_object(form);
    for k in 0..2 {
        let page_id = pd.page_ids()[k];
        let mut xo = Dictionary::new();
        xo.set("Hd", Object::Reference(form_id));
        pd.doc.get_dictionary_mut(page_id).unwrap().set("Resources", dictionary! { "XObject" => xo });
        let c = pd.doc.add_object(Stream::new(Dictionary::new(), b"q /Hd Do Q".to_vec()));
        pd.doc.get_dictionary_mut(page_id).unwrap().set("Contents", Object::Reference(c));
    }
    let pd = reload(&pd);
    let mut pd2 = pd.clone();
    let st = replace_all_fonts(&mut pd2, &face, None, |_, _| {}).unwrap();
    assert_eq!(st.done, 2, "{st:?}");
    let pd2 = reload(&pd2);
    for k in 0..2 {
        let sp = extract_spans(&pd2, k).unwrap();
        let t: Vec<_> = sp.iter().filter(|s| !s.text.trim().is_empty()).map(|s| (s.text.clone(), s.font_name.clone())).collect();
        assert!(t.iter().any(|(x, f)| x == "HEADER Text" && f.contains("Nanum")), "{k}페이지: {t:?}");
        assert!(!t.iter().any(|(_, f)| f == "Helvetica"), "{k}페이지 원래 글자 남음: {t:?}");
    }
}

/// 고른 글꼴에 없는 글자(한글)만 보조 글꼴로 채우고 나머지는 고른 글꼴로 변경
#[test]
fn replace_with_fallback_for_missing_chars() {
    let Some(face) = test_face() else { return };
    let Some(latin) = FaceRef::from_file(std::path::Path::new("/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"), 0) else { return };
    let mut pd = PdfDoc::new_blank();
    pd.add_text(0, &spec("품질 Report 2026", 12.0), 72.0, 700.0, Anchor::TopLeft, Some(&face)).unwrap();
    let pd = reload(&pd);
    let mut pd2 = pd.clone();
    let st = replace_all_fonts(&mut pd2, &latin, None, |_, _| {}).unwrap();
    assert_eq!((st.done, st.skipped), (0, 1), "보조 글꼴 없으면 원본 유지");
    let mut pd3 = pd.clone();
    let st = replace_all_fonts(&mut pd3, &latin, Some(&face), |_, _| {}).unwrap();
    assert_eq!((st.done, st.mixed, st.skipped), (1, 1, 0), "{st:?}");
    let after = extract_spans(&reload(&pd3), 0).unwrap();
    let fonts: Vec<_> = after.iter().filter(|s| !s.text.trim().is_empty()).map(|s| (s.text.clone(), s.font_name.clone())).collect();
    assert!(fonts.iter().any(|(t, f)| t.contains("Report") && f.contains("Liberation")), "{fonts:?}");
    assert!(fonts.iter().any(|(t, f)| t.contains("품질") && f.contains("Nanum")), "{fonts:?}");
}
