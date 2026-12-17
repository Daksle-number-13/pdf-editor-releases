//! DAKSLE PDF 편집기 — 화면

use crate::core::{PdfDoc, parse_page_ranges};
use crate::font::{FaceRef, FontIndex};
use crate::ocr::{self, OcrPage};
use crate::settings::Settings;
use crate::update;
use crate::render::{Done, Job, RenderKey, Renderer};
use crate::textlayer::{self, PlanKind, Planned, SpanEdit, TextSpan};
use crate::theme::{self, BRAND, CLOSE_RED, FIND_SOFT, INK, Palette, T_BODY, T_CAPTION, icon};
use crate::ui_kit::{self as kit, BtnKind, NoticeKind, TagKind};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Id, Key, Layout, Modifiers, Pos2, Rect, ResizeDirection, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, ViewportCommand, pos2, vec2,
};
use lopdf::ObjectId;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};
use std::sync::mpsc::{Receiver, channel};

static ICONS: AtomicBool = AtomicBool::new(false);
pub fn icons_available() -> bool {
    ICONS.load(Ordering::Relaxed)
}

const APP_NAME: &str = "PDF 편집기";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// 100% 배율에서 1pt = 96/72 px
const PT_PX: f32 = 96.0 / 72.0;
const PAGE_GAP: f32 = 16.0;
const THUMB_W: f32 = 148.0;
const THUMB_ROW: f32 = 236.0;
const UNDO_LIMIT: usize = 30;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Select,
    EditText,
    AddText,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum OcrScope {
    Current,
    Selected,
    All,
}

struct EditState {
    page: usize,
    span: TextSpan,
    is_new: bool,
    /// 새 텍스트 위치(PDF 좌표, 첫 줄 왼쪽 위)
    anchor: (f32, f32),
    angle: f32,
    text: String,
    original: String,
    size: f32,
    color: [f32; 3],
    plan: Option<Result<Planned, String>>,
    plan_key: String,
    unify_doc: bool,
    focus_once: bool,
    /// 스캔(이미지) 글자 수정 설정 (OCR 투명 글자를 고칠 때)
    scan: Option<ScanEdit>,
    /// 페이지 위에서 바로 입력 (회전 없는 가로 글자일 때)
    inline: bool,
    /// 바로 입력 중 원래 글자를 가릴 배경색
    preview_bg: [f32; 3],
}

struct ScanEdit {
    /// 화면에 보이는 글자도 바꾸기 (원래 글자를 배경색으로 덮고 새 글자를 보이게 씀)
    visible: bool,
    /// 덮을 배경색 (페이지 그림에서 자동 추출)
    bg: [f32; 3],
    face: Option<FaceRef>,
}

enum Dialog {
    None,
    Ocr { scope: OcrScope, skip_text: bool },
    FontReplace { filter: String, pick: Option<usize> },
    ConfirmClose,
    Extract { ranges: String },
    Update { source: String, auto: bool },
}

/// 자동 업데이트 상태
struct Upd {
    rx: Option<Receiver<update::Msg>>,
    info: Option<update::Info>,
    progress: Option<Arc<AtomicU32>>,
    err: Option<String>,
    /// 사용자가 직접 확인을 눌렀는지 (결과를 알림으로 보여 줌)
    manual: bool,
    /// 오른쪽 아래 새 버전 알림
    toast: bool,
    /// 마지막 확인 결과 "최신 버전"
    latest: bool,
    next_check: Instant,
    installed: Option<bool>,
}

impl Upd {
    fn installed(&mut self) -> bool {
        *self.installed.get_or_insert_with(update::is_installed)
    }
}

enum BgMsg {
    Progress(usize, usize, String),
    OcrPage(OcrPage),
    OcrDone,
    FontDone(Box<PdfDoc>, textlayer::ReplaceStats),
    Error(String),
}

struct BgJob {
    title: String,
    rx: Receiver<BgMsg>,
    progress: (usize, usize),
    detail: String,
    ocr_pages: Vec<OcrPage>,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug)]
enum Action {
    Open,
    Save,
    SaveAs,
    Undo,
    Redo,
    Rotate(i64),
    DeletePages,
    MovePages(i32),
    MovePageTo(usize, usize),
    InsertBlank,
    InsertPdf,
    ExtractDialog,
    Extract(Vec<usize>),
    Select { idx: usize, ctrl: bool, shift: bool },
    SelectAll,
    GoTo(usize),
    SetTool(Tool),
    StartEdit { page: usize, span: usize },
    StartAdd { page: usize, x: f32, y: f32 },
    ApplyEdit,
    CancelEdit,
    OcrDialog,
    RunOcr { scope: OcrScope, skip_text: bool },
    FontDialog,
    RunFontReplace(FaceRef),
    ToggleTheme,
    Find(i32),
    Zoom(f32),
    FitWidth,
    CloseDialog,
    CloseSave,
    CloseDiscard,
    Files(Vec<PathBuf>),
    CancelJob,
    Hint(String),
    OcrAll,
    UpdateDialog,
    CheckUpdate,
    StartUpdate,
    SkipUpdate,
    DismissUpdate,
    SaveUpdateSettings { source: String, auto: bool },
}

pub struct App {
    p: Palette,
    doc: Option<PdfDoc>,
    path: Option<PathBuf>,
    dirty: bool,
    undo: Vec<PdfDoc>,
    redo: Vec<PdfDoc>,
    generation: u64,
    bytes: Arc<Vec<u8>>,
    renderer: Renderer,
    thumbs: HashMap<ObjectId, (u64, TextureHandle)>,
    pages_tex: HashMap<ObjectId, (u64, f32, TextureHandle)>,
    pending: HashSet<(u64, RenderKey, u32)>,
    selected: BTreeSet<usize>,
    anchor: usize,
    current: usize,
    zoom: f32,
    fit_width: bool,
    scroll_to: Option<usize>,
    tool: Tool,
    spans: HashMap<usize, Vec<TextSpan>>,
    spans_gen: u64,
    show_ocr: bool,
    edit: Option<EditState>,
    search: String,
    search_open: bool,
    search_focus: bool,
    results: Vec<(usize, usize)>,
    result_idx: usize,
    search_key: (String, u64),
    notice: Option<(NoticeKind, String)>,
    dialog: Dialog,
    fonts: Option<Arc<FontIndex>>,
    font_rx: Option<Receiver<FontIndex>>,
    substitute: Option<FaceRef>,
    job: Option<BgJob>,
    allow_close: bool,
    page_sizes: Vec<(f32, f32)>,
    pending_unify: Option<FaceRef>,
    settings: Settings,
    upd: Upd,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        let icons = theme::install_fonts(&cc.egui_ctx);
        ICONS.store(icons, Ordering::Relaxed);
        let settings = Settings::load();
        let dark = settings.dark.unwrap_or_else(|| cc.egui_ctx.system_theme().map(|t| t == egui::Theme::Dark).unwrap_or(false));
        let p = if dark { Palette::dark() } else { Palette::light() };
        theme::apply(&cc.egui_ctx, &p);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let ctx = cc.egui_ctx.clone();
        let renderer = Renderer::spawn(move || ctx.request_repaint());
        let (ftx, frx) = channel();
        let ctx2 = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            let _ = ftx.send(FontIndex::scan());
            ctx2.request_repaint();
        });
        let mut app = Self {
            p,
            doc: None,
            path: None,
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            generation: 0,
            bytes: Arc::new(Vec::new()),
            renderer,
            thumbs: HashMap::new(),
            pages_tex: HashMap::new(),
            pending: HashSet::new(),
            selected: BTreeSet::new(),
            anchor: 0,
            current: 0,
            zoom: 1.0,
            fit_width: true,
            scroll_to: None,
            tool: Tool::Select,
            spans: HashMap::new(),
            spans_gen: 0,
            show_ocr: false,
            edit: None,
            search: String::new(),
            search_open: false,
            search_focus: false,
            results: Vec::new(),
            result_idx: 0,
            search_key: (String::new(), 0),
            notice: None,
            dialog: Dialog::None,
            fonts: None,
            font_rx: Some(frx),
            substitute: None,
            job: None,
            allow_close: false,
            page_sizes: Vec::new(),
            pending_unify: None,
            settings,
            upd: Upd {
                rx: None,
                info: None,
                progress: None,
                err: None,
                manual: false,
                toast: false,
                latest: false,
                // 시작 직후는 화면·글꼴 준비가 먼저: 3초 뒤 확인
                next_check: Instant::now() + Duration::from_secs(3),
                installed: None,
            },
        };
        if let Some(path) = open {
            app.open_path(&path);
        }
        app
    }

    // ------------------------------------------------------------ 문서 상태

    fn info(&mut self, kind: NoticeKind, msg: impl Into<String>) {
        self.notice = Some((kind, msg.into()));
    }

    fn open_path(&mut self, path: &Path) {
        if self.dirty && self.doc.is_some() {
            // 열기 전에 저장 여부를 묻는 대신, 현재 문서에 페이지로 삽입하지 않고 새로 연다는 점을 안내
        }
        match PdfDoc::load(path) {
            Ok(d) => {
                self.doc = Some(d);
                self.path = Some(path.to_path_buf());
                self.dirty = false;
                self.undo.clear();
                self.redo.clear();
                self.selected = [0].into();
                self.anchor = 0;
                self.current = 0;
                self.thumbs.clear();
                self.pages_tex.clear();
                self.edit = None;
                self.fit_width = true;
                self.scroll_to = Some(0);
                self.refresh();
                let n = self.doc.as_ref().map(|d| d.page_count()).unwrap_or(0);
                self.info(NoticeKind::Success, format!("{} 열림 ({n}페이지)", file_name(path)));
            }
            Err(e) => self.info(NoticeKind::Error, format!("열 수 없습니다: {e:#}")),
        }
    }

    /// 편집 직전 호출 (실행 취소 지점 저장)
    fn checkpoint(&mut self) {
        if let Some(d) = &self.doc {
            self.undo.push(d.clone());
            // 큰 문서(스캔 PDF 등)는 메모리 보호를 위해 실행 취소 단계를 줄임 (약 1GB 이내)
            let per = self.bytes.len().max(1);
            let limit = (1_000_000_000 / per).clamp(3, UNDO_LIMIT);
            while self.undo.len() > limit {
                self.undo.remove(0);
            }
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    /// 편집 후 호출 (미리보기 갱신)
    fn refresh(&mut self) {
        self.generation += 1;
        self.pending.clear();
        self.spans.clear();
        if let Some(d) = &self.doc {
            self.bytes = Arc::new(d.to_bytes_fast().unwrap_or_default());
            let n = d.page_count();
            self.page_sizes = (0..n)
                .map(|i| {
                    let [x0, y0, x1, y1] = d.page_box(i);
                    let (w, h) = (x1 - x0, y1 - y0);
                    if d.page_rotation(i) % 180 == 90 { (h, w) } else { (w, h) }
                })
                .collect();
            self.selected.retain(|&i| i < n);
            if self.selected.is_empty() && n > 0 {
                self.selected.insert(self.current.min(n - 1));
            }
            self.current = self.current.min(n.saturating_sub(1));
        }
        self.search_key = (String::new(), 0);
    }

    fn edited(&mut self) {
        self.dirty = true;
        self.refresh();
    }

    fn spans_for(&mut self, page: usize) -> &Vec<TextSpan> {
        if self.spans_gen != self.generation {
            self.spans.clear();
            self.spans_gen = self.generation;
        }
        if !self.spans.contains_key(&page) {
            let v = self.doc.as_ref().and_then(|d| textlayer::extract_spans(d, page).ok()).unwrap_or_default();
            self.spans.insert(page, v);
        }
        &self.spans[&page]
    }

    fn sel_vec(&self) -> Vec<usize> {
        self.selected.iter().copied().collect()
    }

    fn save_to(&mut self, path: &Path) -> bool {
        let Some(d) = &self.doc else { return false };
        match d.save(path) {
            Ok(()) => {
                self.path = Some(path.to_path_buf());
                self.dirty = false;
                self.info(NoticeKind::Success, format!("저장했습니다: {}", path.display()));
                true
            }
            Err(e) => {
                self.info(NoticeKind::Error, format!("저장 실패: {e:#}"));
                false
            }
        }
    }

    fn save_as_dialog(&mut self) -> bool {
        let mut dlg = rfd::FileDialog::new().add_filter("PDF 문서", &["pdf"]);
        if let Some(p) = &self.path {
            if let Some(dir) = p.parent() {
                dlg = dlg.set_directory(dir);
            }
            dlg = dlg.set_file_name(file_name(p));
        }
        match dlg.save_file() {
            Some(mut path) => {
                if path.extension().is_none() {
                    path.set_extension("pdf");
                }
                self.save_to(&path)
            }
            None => false,
        }
    }

    /// 스캔 글자에 쓸 기본 글꼴: 영문·숫자만이면 Arial 계열, 아니면 대체 글꼴
    fn scan_face_for(&self, text: &str) -> Option<FaceRef> {
        let fonts = self.fonts.as_ref()?;
        if text.is_ascii() {
            for name in ["ArialMT", "Arial", "Helvetica", "LiberationSans", "NimbusSans-Regular", "DejaVuSans"] {
                if let Some(f) = fonts.find(name) {
                    return Some(f.clone());
                }
            }
        }
        self.substitute_face()
    }

    /// 페이지 그림에서 글자 영역의 배경색·글자색 추출
    fn sample_span_colors(&self, page: usize, s: &TextSpan) -> Option<([f32; 3], [f32; 3])> {
        let doc = self.doc.as_ref()?;
        let geom = doc.geom(page);
        let (w, h) = self.page_sizes.get(page).copied()?;
        let scale = (2400.0 / w.max(h).max(1.0)).clamp(0.5, 4.0);
        let (iw, ih, rgba) = crate::render::render_rgba(self.bytes.clone(), page, scale)?;
        let q = s.cover_quad(0.0, 0.0);
        let pts: Vec<(f32, f32)> = q.iter().map(|&(x, y)| geom.pdf_to_view(x, y)).map(|(u, v)| (u * iw as f32, v * ih as f32)).collect();
        let x0 = pts.iter().map(|p| p.0).fold(f32::MAX, f32::min);
        let x1 = pts.iter().map(|p| p.0).fold(f32::MIN, f32::max);
        let y0 = pts.iter().map(|p| p.1).fold(f32::MAX, f32::min);
        let y1 = pts.iter().map(|p| p.1).fold(f32::MIN, f32::max);
        Some(sample_colors(&rgba, iw, ih, [x0, y0, x1, y1]))
    }

    fn substitute_face(&self) -> Option<FaceRef> {
        self.substitute.clone().or_else(|| self.fonts.as_ref().and_then(|f| f.default_substitute().cloned()))
    }

    // ------------------------------------------------------------ 동작 처리

    fn handle(&mut self, ctx: &egui::Context, a: Action) {
        match a {
            Action::Open => {
                if let Some(p) = rfd::FileDialog::new().add_filter("PDF 문서", &["pdf"]).pick_file() {
                    self.open_path(&p);
                }
            }
            Action::Save => {
                if !self.commit_edit() {
                    return;
                }
                if self.doc.is_some() {
                    match self.path.clone() {
                        Some(p) => {
                            self.save_to(&p);
                        }
                        None => {
                            self.save_as_dialog();
                        }
                    }
                }
            }
            Action::SaveAs => {
                self.save_as_dialog();
            }
            Action::Undo => {
                if let Some(prev) = self.undo.pop()
                    && let Some(cur) = self.doc.replace(prev)
                {
                    self.redo.push(cur);
                    self.thumbs.clear();
                    self.pages_tex.clear();
                    self.edit = None;
                    self.edited();
                }
            }
            Action::Redo => {
                if let Some(next) = self.redo.pop()
                    && let Some(cur) = self.doc.replace(next)
                {
                    self.undo.push(cur);
                    self.thumbs.clear();
                    self.pages_tex.clear();
                    self.edit = None;
                    self.edited();
                }
            }
            Action::Rotate(d) => {
                let sel = self.sel_vec();
                self.checkpoint();
                if let Some(doc) = &mut self.doc
                    && doc.rotate(&sel, d).is_ok()
                {
                    for i in &sel {
                        if let Some(id) = doc.page_ids().get(*i) {
                            self.thumbs.remove(id);
                            self.pages_tex.remove(id);
                        }
                    }
                    self.edited();
                }
            }
            Action::DeletePages => {
                let sel = self.sel_vec();
                self.checkpoint();
                let r = self.doc.as_mut().map(|d| d.delete(&sel));
                match r {
                    Some(Ok(())) => {
                        let first = sel.first().copied().unwrap_or(0);
                        self.selected.clear();
                        self.current = first;
                        self.edited();
                        self.info(NoticeKind::Success, format!("{}페이지를 삭제했습니다", sel.len()));
                    }
                    Some(Err(e)) => {
                        self.undo.pop();
                        self.info(NoticeKind::Error, format!("{e:#}"));
                    }
                    None => {}
                }
            }
            Action::MovePages(dir) => {
                let sel = self.sel_vec();
                self.checkpoint();
                if let Some(Ok(new)) = self.doc.as_mut().map(|d| d.shift(&sel, dir)) {
                    self.selected = new.iter().copied().collect();
                    if let Some(&f) = new.first() {
                        self.current = f;
                        self.scroll_to = Some(f);
                    }
                    self.edited();
                }
            }
            Action::MovePageTo(from, to) => {
                if from != to {
                    self.checkpoint();
                    if let Some(Ok(())) = self.doc.as_mut().map(|d| d.move_page(from, to)) {
                        let t = if to > from { to - 1 } else { to };
                        self.selected = [t].into();
                        self.current = t;
                        self.edited();
                    }
                }
            }
            Action::InsertBlank => {
                let at = self.selected.last().map(|i| i + 1).unwrap_or(0);
                let size = self.doc.as_ref().map(|d| {
                    let [x0, y0, x1, y1] = d.page_box(at.saturating_sub(1));
                    (x1 - x0, y1 - y0)
                });
                if let Some(size) = size {
                    self.checkpoint();
                    if let Some(Ok(())) = self.doc.as_mut().map(|d| d.insert_blank(at, size)) {
                        self.selected = [at].into();
                        self.current = at;
                        self.scroll_to = Some(at);
                        self.edited();
                    }
                }
            }
            Action::InsertPdf => {
                if let Some(paths) = rfd::FileDialog::new().add_filter("PDF 문서", &["pdf"]).pick_files() {
                    self.insert_files(paths);
                }
            }
            Action::Files(paths) => {
                let pdfs: Vec<PathBuf> =
                    paths.into_iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))).collect();
                if pdfs.is_empty() {
                    self.info(NoticeKind::Error, "PDF 파일만 열 수 있습니다");
                } else if self.doc.is_none() {
                    let mut it = pdfs.into_iter();
                    if let Some(first) = it.next() {
                        self.open_path(&first);
                    }
                    let rest: Vec<PathBuf> = it.collect();
                    if !rest.is_empty() {
                        self.insert_files(rest);
                    }
                } else {
                    self.insert_files(pdfs);
                }
            }
            Action::ExtractDialog => {
                let ranges = ranges_text(&self.sel_vec());
                self.dialog = Dialog::Extract { ranges };
            }
            Action::Extract(pages) => {
                self.dialog = Dialog::None;
                let Some(doc) = &self.doc else { return };
                match doc.extract(&pages) {
                    Ok(out) => {
                        let stem = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or("문서".into());
                        if let Some(path) =
                            rfd::FileDialog::new().add_filter("PDF 문서", &["pdf"]).set_file_name(format!("{stem}_추출.pdf")).save_file()
                        {
                            match out.save(&path) {
                                Ok(()) => self.info(NoticeKind::Success, format!("{}페이지를 저장했습니다: {}", pages.len(), path.display())),
                                Err(e) => self.info(NoticeKind::Error, format!("{e:#}")),
                            }
                        }
                    }
                    Err(e) => self.info(NoticeKind::Error, format!("{e:#}")),
                }
            }
            Action::Select { idx, ctrl, shift } => {
                if shift {
                    let (a, b) = (self.anchor.min(idx), self.anchor.max(idx));
                    self.selected = (a..=b).collect();
                } else if ctrl {
                    if !self.selected.remove(&idx) {
                        self.selected.insert(idx);
                    }
                    self.anchor = idx;
                } else {
                    self.selected = [idx].into();
                    self.anchor = idx;
                }
                self.current = idx;
                self.scroll_to = Some(idx);
            }
            Action::SelectAll => {
                let n = self.page_sizes.len();
                self.selected = (0..n).collect();
            }
            Action::GoTo(i) => {
                let n = self.page_sizes.len();
                if n > 0 {
                    let i = i.min(n - 1);
                    self.current = i;
                    self.selected = [i].into();
                    self.anchor = i;
                    self.scroll_to = Some(i);
                }
            }
            Action::SetTool(t) => {
                if !self.commit_edit() {
                    return;
                }
                self.tool = if self.tool == t { Tool::Select } else { t };
                self.edit = None;
            }
            Action::StartEdit { page, span } => {
                if !self.commit_edit() {
                    return;
                }
                let s = self.spans_for(page).get(span).cloned();
                if let Some(s) = s {
                    let colors = self.sample_span_colors(page, &s);
                    let preview_bg = colors.map(|c| c.0).unwrap_or([1.0; 3]);
                    let rot = self.doc.as_ref().map(|d| d.page_rotation(page)).unwrap_or(0);
                    let inline = rot == 0 && s.base[1].abs() < 1e-3 && s.base[2].abs() < 1e-3 && s.base[0] > 0.0 && s.base[3] > 0.0;
                    let mut size = s.size();
                    let mut color = s.color;
                    let mut scan = None;
                    if s.invisible() {
                        // 스캔 글자: 페이지 그림에서 배경색·글자색을 뽑고, 글자 폭에 맞는 크기를 추정
                        let (bg, fg) = colors.unwrap_or(([1.0; 3], [0.0; 3]));
                        let face = self.scan_face_for(&s.text);
                        if let Some(f) = &face {
                            size = scan_size(&s, f);
                        }
                        color = fg;
                        scan = Some(ScanEdit { visible: true, bg, face });
                    }
                    self.edit = Some(EditState {
                        page,
                        anchor: (0.0, 0.0),
                        angle: 0.0,
                        is_new: false,
                        text: s.text.clone(),
                        original: s.text.clone(),
                        size,
                        color,
                        plan: None,
                        plan_key: String::new(),
                        unify_doc: false,
                        span: s,
                        focus_once: true,
                        scan,
                        inline,
                        preview_bg,
                    });
                }
            }
            Action::StartAdd { page, x, y } => {
                if !self.commit_edit() {
                    return;
                }
                // 가장 가까운 기존 텍스트의 글꼴·크기·색을 따름
                let near = self
                    .spans_for(page)
                    .iter()
                    .filter(|s| !s.invisible() && !s.text.trim().is_empty())
                    .min_by(|a, b| {
                        let da = (a.base[4] - x).hypot(a.base[5] - y);
                        let db = (b.base[4] - x).hypot(b.base[5] - y);
                        da.total_cmp(&db)
                    })
                    .cloned();
                let angle = self.doc.as_ref().map(|d| d.page_rotation(page) as f32).unwrap_or(0.0);
                let sub = self.substitute_face();
                let span = match near {
                    Some(n) => {
                        let mut sp = synthetic_span(&n.font_res, &n.font_name, &n.codes, n.color, n.size());
                        sp.source = n.source;
                        sp.font_id = n.font_id;
                        sp
                    }
                    None => synthetic_span(b"", &sub.as_ref().map(|f| f.ps_name.clone()).unwrap_or_default(), &[], [0.0; 3], 11.0),
                };
                let size = span.tfs;
                let color = span.color;
                self.edit = Some(EditState {
                    page,
                    anchor: (x, y),
                    angle,
                    is_new: true,
                    text: String::new(),
                    original: String::new(),
                    size,
                    color,
                    plan: None,
                    plan_key: String::new(),
                    unify_doc: false,
                    span,
                    focus_once: true,
                    scan: None,
                    inline: angle == 0.0,
                    preview_bg: [1.0; 3],
                });
            }
            Action::CancelEdit => self.edit = None,
            Action::ApplyEdit => {
                self.commit_edit();
            }
            Action::OcrDialog => {
                if self.doc.is_some() {
                    self.dialog = Dialog::Ocr { scope: if self.selected.len() > 1 { OcrScope::Selected } else { OcrScope::All }, skip_text: true };
                }
            }
            Action::OcrAll => {
                if self.commit_edit() {
                    self.start_ocr(ctx, OcrScope::All, true);
                }
            }
            Action::RunOcr { scope, skip_text } => {
                self.dialog = Dialog::None;
                self.start_ocr(ctx, scope, skip_text);
            }
            Action::FontDialog => {
                ctx.memory_mut(|m| m.data.insert_temp(Id::unique("font_list_scrolled"), false));
                if self.doc.is_some() {
                    self.dialog = Dialog::FontReplace { filter: String::new(), pick: None };
                }
            }
            Action::RunFontReplace(face) => {
                self.dialog = Dialog::None;
                self.start_font_replace(ctx, face);
            }
            Action::ToggleTheme => {
                self.p = if self.p.dark { Palette::light() } else { Palette::dark() };
                theme::apply(ctx, &self.p);
                self.settings.dark = Some(self.p.dark);
                self.settings.save();
            }
            Action::Find(dir) => {
                if !self.results.is_empty() {
                    let n = self.results.len() as i32;
                    self.result_idx = ((self.result_idx as i32 + dir).rem_euclid(n)) as usize;
                    let page = self.results[self.result_idx].0;
                    self.current = page;
                    self.scroll_to = Some(page);
                }
            }
            Action::Zoom(z) => {
                self.zoom = z.clamp(0.25, 4.0);
                self.fit_width = false;
            }
            Action::FitWidth => self.fit_width = true,
            Action::CloseDialog => self.dialog = Dialog::None,
            Action::CloseSave => {
                self.dialog = Dialog::None;
                let ok = match self.path.clone() {
                    Some(p) => self.save_to(&p),
                    None => self.save_as_dialog(),
                };
                if ok {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            Action::CloseDiscard => {
                self.dialog = Dialog::None;
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Action::CancelJob => {
                if let Some(j) = &self.job {
                    j.cancel.store(true, Ordering::Relaxed);
                }
            }
            Action::Hint(msg) => self.info(NoticeKind::Info, msg),
            Action::UpdateDialog => {
                self.dialog = Dialog::Update { source: self.settings.update_source.clone(), auto: self.settings.update_auto };
            }
            Action::CheckUpdate => self.check_update(ctx, true),
            Action::StartUpdate => {
                if self.dirty {
                    self.upd.err = Some("편집 중인 내용을 먼저 저장해 주세요 (Ctrl+S)".into());
                } else if let Some(info) = self.upd.info.clone()
                    && self.upd.progress.is_none()
                {
                    self.upd.err = None;
                    let (rx, prog) = update::download(info, ctx.clone());
                    self.upd.rx = Some(rx);
                    self.upd.progress = Some(prog);
                }
            }
            Action::SkipUpdate => {
                if let Some(i) = &self.upd.info {
                    self.settings.update_skip = i.version.clone();
                    self.settings.save();
                }
                self.upd.toast = false;
            }
            Action::DismissUpdate => self.upd.toast = false,
            Action::SaveUpdateSettings { source, auto } => {
                let changed = source.trim() != self.settings.update_source;
                self.settings.update_source = source.trim().to_string();
                self.settings.update_auto = auto;
                self.settings.save();
                if changed {
                    self.upd.info = None;
                    self.upd.latest = false;
                }
                self.dialog = Dialog::None;
            }
        }
    }

    fn insert_files(&mut self, paths: Vec<PathBuf>) {
        if self.doc.is_none() {
            return;
        }
        self.checkpoint();
        let mut at = self.selected.last().map(|i| i + 1).unwrap_or(self.page_sizes.len());
        let mut total = 0;
        for p in &paths {
            match PdfDoc::load(p).and_then(|o| self.doc.as_mut().unwrap().insert_document(at, o)) {
                Ok(n) => {
                    at += n;
                    total += n;
                }
                Err(e) => {
                    self.info(NoticeKind::Error, format!("{}: {e:#}", file_name(p)));
                }
            }
        }
        if total > 0 {
            self.edited();
            self.info(NoticeKind::Success, format!("{}개 파일에서 {total}페이지를 삽입했습니다", paths.len()));
        } else {
            self.undo.pop();
        }
    }

    fn update_plan(&mut self) {
        let Some(fonts) = self.fonts.clone() else { return };
        let sub = self.substitute_face();
        let Some(e) = &self.edit else { return };
        let scan_key = e.scan.as_ref().map(|s| format!("{}{:?}", s.visible, s.face.as_ref().map(|f| (&f.path, f.index))));
        let key = format!("{}\u{1}{:?}\u{1}{:?}", e.text, sub.as_ref().map(|f| &f.path), scan_key);
        if e.plan_key == key {
            return;
        }
        let page = e.page;
        let spans = self.spans_for(page).clone();
        let e = self.edit.as_mut().unwrap();
        let text: String = e.text.replace('\n', " ");
        e.plan = Some(if text.trim().is_empty() && !e.is_new {
            Ok(Planned { plan: Vec::new(), kind: PlanKind::Original, note: "글자를 지웠습니다".into(), substituted: String::new() })
        } else if text.trim().is_empty() {
            Err(String::new())
        } else if let Some(sc) = e.scan.as_ref().filter(|s| s.visible) {
            match &sc.face {
                None => Err("글꼴을 골라 주세요".into()),
                Some(face) => match crate::font::FontSource::load(face) {
                    Err(x) => Err(format!("{x:#}")),
                    Ok(src) => {
                        let miss: String = src.missing_chars(&text).into_iter().collect();
                        if miss.is_empty() {
                            Ok(Planned {
                                plan: textlayer::single_font_plan(face, &text),
                                kind: PlanKind::Scan,
                                note: format!("원래 글자 자리를 배경색으로 덮고 {}(으)로 씁니다", face.display),
                                substituted: String::new(),
                            })
                        } else {
                            Err(format!("{}에 없는 글자: {}", face.display, textlayer::show_chars(&miss)))
                        }
                    }
                },
            }
        } else {
            textlayer::plan_font(&spans, &e.span, &text, &fonts, sub.as_ref()).map_err(|x| format!("{x:#}"))
        });
        e.plan_key = key;
    }

    /// 고치던 글자를 바로 반영 (바뀐 게 없으면 그냥 닫음). 반영하지 못하면 false (편집 상태 유지)
    fn commit_edit(&mut self) -> bool {
        let Some(e) = &self.edit else { return true };
        let unchanged = !e.is_new && e.text == e.original && e.scan.is_none() && (e.size - e.span.size()).abs() < 0.01 && e.color == e.span.color;
        let empty_new = e.is_new && e.text.trim().is_empty();
        if unchanged || empty_new {
            self.edit = None;
            return true;
        }
        // 마지막 입력까지 글꼴 계획 반영
        self.update_plan();
        let Some(e) = &self.edit else { return true };
        match &e.plan {
            Some(Ok(_)) => {
                self.apply_edit();
                self.edit.is_none()
            }
            Some(Err(msg)) => {
                let msg = if msg.is_empty() { "고칠 내용을 입력하세요".to_string() } else { msg.clone() };
                self.info(NoticeKind::Error, format!("반영하지 못했습니다: {msg}"));
                false
            }
            None => {
                self.info(NoticeKind::Info, "글꼴 목록을 준비하는 중입니다. 잠시 후 다시 시도하세요.");
                false
            }
        }
    }

    fn apply_edit(&mut self) {
        let Some(e) = self.edit.take() else { return };
        let Some(Ok(planned)) = e.plan.clone() else {
            self.edit = Some(e);
            return;
        };
        let sub = self.substitute_face();
        self.checkpoint();
        let mut span = e.span.clone();
        if e.is_new {
            // 첫 줄 왼쪽 위 → 기준선
            let (s, c) = e.angle.to_radians().sin_cos();
            let lift = e.size * 0.85;
            span.base = [c, s, -s, c, e.anchor.0 + s * lift, e.anchor.1 - c * lift];
            span.tfs = e.size;
        }
        let fit = span.invisible();
        let scan_visible = e.scan.as_ref().filter(|s| s.visible).map(|s| s.bg);
        let mut edits = Vec::new();
        if e.is_new && e.text.contains('\n') {
            // 여러 줄: 줄마다 같은 글꼴 규칙으로 1.2배 줄 간격
            let fonts = self.fonts.clone();
            let page_spans = self.spans_for(e.page).clone();
            let (s, c) = e.angle.to_radians().sin_cos();
            for (k, line) in e.text.lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let Some(f) = &fonts else { break };
                let Ok(pl) = textlayer::plan_font(&page_spans, &e.span, line, f, sub.as_ref()) else { continue };
                let mut sp = span.clone();
                let d = e.size * 1.2 * k as f32;
                sp.base[4] += s * d;
                sp.base[5] -= c * d;
                edits.push(SpanEdit { span: sp, size: e.size, color: e.color, plan: pl.plan, fit_width: false, cover: None, tr: None });
            }
        } else {
            match scan_visible {
                Some(bg) => {
                    // 보이는 글자로: 장평·자간은 기본값, 원래 자리는 배경색으로 덮음
                    span.th = 1.0;
                    span.tc = 0.0;
                    span.tw = 0.0;
                    edits.push(SpanEdit { span, size: e.size, color: e.color, plan: planned.plan.clone(), fit_width: false, cover: Some(bg), tr: Some(0) });
                }
                None => edits.push(SpanEdit { span, size: e.size, color: e.color, plan: planned.plan.clone(), fit_width: fit, cover: None, tr: None }),
            }
        }
        let r = self.doc.as_mut().map(|d| textlayer::apply_edits(d, e.page, edits));
        match r {
            Some(Ok(())) => {
                if let Some(id) = self.doc.as_ref().and_then(|d| d.page_ids().get(e.page).copied()) {
                    self.thumbs.remove(&id);
                }
                self.edited();
                let kind_text = match planned.kind {
                    PlanKind::Original => "원본 글꼴 유지",
                    PlanKind::SameSystemFont => "PC의 같은 글꼴 사용",
                    PlanKind::Substitute => "일부 대체 글꼴 사용",
                    PlanKind::Scan => "스캔 글자 교체",
                };
                let _ = kind_text;
                self.info(NoticeKind::Success, format!("{} 완료 — {}", if e.is_new { "텍스트 추가" } else { "텍스트 수정" }, planned.note));
                if e.unify_doc
                    && planned.kind == PlanKind::Substitute
                    && let Some(face) = sub
                {
                    self.pending_unify = Some(face);
                }
            }
            Some(Err(err)) => {
                self.undo.pop();
                self.info(NoticeKind::Error, format!("수정 실패: {err:#}"));
            }
            None => {}
        }
    }

    // ------------------------------------------------------------ 백그라운드 작업

    /// OCR이 필요한 페이지인지: OCR 층이 없고, 글자가 전혀 없거나 페이지 절반 이상이 그림(스캔)인 경우
    fn needs_ocr(&mut self, page: usize) -> bool {
        let spans = self.spans_for(page);
        if spans.iter().any(|s| s.invisible() && !s.text.trim().is_empty()) {
            return false;
        }
        if !spans.iter().any(|s| !s.text.trim().is_empty()) {
            return true;
        }
        self.doc.as_ref().is_some_and(|d| textlayer::image_coverage(d, page) >= 0.5)
    }

    fn start_ocr(&mut self, ctx: &egui::Context, scope: OcrScope, skip_text: bool) {
        let Some(doc) = &self.doc else { return };
        if let Err(e) = ocr::engine_info() {
            self.info(NoticeKind::Error, format!("{e:#}"));
            return;
        }
        let n = doc.page_count();
        let mut pages: Vec<usize> = match scope {
            OcrScope::Current => vec![self.current],
            OcrScope::Selected => self.sel_vec(),
            OcrScope::All => (0..n).collect(),
        };
        if skip_text {
            let gen_pages = pages.clone();
            pages = gen_pages.into_iter().filter(|&p| self.needs_ocr(p)).collect();
        }
        if pages.is_empty() {
            self.info(NoticeKind::Info, "OCR할 페이지가 없습니다. 모든 페이지에 이미 OCR 글자가 있거나, 그림이 아닌 일반 글자 페이지입니다. 다시 인식하려면 페이지 ▾ > OCR 범위 지정…에서 건너뛰기를 끄세요.");
            return;
        }
        let bytes = self.bytes.clone();
        let sizes = self.page_sizes.clone();
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let total = pages.len();
            let max_dim = ocr::max_dimension().min(4200) as f32;
            for (k, &p) in pages.iter().enumerate() {
                if c2.load(Ordering::Relaxed) {
                    break;
                }
                let _ = tx.send(BgMsg::Progress(k, total, format!("{}페이지 인식 중", p + 1)));
                ctx.request_repaint();
                let (w, h) = sizes.get(p).copied().unwrap_or((595.0, 842.0));
                // 300dpi 기준, 엔진 최대 크기 이내
                let scale = (300.0 / 72.0f32).min(max_dim / w.max(h));
                let Some((iw, ih, rgba)) = crate::render::render_rgba(bytes.clone(), p, scale) else { continue };
                match ocr::recognize(&rgba, iw, ih) {
                    Ok(words) => {
                        let _ = tx.send(BgMsg::OcrPage(OcrPage { page: p, width: iw, height: ih, words }));
                    }
                    Err(e) => {
                        let _ = tx.send(BgMsg::Error(format!("{}페이지: {e:#}", p + 1)));
                        return;
                    }
                }
            }
            let _ = tx.send(BgMsg::OcrDone);
            ctx.request_repaint();
        });
        self.job = Some(BgJob { title: "OCR 텍스트 인식".into(), rx, progress: (0, 1), detail: String::new(), ocr_pages: Vec::new(), cancel });
    }

    fn start_font_replace(&mut self, ctx: &egui::Context, face: FaceRef) {
        let Some(doc) = self.doc.clone() else { return };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let name = face.display.clone();
        let fallback = self.fonts.as_ref().and_then(|f| f.default_substitute().cloned());
        std::thread::spawn(move || {
            let mut d = doc;
            let tx2 = tx.clone();
            let ctx2 = ctx.clone();
            let r = textlayer::replace_all_fonts(&mut d, &face, fallback.as_ref(), |p, n| {
                let _ = tx2.send(BgMsg::Progress(p, n, format!("{}페이지 처리 중", p + 1)));
                ctx2.request_repaint();
            });
            let _ = match r {
                Ok(st) => tx.send(BgMsg::FontDone(Box::new(d), st)),
                Err(e) => tx.send(BgMsg::Error(format!("{e:#}"))),
            };
            ctx.request_repaint();
        });
        self.job = Some(BgJob {
            title: format!("문서 전체 글꼴을 '{name}'(으)로 변경"),
            rx,
            progress: (0, 1),
            detail: String::new(),
            ocr_pages: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
    }

    fn poll_job(&mut self) {
        let Some(job) = &mut self.job else { return };
        let mut finished: Option<BgMsg> = None;
        while let Ok(m) = job.rx.try_recv() {
            match m {
                BgMsg::Progress(k, n, d) => {
                    job.progress = (k, n);
                    job.detail = d;
                }
                BgMsg::OcrPage(p) => job.ocr_pages.push(p),
                other => {
                    finished = Some(other);
                    break;
                }
            }
        }
        let Some(msg) = finished else { return };
        let job = self.job.take().unwrap();
        match msg {
            BgMsg::OcrDone => {
                let Some(face) = self.substitute_face() else {
                    self.info(NoticeKind::Error, "OCR 텍스트에 쓸 글꼴(맑은 고딕)을 찾을 수 없습니다");
                    return;
                };
                self.checkpoint();
                let mut words_total = 0;
                let mut pages = 0;
                let mut err = None;
                if let Some(doc) = &mut self.doc {
                    for p in &job.ocr_pages {
                        let words = ocr::to_pdf_words(doc, p);
                        words_total += words.len();
                        if words.is_empty() {
                            continue;
                        }
                        if let Err(e) = textlayer::add_ocr_layer(doc, p.page, &words, &face) {
                            err = Some(format!("{e:#}"));
                            break;
                        }
                        pages += 1;
                    }
                }
                if let Some(e) = err {
                    self.info(NoticeKind::Error, format!("OCR 결과 저장 실패: {e}"));
                }
                self.edited();
                self.show_ocr = true;
                let cancelled = if job.cancel.load(Ordering::Relaxed) { " (중간에 취소됨)" } else { "" };
                self.info(
                    NoticeKind::Success,
                    format!("OCR 완료{cancelled}: {pages}페이지, 단어 {words_total}개를 검색 가능한 투명 텍스트로 추가했습니다. 'OCR 레이어 보기'로 확인하세요."),
                );
            }
            BgMsg::FontDone(d, st) => {
                self.checkpoint();
                self.doc = Some(*d);
                self.thumbs.clear();
                self.pages_tex.clear();
                self.edited();
                let n = self.page_sizes.len();
                let scan_pages = (0..n).filter(|&p| self.doc.as_ref().is_some_and(|d| textlayer::image_coverage(d, p) >= 0.5)).count();
                let mut parts = vec![format!("텍스트 {}개 변경", st.done)];
                if st.mixed > 0 {
                    parts.push(format!("그중 {}개는 고른 글꼴에 없는 글자만 맑은 고딕 등 보조 글꼴로 채움", st.mixed));
                }
                if st.skipped > 0 {
                    parts.push(format!("{}개는 어떤 글꼴에도 없는 글자가 있어 원본 유지", st.skipped));
                }
                if st.unknown > 0 {
                    parts.push(format!("{}개는 글자 정보(코드표)가 없는 글꼴이라 바꿀 수 없음", st.unknown));
                }
                if scan_pages > 0 {
                    parts.push(format!("스캔(그림) 페이지 {scan_pages}쪽의 그림 속 글자는 바뀌지 않음"));
                }
                let kind = if st.skipped + st.unknown + scan_pages > 0 { NoticeKind::Info } else { NoticeKind::Success };
                self.info(kind, format!("글꼴 일괄 변경 완료: {}. OCR 투명 텍스트는 그대로 유지했습니다.", parts.join(", ")));
            }
            BgMsg::Error(e) => self.info(NoticeKind::Error, e),
            _ => {}
        }
    }

    fn poll_render(&mut self, ctx: &egui::Context) {
        let ids = self.doc.as_ref().map(|d| d.page_ids()).unwrap_or_default();
        while let Ok(Done { generation, key, scale, image }) = self.renderer.rx.try_recv() {
            if generation != self.generation {
                continue;
            }
            let (idx, thumb) = match key {
                RenderKey::Thumb(i) => (i, true),
                RenderKey::Page(i) => (i, false),
            };
            let Some(&id) = ids.get(idx) else { continue };
            let Some(img) = image else { continue };
            let tex = ctx.load_texture(format!("{}-{idx}-{thumb}", generation), img, TextureOptions::LINEAR);
            if thumb {
                self.thumbs.insert(id, (generation, tex));
            } else {
                self.pages_tex.insert(id, (generation, scale, tex));
            }
        }
    }

    fn request(&mut self, idx: usize, key: RenderKey, scale: f32) {
        let skey = (scale * 100.0).round() as u32;
        if self.pending.insert((self.generation, key, skey)) {
            self.renderer.submit(Job { generation: self.generation, bytes: self.bytes.clone(), page: idx, scale, key });
        }
    }

    fn update_search(&mut self) {
        let key = (self.search.trim().to_lowercase(), self.generation);
        if key == self.search_key {
            return;
        }
        self.search_key = key.clone();
        self.results.clear();
        self.result_idx = 0;
        if key.0.is_empty() {
            return;
        }
        let n = self.page_sizes.len();
        for p in 0..n {
            let spans = self.spans_for(p).clone();
            for (i, s) in spans.iter().enumerate() {
                if s.text.to_lowercase().contains(&key.0) {
                    self.results.push((p, i));
                }
            }
        }
        if let Some(&(p, _)) = self.results.iter().find(|(p, _)| *p >= self.current) {
            self.result_idx = self.results.iter().position(|r| r.0 == p).unwrap_or(0);
        }
    }
}

// ================================================================ 화면 그리기

impl eframe::App for App {
    fn ui(&mut self, root: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        if let Some(rx) = &self.font_rx
            && let Ok(idx) = rx.try_recv()
        {
            self.fonts = Some(Arc::new(idx));
            self.font_rx = None;
        }
        self.poll_render(&ctx);
        self.poll_job();
        self.poll_update(&ctx);
        if let Some(face) = self.pending_unify.take() {
            self.start_font_replace(&ctx, face);
        }
        self.update_plan();
        if self.search_open {
            self.update_search();
        }

        let mut actions: Vec<Action> = Vec::new();
        self.shortcuts(&ctx, &mut actions);
        self.close_guard(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            actions.push(Action::Files(dropped));
        }

        self.title_bar(root, &mut actions);
        self.command_bar(root, &mut actions);
        self.status_bar(root, &mut actions);
        if self.doc.is_some() {
            self.sidebar(root, &mut actions);
        }
        // 텍스트 수정·추가 도구를 켜면 패널을 계속 보여 줌 (글자를 누를 때마다 화면 폭이 바뀌지 않도록)
        if self.doc.is_some() && (self.edit.is_some() || self.tool != Tool::Select) {
            self.edit_panel(root, &mut actions);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.p.bg)).show(root, |ui| {
            self.content(ui, &mut actions);
        });
        self.dialogs(&ctx, &mut actions);
        self.job_overlay(&ctx, &mut actions);
        self.update_toast(&ctx, &mut actions);
        self.resize_edges(&ctx);
        self.drop_hint(&ctx);

        for a in actions {
            self.handle(&ctx, a);
        }
    }

    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        self.p.bg.to_normalized_gamma_f32()
    }
}

impl App {
    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let typing = ctx.egui_wants_keyboard_input();
        let has_doc = self.doc.is_some();
        ctx.input_mut(|i| {
            let c = Modifiers::COMMAND;
            let cs = Modifiers::COMMAND | Modifiers::SHIFT;
            if i.consume_key(c, Key::O) {
                actions.push(Action::Open);
            }
            if !has_doc {
                return;
            }
            if i.consume_key(cs, Key::S) {
                actions.push(Action::SaveAs);
            }
            if i.consume_key(c, Key::S) {
                actions.push(Action::Save);
            }
            if i.consume_key(c, Key::F) {
                self.search_open = true;
                self.search_focus = true;
            }
            if i.consume_key(Modifiers::NONE, Key::F3) || (self.search_open && i.consume_key(Modifiers::NONE, Key::Enter) && !typing) {
                actions.push(Action::Find(1));
            }
            if i.consume_key(Modifiers::SHIFT, Key::F3) {
                actions.push(Action::Find(-1));
            }
            if i.consume_key(c, Key::Plus) || i.consume_key(c, Key::Equals) {
                actions.push(Action::Zoom(self.zoom * 1.2));
            }
            if i.consume_key(c, Key::Minus) {
                actions.push(Action::Zoom(self.zoom / 1.2));
            }
            if i.consume_key(c, Key::Num0) {
                actions.push(Action::FitWidth);
            }
            let zd = i.zoom_delta();
            if zd != 1.0 {
                actions.push(Action::Zoom(self.zoom * zd));
            }
            if typing {
                return;
            }
            if i.consume_key(c, Key::Z) {
                actions.push(Action::Undo);
            }
            if i.consume_key(c, Key::Y) || i.consume_key(cs, Key::Z) {
                actions.push(Action::Redo);
            }
            if i.consume_key(c, Key::A) {
                actions.push(Action::SelectAll);
            }
            if i.consume_key(Modifiers::NONE, Key::Delete) {
                actions.push(Action::DeletePages);
            }
            if i.consume_key(c, Key::R) {
                actions.push(Action::Rotate(90));
            }
            if i.consume_key(cs, Key::R) {
                actions.push(Action::Rotate(-90));
            }
            if i.consume_key(Modifiers::NONE, Key::E) {
                actions.push(Action::SetTool(Tool::EditText));
            }
            if i.consume_key(Modifiers::NONE, Key::T) {
                actions.push(Action::SetTool(Tool::AddText));
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                if self.edit.is_some() {
                    actions.push(Action::CancelEdit);
                } else if self.tool != Tool::Select {
                    actions.push(Action::SetTool(self.tool));
                } else {
                    self.search_open = false;
                }
            }
            if i.consume_key(Modifiers::NONE, Key::PageDown) {
                actions.push(Action::GoTo(self.current + 1));
            }
            if i.consume_key(Modifiers::NONE, Key::PageUp) {
                actions.push(Action::GoTo(self.current.saturating_sub(1)));
            }
            if i.consume_key(Modifiers::NONE, Key::Home) {
                actions.push(Action::GoTo(0));
            }
            if i.consume_key(Modifiers::NONE, Key::End) {
                actions.push(Action::GoTo(usize::MAX));
            }
        });
    }

    fn close_guard(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.dirty && !self.allow_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.dialog = Dialog::ConfirmClose;
        }
    }

    // ---------------------------------------------------------- 제목 표시줄 (40px)

    fn title_bar(&mut self, root: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.p;
        egui::Panel::top("titlebar").exact_size(40.0).frame(egui::Frame::new().fill(p.surface_alt)).show(root, |ui| {
            let rect = ui.max_rect();
            // 창 끌기 / 두 번 클릭 최대화
            let drag = ui.interact(rect, Id::unique("title_drag"), Sense::click_and_drag());
            let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
            if drag.drag_started_by(egui::PointerButton::Primary) {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            }
            let painter = ui.painter();
            painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.border));
            // 로고 20px → DAKSLE 배지 → 앱 이름(13px, 보조색)
            let logo = Rect::from_min_size(pos2(rect.left() + 12.0, rect.center().y - 10.0), vec2(20.0, 20.0));
            kit::paint_logo(painter, logo);
            let badge_font = theme::semibold(T_CAPTION);
            let g = painter.layout_no_wrap("DAKSLE".into(), badge_font, BRAND);
            let badge = Rect::from_min_size(pos2(logo.right() + 8.0, rect.center().y - 11.0), vec2(g.size().x + 16.0, 22.0));
            painter.rect_filled(badge, CornerRadius::same(4), INK);
            painter.galley(pos2(badge.left() + 8.0, badge.center().y - g.size().y / 2.0), g, BRAND);
            let doc_name = self.path.as_ref().map(|p| file_name(p)).unwrap_or_default();
            let title = if doc_name.is_empty() {
                APP_NAME.to_string()
            } else {
                format!("{APP_NAME} — {doc_name}{}", if self.dirty { " •" } else { "" })
            };
            painter.text(pos2(badge.right() + 12.0, rect.center().y), Align2::LEFT_CENTER, title, theme::regular(13.0), p.muted);

            // 오른쪽: 테마 전환 + 창 버튼 3개 (46×40)
            let mut x = rect.right();
            let caption = |ui: &mut Ui, x: f32, glyph: char, fallback: &str, close: bool| -> egui::Response {
                let r = Rect::from_min_size(pos2(x - 46.0, rect.top()), vec2(46.0, 40.0));
                let resp = ui.interact(r, Id::unique(("cap", fallback)), Sense::click());
                let hovered = resp.hovered();
                let bg = if hovered {
                    if close { CLOSE_RED } else { p.hover }
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(r, CornerRadius::ZERO, bg);
                let fg = if hovered && close { Color32::WHITE } else { p.text };
                if icons_available() {
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, theme::icon_font(10.0), fg);
                } else {
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, fallback, theme::regular(T_BODY), fg);
                }
                resp
            };
            if caption(ui, x, icon::CLOSE, "✕", true).on_hover_text("닫기").clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            x -= 46.0;
            if caption(ui, x, if maximized { icon::RESTORE } else { icon::MAXIMIZE }, "□", false)
                .on_hover_text(if maximized { "이전 크기로 복원" } else { "최대화" })
                .clicked()
            {
                ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            }
            x -= 46.0;
            if caption(ui, x, icon::MINIMIZE, "—", false).on_hover_text("최소화").clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            x -= 46.0;
            let theme_rect = Rect::from_min_max(pos2(x - 260.0, rect.top() + 4.0), pos2(x - 8.0, rect.bottom() - 4.0));
            let new_ver = self.upd.info.as_ref().map(|i| i.version.clone());
            ui.scope_builder(egui::UiBuilder::new().max_rect(theme_rect).layout(Layout::right_to_left(Align::Center)), |ui| {
                let label = if p.dark { "밝은 화면" } else { "어두운 화면" };
                if kit::button(ui, &p, BtnKind::Subtle, Some(icon::THEME), label, true).clicked() {
                    actions.push(Action::ToggleTheme);
                }
                let (label, tip) = match &new_ver {
                    Some(v) => (format!("새 버전 v{v}"), "새 버전이 있습니다. 눌러서 업데이트".to_string()),
                    None => ("업데이트".to_string(), format!("지금 버전 v{} · 새 버전 확인과 업데이트 설정", update::CURRENT)),
                };
                let r = kit::button(ui, &p, BtnKind::Subtle, Some(icon::UPDATE), &label, true).on_hover_text(tip);
                if new_ver.is_some() {
                    // 새 버전 표시: 아이콘 옆 노란 점 (글자는 무채색 유지)
                    ui.painter().circle_filled(pos2(r.rect.left() + 8.0, r.rect.top() + 7.0), 3.5, BRAND);
                }
                if r.clicked() {
                    actions.push(Action::UpdateDialog);
                }
            });
        });
    }

    // ---------------------------------------------------------- 도구막대 (명령 모음)

    fn command_bar(&mut self, root: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.p;
        let has = self.doc.is_some();
        let editing_panel = self.edit.is_some();
        egui::Panel::top("commandbar")
            .exact_size(48.0)
            .frame(egui::Frame::new().fill(p.surface_alt).inner_margin(egui::Margin::symmetric(8, 8)))
            .show(root, |ui| {
                ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().bottom() + 7.5, Stroke::new(1.0, p.border));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if kit::button(ui, &p, BtnKind::Subtle, Some(icon::OPEN), "열기", true).on_hover_text("PDF 열기 (Ctrl+O)").clicked() {
                        actions.push(Action::Open);
                    }
                    // 주 버튼은 화면당 1개: 편집 창이 열려 있으면 '적용'이 주 버튼
                    let save_kind = if editing_panel || !self.dirty { BtnKind::Standard } else { BtnKind::Primary };
                    if kit::button(ui, &p, save_kind, Some(icon::SAVE), "저장", has).on_hover_text("저장 (Ctrl+S)").clicked() {
                        actions.push(Action::Save);
                    }
                    kit::separator_v(ui, &p);
                    if kit::button(ui, &p, BtnKind::Subtle, Some(icon::UNDO), "", !self.undo.is_empty()).on_hover_text("실행 취소 (Ctrl+Z)").clicked() {
                        actions.push(Action::Undo);
                    }
                    if kit::button(ui, &p, BtnKind::Subtle, Some(icon::REDO), "", !self.redo.is_empty()).on_hover_text("다시 실행 (Ctrl+Y)").clicked() {
                        actions.push(Action::Redo);
                    }
                    kit::separator_v(ui, &p);
                    ui.add_enabled_ui(has, |ui| {
                        if kit::toggle_button(ui, &p, icon::EDIT, "텍스트 수정", self.tool == Tool::EditText)
                            .on_hover_text("기존 글자(OCR 텍스트 포함)를 눌러 수정합니다. 원본 글꼴을 따라갑니다 (E)")
                            .clicked()
                        {
                            actions.push(Action::SetTool(Tool::EditText));
                        }
                        if kit::toggle_button(ui, &p, icon::TEXT, "텍스트 추가", self.tool == Tool::AddText)
                            .on_hover_text("페이지를 눌러 텍스트를 넣습니다. 가까운 글자의 글꼴을 따릅니다 (T)")
                            .clicked()
                        {
                            actions.push(Action::SetTool(Tool::AddText));
                        }
                        if kit::toggle_button(ui, &p, icon::SEARCH, "찾기", self.search_open).on_hover_text("찾기 (Ctrl+F)").clicked() {
                            self.search_open = !self.search_open;
                            self.search_focus = self.search_open;
                        }
                    });
                    kit::separator_v(ui, &p);
                    if kit::button(ui, &p, BtnKind::Subtle, Some(icon::SCAN), "OCR", has && self.job.is_none())
                        .on_hover_text("전체 페이지 글자 인식 (이미 글자가 있는 페이지는 건너뜀, PC 안에서만 처리)")
                        .clicked()
                    {
                        actions.push(Action::OcrAll);
                    }
                    if kit::toggle_button(ui, &p, icon::LAYER, "OCR 레이어 보기", self.show_ocr).on_hover_text("보이지 않는 OCR 텍스트 위치를 표시").clicked() {
                        self.show_ocr = !self.show_ocr;
                    }
                    if kit::button(ui, &p, BtnKind::Subtle, Some(icon::FONT), "글꼴 일괄 변경", has && self.job.is_none())
                        .on_hover_text("문서 전체 텍스트를 대체 글꼴 하나로 통일")
                        .clicked()
                    {
                        actions.push(Action::FontDialog);
                    }
                    kit::separator_v(ui, &p);
                    // 페이지 메뉴
                    ui.add_enabled_ui(has, |ui| {
                        let resp = kit::button(ui, &p, BtnKind::Subtle, Some(icon::ADD), "페이지 ▾", has);
                        egui::Popup::menu(&resp).show(|ui| {
                            ui.set_min_width(220.0);
                            page_menu(ui, &p, actions);
                        });
                    });
                });
            });

        // 찾기 줄
        if self.search_open && has {
            egui::Panel::top("searchbar")
                .exact_size(48.0)
                .frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(16, 8)))
                .show(root, |ui| {
                    ui.horizontal_centered(|ui| {
                        let r = kit::text_input(ui, &p, &mut self.search, "문서에서 찾기 (OCR 텍스트 포함)", 320.0, false);
                        if self.search_focus {
                            r.request_focus();
                            self.search_focus = false;
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            actions.push(Action::Find(if ui.input(|i| i.modifiers.shift) { -1 } else { 1 }));
                            r.request_focus();
                        }
                        let count = if self.results.is_empty() {
                            if self.search.trim().is_empty() { String::new() } else { "결과 없음".into() }
                        } else {
                            format!("{} / {}", self.result_idx + 1, self.results.len())
                        };
                        kit::caption(ui, &p, &count);
                        if kit::button(ui, &p, BtnKind::Subtle, Some(icon::PREV), "", !self.results.is_empty()).on_hover_text("이전 (Shift+F3)").clicked() {
                            actions.push(Action::Find(-1));
                        }
                        if kit::button(ui, &p, BtnKind::Subtle, Some(icon::NEXT), "", !self.results.is_empty()).on_hover_text("다음 (F3)").clicked() {
                            actions.push(Action::Find(1));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if kit::button(ui, &p, BtnKind::Subtle, Some(icon::CLOSE), "", true).on_hover_text("찾기 닫기 (Esc)").clicked() {
                                self.search_open = false;
                            }
                        });
                    });
                    ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().bottom() + 7.5, Stroke::new(1.0, p.border));
                });
        }
    }

    // ---------------------------------------------------------- 상태 표시줄

    fn status_bar(&mut self, root: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.p;
        egui::Panel::bottom("status")
            .exact_size(32.0)
            .frame(egui::Frame::new().fill(p.surface_alt).inner_margin(egui::Margin::symmetric(16, 0)))
            .show(root, |ui| {
                ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().top() - 0.5, Stroke::new(1.0, p.border));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    let state = if self.job.is_some() {
                        "작업 중"
                    } else if self.fonts.is_none() {
                        "글꼴 목록 준비 중"
                    } else {
                        "준비됨"
                    };
                    kit::caption(ui, &p, state);
                    if let Some(d) = &self.doc {
                        kit::caption(ui, &p, &format!("{} / {} 페이지", self.current + 1, d.page_count()));
                        if self.selected.len() > 1 {
                            kit::caption(ui, &p, &format!("{}페이지 선택", self.selected.len()));
                        }
                        let mode = match self.tool {
                            Tool::Select => "",
                            Tool::EditText => "텍스트 수정 모드 — 고칠 글자를 누르세요",
                            Tool::AddText => "텍스트 추가 모드 — 넣을 위치를 누르세요",
                        };
                        if !mode.is_empty() {
                            ui.label(egui::RichText::new(mode).font(theme::regular(T_CAPTION)).color(p.accent_ink));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        kit::caption(ui, &p, &format!("DAKSLE {APP_NAME} v{VERSION}"));
                        if self.doc.is_some() {
                            ui.add_space(12.0);
                            let small = |ui: &mut Ui, ic: char, tip: &str| -> bool {
                                let text = if icons_available() {
                                    egui::RichText::new(ic.to_string()).font(theme::icon_font(12.0))
                                } else {
                                    egui::RichText::new(icon::fallback(ic)).font(theme::regular(T_CAPTION))
                                };
                                ui.add(egui::Button::new(text).frame(false).min_size(vec2(24.0, 24.0))).on_hover_text(tip).clicked()
                            };
                            if small(ui, icon::FIT, "너비 맞춤 (Ctrl+0)") {
                                actions.push(Action::FitWidth);
                            }
                            if small(ui, icon::ZOOM_IN, "확대 (Ctrl++)") {
                                actions.push(Action::Zoom(self.zoom * 1.2));
                            }
                            let mut z = self.zoom * 100.0;
                            let resp = ui.add_sized([120.0, 20.0], egui::Slider::new(&mut z, 25.0..=400.0).show_value(false));
                            if resp.changed() {
                                actions.push(Action::Zoom(z / 100.0));
                            }
                            if small(ui, icon::ZOOM_OUT, "축소 (Ctrl+-)") {
                                actions.push(Action::Zoom(self.zoom / 1.2));
                            }
                            kit::caption(ui, &p, &format!("{:.0}%", self.zoom * 100.0));
                        }
                    });
                });
            });
    }

    // ---------------------------------------------------------- 사이드바 (페이지 썸네일)

    fn sidebar(&mut self, root: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.p;
        let n = self.page_sizes.len();
        egui::Panel::left("pages")
            .exact_size(196.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.surface_alt).inner_margin(egui::Margin { left: 8, right: 8, top: 12, bottom: 8 }))
            .show(root, |ui| {
                ui.painter().vline(ui.max_rect().right() + 7.5, ui.max_rect().y_range().expand(20.0), Stroke::new(1.0, p.border));
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    kit::caption(ui, &p, &format!("페이지 {n}"));
                });
                ui.add_space(4.0);
                let ppp = ui.ctx().pixels_per_point();
                let scroll_target = self.scroll_to;
                egui::ScrollArea::vertical().id_salt("thumbs").auto_shrink([false, false]).show_rows(ui, THUMB_ROW, n, |ui, range| {
                    let ids = self.doc.as_ref().map(|d| d.page_ids()).unwrap_or_default();
                    for i in range {
                        let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), THUMB_ROW - 8.0), Sense::click_and_drag());
                        let selected = self.selected.contains(&i);
                        kit::paint_selection(ui, &p, row, selected, resp.hovered());
                        // 썸네일 상자
                        let (w, h) = self.page_sizes[i];
                        let box_h = THUMB_ROW - 44.0;
                        let s = (THUMB_W / w).min(box_h / h);
                        let img = Rect::from_center_size(pos2(row.center().x, row.top() + 12.0 + box_h / 2.0), vec2(w * s, h * s));
                        ui.painter().rect_filled(img.translate(vec2(0.0, 1.0)), CornerRadius::same(2), Color32::from_black_alpha(18));
                        ui.painter().rect_filled(img, CornerRadius::ZERO, Color32::WHITE);
                        let id = ids.get(i).copied();
                        let mut need = true;
                        if let Some(id) = id
                            && let Some((g, tex)) = self.thumbs.get(&id)
                        {
                            ui.painter().image(tex.id(), img, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
                            need = *g != self.generation;
                        }
                        if need {
                            self.request(i, RenderKey::Thumb(i), s * ppp);
                        }
                        ui.painter().rect_stroke(img, CornerRadius::ZERO, Stroke::new(1.0, p.border), StrokeKind::Outside);
                        let font = if selected { theme::semibold(T_CAPTION) } else { theme::regular(T_CAPTION) };
                        ui.painter().text(pos2(row.center().x, row.bottom() - 14.0), Align2::CENTER_CENTER, format!("{}", i + 1), font, if selected { p.text } else { p.muted });

                        if resp.clicked() {
                            let m = ui.input(|i| i.modifiers);
                            actions.push(Action::Select { idx: i, ctrl: m.command, shift: m.shift });
                        }
                        resp.dnd_set_drag_payload(i);
                        if let Some(from) = resp.dnd_hover_payload::<usize>() {
                            let y = if ui.input(|inp| inp.pointer.hover_pos()).is_some_and(|pp| pp.y > row.center().y) { row.bottom() } else { row.top() };
                            ui.painter().hline(row.x_range(), y, Stroke::new(3.0, p.select_bar));
                            let _ = from;
                        }
                        if let Some(from) = resp.dnd_release_payload::<usize>() {
                            let below = ui.input(|inp| inp.pointer.interact_pos()).is_some_and(|pp| pp.y > row.center().y);
                            actions.push(Action::MovePageTo(*from, if below { i + 1 } else { i }));
                        }
                        resp.context_menu(|ui| {
                            if !self.selected.contains(&i) {
                                actions.push(Action::Select { idx: i, ctrl: false, shift: false });
                            }
                            ui.set_min_width(220.0);
                            page_menu(ui, &p, actions);
                        });
                        if scroll_target == Some(i) {
                            ui.scroll_to_rect(row, None);
                        }
                    }
                });
            });
    }

    // ---------------------------------------------------------- 본문 (페이지 보기)

    fn content(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.p;
        if let Some((kind, msg)) = self.notice.clone() {
            egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 24, top: 16, bottom: 0 }).show(ui, |ui| {
                if kit::notice(ui, &p, kind, &msg, true) {
                    self.notice = None;
                }
            });
        }
        if self.doc.is_none() {
            self.empty_state(ui, actions);
            return;
        }
        let n = self.page_sizes.len();
        let avail = ui.available_size();
        if self.fit_width {
            let maxw = self.page_sizes.iter().map(|s| s.0).fold(1.0, f32::max);
            self.zoom = ((avail.x - 64.0) / (maxw * PT_PX)).clamp(0.25, 4.0);
        }
        let z = self.zoom * PT_PX;
        let ppp = ui.ctx().pixels_per_point();
        let mut tops = Vec::with_capacity(n);
        let mut y = 24.0;
        let mut maxw: f32 = 0.0;
        for &(w, h) in &self.page_sizes {
            tops.push(y);
            y += h * z + PAGE_GAP;
            maxw = maxw.max(w * z);
        }
        let total = vec2(maxw.max(avail.x - 16.0) + 48.0, y + 8.0);
        let scroll_to = self.scroll_to.take();
        let tool = self.tool;
        let out = egui::ScrollArea::both().id_salt("pages_view").auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
            let origin = ui.min_rect().min;
            let (_, bg) = ui.allocate_exact_size(total, Sense::click());
            let ids = self.doc.as_ref().map(|d| d.page_ids()).unwrap_or_default();
            let mut visible: Vec<usize> = Vec::new();
            let mut center_page = self.current;
            let mid = viewport.center().y;
            let mut best = f32::MAX;
            for i in 0..n {
                let (w, h) = self.page_sizes[i];
                let r = Rect::from_min_size(pos2(origin.x + (total.x - w * z) / 2.0, origin.y + tops[i]), vec2(w * z, h * z));
                let vr = r.translate(-origin.to_vec2());
                if scroll_to == Some(i) {
                    ui.scroll_to_rect(r.with_max_y(r.top() + 1.0).expand(16.0), Some(Align::TOP));
                }
                let d = (vr.center().y - mid).abs().min((vr.top() - mid).abs()).min((vr.bottom() - mid).abs());
                if vr.top() <= mid && vr.bottom() >= mid {
                    center_page = i;
                    best = 0.0;
                } else if d < best {
                    best = d;
                    center_page = i;
                }
                if !vr.intersects(viewport.expand(200.0)) {
                    continue;
                }
                visible.push(i);
                // 페이지 그림자 + 흰 판
                ui.painter().rect_filled(r.translate(vec2(0.0, 2.0)).expand(1.0), CornerRadius::same(2), Color32::from_black_alpha(if p.dark { 80 } else { 22 }));
                ui.painter().rect_filled(r, CornerRadius::ZERO, Color32::WHITE);
                let scale = z * ppp;
                let mut need = true;
                if let Some(id) = ids.get(i)
                    && let Some((g, sc, tex)) = self.pages_tex.get(id)
                {
                    ui.painter().image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
                    need = *g != self.generation || (sc - scale).abs() / scale > 0.05;
                }
                if need {
                    self.request(i, RenderKey::Page(i), scale);
                }
                ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, p.border), StrokeKind::Outside);
                self.page_overlay(ui, i, r, &bg, tool, actions);
            }
            // 화면 밖 페이지 텍스처 정리 (메모리)
            let keep: HashSet<ObjectId> = visible.iter().filter_map(|i| ids.get(*i).copied()).collect();
            if self.pages_tex.len() > keep.len() + 6 {
                self.pages_tex.retain(|id, _| keep.contains(id));
            }
            center_page
        });
        if self.scroll_to.is_none() && scroll_to.is_none() {
            self.current = out.inner;
        }
        let _ = actions;
    }

    fn page_overlay(&mut self, ui: &mut Ui, page: usize, r: Rect, bg: &egui::Response, tool: Tool, actions: &mut Vec<Action>) {
        let p = self.p;
        let Some(doc) = &self.doc else { return };
        let geom = doc.geom(page);
        let to_screen = move |x: f32, y: f32| -> Pos2 {
            let (u, v) = geom.pdf_to_view(x, y);
            pos2(r.left() + u * r.width(), r.top() + v * r.height())
        };
        let need_spans = tool == Tool::EditText || self.show_ocr || (self.search_open && self.results.iter().any(|x| x.0 == page)) || self.edit.as_ref().is_some_and(|e| e.page == page);
        if !need_spans && tool != Tool::AddText {
            return;
        }
        let spans = self.spans_for(page).clone();
        let quad_shape = |s: &TextSpan, fill: Color32, stroke: Stroke| -> egui::Shape {
            let q = s.quad();
            let pts: Vec<Pos2> = q.iter().map(|(x, y)| to_screen(*x, *y)).collect();
            egui::Shape::convex_polygon(pts, fill, stroke)
        };
        // OCR 레이어 표시
        if self.show_ocr {
            for s in spans.iter().filter(|s| s.invisible() && !s.text.trim().is_empty()) {
                ui.painter().add(quad_shape(s, Color32::from_rgba_unmultiplied(0xFF, 0xD6, 0x0A, 28), Stroke::new(1.0, p.focus)));
                // 인식된 글자를 상자 안에 표시 (황토색 — 흰 바탕 명암비 확보)
                let q = s.quad();
                let a = to_screen(q[0].0, q[0].1);
                let d = to_screen(q[3].0, q[3].1);
                let h = (d - a).length();
                if h > 7.0 && geom.rot == 0 && s.base[1].abs() < 1e-3 {
                    let rect = Rect::from_two_pos(a, to_screen(q[2].0, q[2].1));
                    ui.painter().with_clip_rect(rect).text(
                        pos2(rect.left() + 2.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        &s.text,
                        theme::regular((h * 0.7).clamp(8.0, 28.0)),
                        crate::theme::Palette::light().accent_ink,
                    );
                }
            }
        }
        // 찾기 결과
        if self.search_open {
            for (k, (pg, si)) in self.results.iter().enumerate() {
                if *pg != page {
                    continue;
                }
                if let Some(s) = spans.get(*si) {
                    let cur = k == self.result_idx;
                    let c = if cur { Color32::from_rgba_unmultiplied(0xFF, 0xD6, 0x0A, 130) } else { FIND_SOFT.gamma_multiply(0.55) };
                    ui.painter().add(quad_shape(s, c, Stroke::NONE));
                }
            }
        }
        // 편집 중인 글자
        if let Some(e) = &self.edit
            && e.page == page
            && !e.is_new
        {
            ui.painter().add(quad_shape(&e.span, Color32::TRANSPARENT, Stroke::new(2.0, p.focus)));
        }
        if let Some(e) = &self.edit
            && e.page == page
            && e.is_new
        {
            let pt = to_screen(e.anchor.0, e.anchor.1);
            ui.painter().line_segment([pt, pt + vec2(0.0, e.size * self.zoom * PT_PX)], Stroke::new(2.0, p.focus));
        }

        self.inline_editor(ui, page, r, actions);

        let hover = ui.input(|i| i.pointer.hover_pos()).filter(|hp| r.contains(*hp) && bg.hovered());
        let Some(hp) = hover else { return };
        let (u, v) = ((hp.x - r.left()) / r.width(), (hp.y - r.top()) / r.height());
        let (x, y) = geom.view_to_pdf(u, v);
        match tool {
            Tool::EditText => {
                let hit = spans
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| !s.text.trim().is_empty() && s.contains(x, y))
                    .min_by(|a, b| {
                        let aa = a.1.bbox();
                        let bb = b.1.bbox();
                        ((aa[2] - aa[0]) * (aa[3] - aa[1])).total_cmp(&((bb[2] - bb[0]) * (bb[3] - bb[1])))
                    });
                if let Some((si, s)) = hit {
                    ui.ctx().set_cursor_icon(CursorIcon::Text);
                    ui.painter().add(quad_shape(s, Color32::from_rgba_unmultiplied(0xFF, 0xD6, 0x0A, 40), Stroke::new(1.0, p.focus)));
                    let tip = format!(
                        "{}{} · {:.1}pt{}",
                        s.font_name,
                        if s.font_subset { " (서브셋)" } else { "" },
                        s.size(),
                        if s.invisible() { " · OCR 투명 텍스트" } else { "" }
                    );
                    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), Id::unique("span_tip"), egui::PopupAnchor::Position(hp + vec2(12.0, 20.0))).show(|ui| {
                        ui.label(egui::RichText::new(tip).font(theme::regular(T_CAPTION)));
                    });
                    let same = self.edit.as_ref().is_some_and(|e| {
                        e.page == page && !e.is_new && e.span.source == s.source && e.span.ops.first().map(|o| o.index) == s.ops.first().map(|o| o.index)
                    });
                    if bg.clicked() && !same {
                        actions.push(Action::StartEdit { page, span: si });
                    }
                } else if bg.clicked() && self.edit.is_some() {
                    actions.push(Action::ApplyEdit);
                } else if bg.clicked() && self.needs_ocr(page) {
                    actions.push(Action::Hint("이 부분은 그림(스캔) 속 글자입니다. 위쪽 OCR을 먼저 누르면 고칠 수 있습니다.".into()));
                }
            }
            Tool::AddText => {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                if bg.clicked() {
                    actions.push(Action::StartAdd { page, x, y });
                }
            }
            Tool::Select => {
                if bg.clicked() && page != self.current {
                    self.current = page;
                    self.selected = [page].into();
                }
            }
        }
    }

    /// 페이지 위에서 바로 입력하는 편집 상자 (원래 글자를 가리고 그 자리에 미리보기)
    fn inline_editor(&mut self, ui: &mut Ui, page: usize, r: Rect, actions: &mut Vec<Action>) {
        let p = self.p;
        let Some(doc) = &self.doc else { return };
        let geom = doc.geom(page);
        let Some(e) = self.edit.as_mut() else { return };
        if e.page != page || !e.inline {
            return;
        }
        let to_screen = |x: f32, y: f32| -> Pos2 {
            let (u, v) = geom.pdf_to_view(x, y);
            pos2(r.left() + u * r.width(), r.top() + v * r.height())
        };
        let px_per_pt = r.width() / (geom.bbox[2] - geom.bbox[0]).max(1.0);
        let font_px = (e.size * px_per_pt).max(6.0);
        let font = egui::FontId::proportional(font_px);
        let color = Color32::from_rgb((e.color[0] * 255.0) as u8, (e.color[1] * 255.0) as u8, (e.color[2] * 255.0) as u8);
        let (top_left, orig_w) = if e.is_new {
            (to_screen(e.anchor.0, e.anchor.1), 0.0)
        } else {
            let q = e.span.cover_quad(0.0, 0.0);
            let a = to_screen(q[3].0, q[3].1);
            let b = to_screen(q[1].0, q[1].1);
            (pos2(a.x.min(b.x), a.y.min(b.y)), (b.x - a.x).abs())
        };
        let lines = e.text.lines().count().max(1) as f32;
        let text_w = e
            .text
            .lines()
            .map(|l| ui.painter().layout_no_wrap(l.to_string(), font.clone(), color).size().x)
            .fold(0.0f32, f32::max);
        let w = orig_w.max(text_w + font_px).max(font_px * 4.0);
        let h = font_px * 1.25 * lines;
        let rect = Rect::from_min_size(top_left - vec2(1.0, font_px * 0.08), vec2(w + 2.0, h + font_px * 0.16));
        // 원래 글자 가리기 + 테두리
        let bg = Color32::from_rgb((e.preview_bg[0] * 255.0) as u8, (e.preview_bg[1] * 255.0) as u8, (e.preview_bg[2] * 255.0) as u8);
        let cover = if e.is_new { rect } else { rect.union(Rect::from_min_size(top_left, vec2(orig_w, h))) };
        ui.painter().rect_filled(cover.expand(1.0), CornerRadius::same(2), bg);
        ui.painter().rect_stroke(cover.expand(2.0), CornerRadius::same(2), Stroke::new(1.5, p.focus), egui::StrokeKind::Outside);
        let te = if e.is_new { egui::TextEdit::multiline(&mut e.text) } else { egui::TextEdit::singleline(&mut e.text) }
            .font(font)
            .text_color(color)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(w)
            .id(Id::unique(("inline_edit", page)));
        let resp = ui.put(rect, te);
        if e.focus_once {
            resp.request_focus();
            e.focus_once = false;
        }
        if !e.is_new && resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            actions.push(Action::ApplyEdit);
        }
    }

    fn empty_state(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.p;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 140.0).max(24.0));
            let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            kit::paint_logo(ui.painter(), r);
            ui.add_space(16.0);
            ui.label(egui::RichText::new("PDF 파일을 여세요").font(theme::semibold(theme::T_TITLE)).color(p.text));
            ui.add_space(8.0);
            ui.label(egui::RichText::new("파일을 이 창으로 끌어다 놓거나, 아래 버튼을 누르세요").color(p.muted));
            ui.add_space(24.0);
            if kit::button(ui, &p, BtnKind::Primary, Some(icon::OPEN), "PDF 열기", true).clicked() {
                actions.push(Action::Open);
            }
            ui.add_space(32.0);
            kit::card(&p).show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.vertical(|ui| {
                    kit::lead(ui, &p, "할 수 있는 일");
                    ui.add_space(8.0);
                    for line in [
                        "텍스트 수정 — 원본 글꼴·크기·색·위치를 그대로 따라갑니다",
                        "OCR — 스캔 PDF를 PC 안에서 인식해 검색 가능한 문서로 (한글·영문)",
                        "기존 OCR 텍스트 유지·검색·수정",
                        "글꼴 일괄 변경 — 문서 전체를 대체 글꼴 하나로 통일",
                        "페이지 병합·추출·회전·삭제·순서 변경",
                    ] {
                        ui.label(egui::RichText::new(format!("·  {line}")).color(p.text));
                    }
                });
            });
        });
    }

    // ---------------------------------------------------------- 오른쪽 편집 창

    fn edit_panel(&mut self, root: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.p;
        let subs: Vec<FaceRef> = self.fonts.as_ref().map(|f| f.faces.clone()).unwrap_or_default();
        let cur_sub = self.substitute_face();
        let mut new_sub: Option<FaceRef> = None;
        egui::Panel::right("edit")
            .exact_size(340.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.surface).inner_margin(24))
            .show(root, |ui| {
                ui.painter().vline(ui.max_rect().left() - 24.5, ui.max_rect().y_range().expand(30.0), Stroke::new(1.0, p.border));
                let tool = self.tool;
                let Some(e) = self.edit.as_mut() else {
                    let (title, lines): (&str, &[&str]) = if tool == Tool::AddText {
                        ("텍스트 추가", &["글자를 넣을 자리를 클릭하고 바로 입력하세요.", "다른 곳을 클릭하면 바로 반영됩니다. 취소는 Esc."])
                    } else {
                        ("텍스트 수정", &["고칠 글자를 클릭하고 그 자리에서 바로 고치세요.", "Enter를 누르거나 다른 곳을 클릭하면 바로 반영됩니다. 취소는 Esc.", "스캔 PDF는 먼저 OCR을 누르세요."])
                    };
                    ui.label(egui::RichText::new(title).font(theme::semibold(theme::T_SUBTITLE)));
                    ui.add_space(16.0);
                    for l in lines {
                        ui.add(egui::Label::new(egui::RichText::new(*l).color(p.muted)).wrap());
                        ui.add_space(8.0);
                    }
                    return;
                };
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.label(egui::RichText::new(if e.is_new { "텍스트 추가" } else { "텍스트 수정" }).font(theme::semibold(theme::T_SUBTITLE)));
                ui.add_space(4.0);
                kit::caption(ui, &p, &format!("{}페이지", e.page + 1));
                ui.add_space(16.0);

                // 원본 서식
                kit::caption(ui, &p, if e.is_new { "따라갈 글꼴 (가장 가까운 글자)" } else { "원본 서식" });
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    let name = if e.scan.is_some() {
                        "스캔 이미지 글자 (OCR 인식)"
                    } else if e.span.font_name.is_empty() {
                        "-"
                    } else {
                        &e.span.font_name
                    };
                    ui.label(egui::RichText::new(name).font(theme::semibold(T_BODY)));
                });
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    if e.scan.is_some() {
                    } else if e.span.font_embedded {
                        kit::tag(ui, &p, TagKind::Neutral, if e.span.font_subset { "PDF 내장 · 서브셋" } else { "PDF 내장" });
                    } else if !e.span.font_name.is_empty() && !e.is_new {
                        kit::tag(ui, &p, TagKind::Neutral, "PDF 미내장");
                    }
                    if e.span.invisible() {
                        kit::tag(ui, &p, TagKind::Progress, "OCR 투명 텍스트");
                    }
                });
                ui.add_space(16.0);
                if let Some(sc) = e.scan.as_mut() {
                    kit::notice(ui, &p, NoticeKind::Info, "스캔 이미지의 글자입니다. 원래 글자 자리를 배경색으로 덮고, 새 글자를 화면에 보이게 씁니다. 검색·복사도 새 글자로 됩니다.", false);
                    ui.add_space(8.0);
                    ui.checkbox(&mut sc.visible, "화면에 보이는 글자도 바꾸기");
                    if !sc.visible {
                        kit::caption(ui, &p, "끄면 검색용 투명 글자만 바뀌고 화면은 그대로입니다.");
                    }
                    if sc.visible {
                        ui.add_space(8.0);
                        kit::caption(ui, &p, "글꼴");
                        let label = sc.face.as_ref().map(|f| f.display.clone()).unwrap_or("-".into());
                        egui::ComboBox::from_id_salt("scan_font").width(ui.available_width() - 8.0).selected_text(label).height(320.0).show_ui(ui, |ui| {
                            for f in subs.iter().filter(|f| !f.display.is_empty()) {
                                if ui.selectable_label(sc.face.as_ref() == Some(f), &f.display).clicked() {
                                    sc.face = Some(f.clone());
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            kit::caption(ui, &p, "덮을 배경색");
                            let r = ui.color_edit_button_rgb(&mut sc.bg);
                            ui.painter().rect_stroke(r.rect, CornerRadius::same(2), Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                            let [r_, g_, b_] = sc.bg.map(|v| (v * 255.0).round() as u8);
                            kit::caption(ui, &p, &format!("#{r_:02X}{g_:02X}{b_:02X} (자동 추출)"));
                        });
                    }
                    ui.add_space(16.0);
                }

                kit::caption(ui, &p, "내용");
                let multiline = e.is_new;
                let r = kit::text_input(ui, &p, &mut e.text, if e.is_new { "넣을 텍스트" } else { "" }, ui.available_width(), multiline);
                if e.focus_once && !e.inline {
                    r.request_focus();
                    e.focus_once = false;
                }
                if !multiline && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    actions.push(Action::ApplyEdit);
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    kit::caption(ui, &p, "크기");
                    ui.add(egui::DragValue::new(&mut e.size).range(1.0..=400.0).speed(0.1).suffix(" pt").max_decimals(1));
                    ui.add_space(16.0);
                    kit::caption(ui, &p, "색");
                    ui.color_edit_button_rgb(&mut e.color);
                });
                ui.add_space(16.0);

                // 글꼴 결정 결과
                kit::caption(ui, &p, "적용될 글꼴");
                ui.add_space(4.0);
                match &e.plan {
                    None => {
                        kit::caption(ui, &p, "글꼴 목록을 준비하는 중…");
                    }
                    Some(Err(msg)) if msg.is_empty() => {
                        kit::caption(ui, &p, "텍스트를 입력하세요");
                    }
                    Some(Err(msg)) => {
                        kit::notice(ui, &p, NoticeKind::Error, msg, false);
                    }
                    Some(Ok(pl)) => {
                        let (k, t) = match pl.kind {
                            PlanKind::Original => (TagKind::Success, "원본 글꼴 그대로"),
                            PlanKind::SameSystemFont => (TagKind::Success, "PC의 같은 글꼴"),
                            PlanKind::Substitute => (TagKind::Progress, "일부 대체 글꼴"),
                            PlanKind::Scan => (TagKind::Success, "스캔 글자 교체"),
                        };
                        kit::tag(ui, &p, k, t);
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(egui::RichText::new(&pl.note).font(theme::regular(T_CAPTION)).color(p.muted)).wrap());
                        if pl.kind == PlanKind::Substitute {
                            ui.add_space(8.0);
                            kit::notice(ui, &p, NoticeKind::Info, "원본 글꼴에 없는 글자가 있습니다. 대체 글꼴을 고르거나, 문서 전체를 대체 글꼴로 통일할 수 있습니다.", false);
                            ui.add_space(8.0);
                            kit::caption(ui, &p, "대체 글꼴");
                            let label = cur_sub.as_ref().map(|f| f.display.clone()).unwrap_or("-".into());
                            egui::ComboBox::from_id_salt("sub_font").width(ui.available_width() - 8.0).selected_text(label).height(320.0).show_ui(ui, |ui| {
                                for f in subs.iter().filter(|f| !f.display.is_empty()) {
                                    if ui.selectable_label(cur_sub.as_ref() == Some(f), &f.display).clicked() {
                                        new_sub = Some(f.clone());
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.radio_value(&mut e.unify_doc, false, "이 텍스트만 대체 글꼴 사용");
                            ui.radio_value(&mut e.unify_doc, true, "문서 전체를 대체 글꼴로 통일");
                        }
                    }
                }
                ui.add_space(24.0);
                kit::notice(
                    ui,
                    &p,
                    NoticeKind::Info,
                    if e.is_new { "다른 곳을 클릭하면 바로 반영됩니다. 취소는 Esc." } else { "Enter를 누르거나 다른 곳을 클릭하면 바로 반영됩니다. 취소는 Esc." },
                    false,
                );
                ui.add_space(8.0);
                if kit::button(ui, &p, BtnKind::Subtle, None, "취소", true).on_hover_text("Esc").clicked() {
                    actions.push(Action::CancelEdit);
                }
                if !e.is_new && e.scan.is_none() {
                    ui.add_space(16.0);
                    kit::caption(ui, &p, "원래 글자는 같은 폭만큼 비워 두고, 그 자리에 새 글자를 원래 기준선·회전·색으로 다시 씁니다.");
                }
                });
            });
        if let Some(f) = new_sub {
            self.substitute = Some(f);
        }
    }

    // ---------------------------------------------------------- 대화상자

    fn dialog_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.p.surface)
            .stroke(Stroke::new(1.0, self.p.border))
            .corner_radius(CornerRadius::same(theme::R_SURFACE))
            .inner_margin(24)
            .shadow(egui::Shadow { offset: [0, 8], blur: 32, spread: 0, color: Color32::from_black_alpha(if self.p.dark { 120 } else { 40 }) })
    }

    fn dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let p = self.p;
        if matches!(self.dialog, Dialog::None) {
            return;
        }
        let frame = self.dialog_frame();
        let ocr_info = if matches!(self.dialog, Dialog::Ocr { .. }) { Some(ocr::engine_info()) } else { None };
        let fonts = self.fonts.clone();
        let sel_count = self.selected.len();
        let n = self.page_sizes.len();
        let upd_view = self.upd_view();
        let modal = egui::Modal::new(Id::unique("dialog")).frame(frame).backdrop_color(Color32::from_black_alpha(if p.dark { 140 } else { 70 }));
        let resp = modal.show(ctx, |ui| {
            ui.set_width(440.0);
            match &mut self.dialog {
                Dialog::None => {}
                Dialog::ConfirmClose => {
                    ui.label(egui::RichText::new("변경 내용을 저장할까요?").font(theme::semibold(theme::T_SUBTITLE)));
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("저장하지 않으면 편집한 내용이 사라집니다.").color(p.muted));
                    ui.add_space(24.0);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        if kit::button(ui, &p, BtnKind::Subtle, None, "취소", true).clicked() {
                            actions.push(Action::CloseDialog);
                        }
                        if kit::button(ui, &p, BtnKind::Standard, None, "저장 안 함", true).clicked() {
                            actions.push(Action::CloseDiscard);
                        }
                        if kit::button(ui, &p, BtnKind::Primary, None, "저장", true).clicked() {
                            actions.push(Action::CloseSave);
                        }
                    });
                }
                Dialog::Extract { ranges } => {
                    ui.label(egui::RichText::new("페이지 추출").font(theme::semibold(theme::T_SUBTITLE)));
                    ui.add_space(12.0);
                    kit::caption(ui, &p, &format!("새 PDF로 저장할 페이지 (예: 1-3, 5) · 전체 {n}페이지"));
                    let r = kit::text_input(ui, &p, ranges, "1-3, 5", 440.0, false);
                    let parsed = parse_page_ranges(ranges, n);
                    ui.add_space(8.0);
                    if let Err(e) = &parsed {
                        if !ranges.trim().is_empty() {
                            ui.label(egui::RichText::new(format!("{e:#}")).font(theme::regular(T_CAPTION)).color(p.danger));
                        }
                    }
                    ui.add_space(16.0);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        if kit::button(ui, &p, BtnKind::Subtle, None, "취소", true).clicked() {
                            actions.push(Action::CloseDialog);
                        }
                        let ok = parsed.as_ref().is_ok_and(|v| !v.is_empty());
                        if (kit::button(ui, &p, BtnKind::Primary, None, "다른 이름으로 저장", ok).clicked()
                            || (ok && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))))
                            && let Ok(v) = parsed
                        {
                            actions.push(Action::Extract(v));
                        }
                    });
                }
                Dialog::Ocr { scope, skip_text } => {
                    ui.label(egui::RichText::new("OCR 텍스트 인식").font(theme::semibold(theme::T_SUBTITLE)));
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("스캔된 페이지의 글자를 인식해 보이지 않는 텍스트 레이어로 넣습니다. 화면 모양은 그대로이고, 검색·복사·수정이 가능해집니다.").color(p.text));
                    ui.add_space(12.0);
                    match &ocr_info {
                        Some(Ok(lang)) => {
                            kit::notice(ui, &p, NoticeKind::Info, &format!("Windows 내장 OCR 엔진 · {lang} (인터넷 연결 없이 PC 안에서 처리)"), false);
                        }
                        Some(Err(e)) => {
                            kit::notice(ui, &p, NoticeKind::Error, &format!("{e:#}"), false);
                        }
                        None => {}
                    }
                    ui.add_space(12.0);
                    kit::caption(ui, &p, "범위");
                    ui.radio_value(scope, OcrScope::Current, "현재 페이지");
                    ui.add_enabled_ui(sel_count > 0, |ui| {
                        ui.radio_value(scope, OcrScope::Selected, format!("선택한 페이지 ({sel_count}개)"));
                    });
                    ui.radio_value(scope, OcrScope::All, format!("전체 ({n}페이지)"));
                    ui.add_space(8.0);
                    ui.checkbox(skip_text, "이미 OCR 글자가 있거나 일반 글자 페이지는 건너뛰기");
                    ui.add_space(24.0);
                    let (sc, st) = (*scope, *skip_text);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        if kit::button(ui, &p, BtnKind::Subtle, None, "취소", true).clicked() {
                            actions.push(Action::CloseDialog);
                        }
                        if kit::button(ui, &p, BtnKind::Primary, Some(icon::SCAN), "인식 시작", matches!(ocr_info, Some(Ok(_)))).clicked() {
                            actions.push(Action::RunOcr { scope: sc, skip_text: st });
                        }
                    });
                }
                Dialog::Update { source, auto } => {
                    ui.label(egui::RichText::new("업데이트").font(theme::semibold(theme::T_SUBTITLE)));
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new(format!("지금 쓰는 버전: v{}", update::CURRENT)).color(p.text));
                    ui.add_space(12.0);
                    upd_status(ui, &p, &upd_view, actions);
                    ui.add_space(20.0);
                    kit::caption(ui, &p, "업데이트 설정");
                    ui.add_space(4.0);
                    ui.checkbox(auto, "실행할 때와 하루에 한 번 새 버전 자동 확인");
                    ui.add_space(8.0);
                    kit::caption(ui, &p, "업데이트 주소 (latest.json 이 있는 https 주소 또는 공유 폴더 경로, 비우면 기본 주소)");
                    kit::text_input(ui, &p, source, update::DEFAULT_SOURCE, 440.0, false);
                    ui.add_space(24.0);
                    let (src, au) = (source.clone(), *auto);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        if kit::button(ui, &p, BtnKind::Standard, None, "닫기", true).clicked() {
                            actions.push(Action::SaveUpdateSettings { source: src, auto: au });
                        }
                    });
                }
                Dialog::FontReplace { filter, pick } => {
                    ui.label(egui::RichText::new("글꼴 일괄 변경").font(theme::semibold(theme::T_SUBTITLE)));
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("문서 전체의 보이는 텍스트를 선택한 글꼴로 바꿉니다. 글자 위치·크기·색은 유지하고, 줄 길이는 원래 폭에 맞춥니다.").color(p.text));
                    ui.add_space(8.0);
                    kit::notice(ui, &p, NoticeKind::Info, "OCR 투명 텍스트는 그대로 둡니다. 실행 취소(Ctrl+Z)로 되돌릴 수 있습니다.", false);
                    ui.add_space(12.0);
                    match &fonts {
                        None => {
                            kit::caption(ui, &p, "PC 글꼴 목록을 준비하는 중…");
                        }
                        Some(f) => {
                            if pick.is_none() {
                                *pick = f.default_substitute().and_then(|d| f.faces.iter().position(|x| x == d));
                            }
                            let chosen_name = pick.and_then(|k| f.faces.get(k)).map(|x| x.display.clone()).unwrap_or("-".into());
                            ui.horizontal(|ui| {
                                kit::caption(ui, &p, "선택한 글꼴");
                                ui.label(egui::RichText::new(chosen_name).font(theme::semibold(T_BODY)));
                            });
                            ui.add_space(8.0);
                            kit::text_input(ui, &p, filter, "글꼴 이름 검색", 440.0, false);
                            ui.add_space(8.0);
                            let q = filter.to_lowercase();
                            egui::Frame::new().stroke(Stroke::new(1.0, p.border)).corner_radius(CornerRadius::same(4)).show(ui, |ui| {
                                egui::ScrollArea::vertical().max_height(240.0).auto_shrink([false, true]).show(ui, |ui| {
                                    ui.set_width(438.0);
                                    for (k, face) in f.faces.iter().enumerate() {
                                        if face.display.is_empty() || (!q.is_empty() && !face.display.to_lowercase().contains(&q) && !face.ps_name.to_lowercase().contains(&q)) {
                                            continue;
                                        }
                                        let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                                        kit::paint_selection(ui, &p, row, *pick == Some(k), resp.hovered());
                                        let font = if *pick == Some(k) { theme::semibold(T_BODY) } else { theme::regular(T_BODY) };
                                        ui.painter().text(pos2(row.left() + 12.0, row.center().y), Align2::LEFT_CENTER, &face.display, font, p.text);
                                        if resp.clicked() {
                                            *pick = Some(k);
                                        }
                                        if *pick == Some(k) && q.is_empty() && ui.ctx().memory(|m| !m.data.get_temp::<bool>(Id::unique("font_list_scrolled")).unwrap_or(false)) {
                                            ui.scroll_to_rect(row, Some(Align::Center));
                                            ui.ctx().memory_mut(|m| m.data.insert_temp(Id::unique("font_list_scrolled"), true));
                                        }
                                    }
                                });
                            });
                        }
                    }
                    ui.add_space(24.0);
                    let chosen = fonts.as_ref().and_then(|f| pick.and_then(|k| f.faces.get(k).cloned()));
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        if kit::button(ui, &p, BtnKind::Subtle, None, "취소", true).clicked() {
                            actions.push(Action::CloseDialog);
                        }
                        if kit::button(ui, &p, BtnKind::Primary, None, "변경", chosen.is_some()).clicked()
                            && let Some(c) = chosen
                        {
                            actions.push(Action::RunFontReplace(c));
                        }
                    });
                }
            }
        });
        if resp.should_close() && !matches!(self.dialog, Dialog::ConfirmClose) {
            match &self.dialog {
                Dialog::Update { source, auto } => actions.push(Action::SaveUpdateSettings { source: source.clone(), auto: *auto }),
                _ => actions.push(Action::CloseDialog),
            }
        }
    }

    // ---------------------------------------------------------- 자동 업데이트

    fn update_source(&self) -> String {
        let s = self.settings.update_source.trim();
        if s.is_empty() { update::DEFAULT_SOURCE.to_string() } else { s.to_string() }
    }

    fn check_update(&mut self, ctx: &egui::Context, manual: bool) {
        if self.upd.rx.is_some() {
            return;
        }
        self.upd.manual = manual;
        self.upd.err = None;
        self.upd.latest = false;
        self.upd.next_check = Instant::now() + Duration::from_secs(24 * 3600);
        self.upd.rx = Some(update::check(self.update_source(), ctx.clone()));
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        if self.settings.update_auto && self.upd.rx.is_none() && self.upd.progress.is_none() {
            if now >= self.upd.next_check {
                self.check_update(ctx, false);
            } else {
                ctx.request_repaint_after(self.upd.next_check - now);
            }
        }
        let Some(rx) = &self.upd.rx else { return };
        let Ok(msg) = rx.try_recv() else {
            if self.upd.progress.is_some() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        };
        self.upd.rx = None;
        match msg {
            update::Msg::Checked(Ok(Some(info))) => {
                if self.upd.manual || info.version != self.settings.update_skip {
                    self.upd.toast = !matches!(self.dialog, Dialog::Update { .. });
                }
                self.upd.info = Some(info);
            }
            update::Msg::Checked(Ok(None)) => {
                self.upd.info = None;
                self.upd.latest = true;
            }
            update::Msg::Checked(Err(e)) => {
                // 자동 확인 실패(인터넷 없음 등)는 조용히 넘어감. 직접 확인했을 때만 보여 줌
                if self.upd.manual {
                    self.upd.err = Some(e);
                }
            }
            update::Msg::Downloaded(Ok(path)) => {
                self.upd.progress = None;
                let silent = self.upd.installed();
                match update::run_installer(&path, silent) {
                    Ok(()) => {
                        // 설치 프로그램이 이 앱을 닫고 덮어쓴 뒤 다시 실행함
                        self.allow_close = true;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    Err(e) => self.upd.err = Some(e),
                }
            }
            update::Msg::Downloaded(Err(e)) => {
                self.upd.progress = None;
                self.upd.err = Some(e);
            }
        }
    }

    fn upd_view(&self) -> UpdView {
        UpdView {
            checking: self.upd.rx.is_some() && self.upd.progress.is_none(),
            info: self.upd.info.clone(),
            progress: self.upd.progress.as_ref().map(|p| p.load(Ordering::Relaxed) as f32 / 1000.0),
            err: self.upd.err.clone(),
            latest: self.upd.latest,
            dirty: self.dirty,
        }
    }

    /// 새 버전 알림 (오른쪽 아래, 상태 표시줄 위)
    fn update_toast(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.upd.toast || self.upd.info.is_none() || !matches!(self.dialog, Dialog::None) {
            return;
        }
        let p = self.p;
        let view = self.upd_view();
        egui::Area::new(Id::unique("update_toast")).order(egui::Order::Foreground).anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -48.0)).show(ctx, |ui| {
            self.dialog_frame().inner_margin(16).show(ui, |ui| {
                ui.set_width(340.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("새 버전이 있습니다").font(theme::semibold(theme::T_BODY)).color(p.text));
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        if view.progress.is_none() && kit::button(ui, &p, BtnKind::Subtle, Some(icon::CLOSE), "", true).on_hover_text("닫기").clicked() {
                            actions.push(Action::DismissUpdate);
                        }
                    });
                });
                ui.add_space(4.0);
                upd_status(ui, &p, &view, actions);
                if view.progress.is_none() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if kit::button(ui, &p, BtnKind::Subtle, None, "이 버전 건너뛰기", true).clicked() {
                            actions.push(Action::SkipUpdate);
                        }
                    });
                }
            });
        });
    }

    fn job_overlay(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let p = self.p;
        let Some(job) = &self.job else { return };
        let frame = self.dialog_frame();
        egui::Modal::new(Id::unique("job")).frame(frame).backdrop_color(Color32::from_black_alpha(60)).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(egui::RichText::new(&job.title).font(theme::semibold(theme::T_LEAD)));
            ui.add_space(16.0);
            let (k, n) = job.progress;
            kit::progress(ui, &p, if n == 0 { 0.0 } else { k as f32 / n as f32 });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                kit::caption(ui, &p, &job.detail);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    kit::caption(ui, &p, &format!("{k} / {n}"));
                });
            });
            if job.title.starts_with("OCR") {
                ui.add_space(16.0);
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                    if kit::button(ui, &p, BtnKind::Subtle, None, "중지", !job.cancel.load(Ordering::Relaxed)).clicked() {
                        actions.push(Action::CancelJob);
                    }
                });
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    fn drop_hint(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let p = self.p;
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(90));
        let card = Rect::from_center_size(rect.center(), vec2(360.0, 96.0));
        painter.rect(card, CornerRadius::same(8), p.surface, Stroke::new(2.0, p.select_bar), StrokeKind::Inside);
        let msg = if self.doc.is_some() { "놓으면 선택한 페이지 뒤에 삽입합니다" } else { "놓으면 PDF를 엽니다" };
        painter.text(card.center(), Align2::CENTER_CENTER, msg, theme::semibold(theme::T_LEAD), p.text);
    }

    /// 테두리 없는 창의 가장자리 크기 조절
    fn resize_edges(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let rect = ctx.content_rect();
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        let m = 5.0;
        let (l, r, t, b) = (pos.x - rect.left() < m, rect.right() - pos.x < m, pos.y - rect.top() < m, rect.bottom() - pos.y < m);
        let dir = match (l, r, t, b) {
            (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest)),
            (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast)),
            (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest)),
            (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast)),
            (true, ..) => Some((ResizeDirection::West, CursorIcon::ResizeWest)),
            (_, true, ..) => Some((ResizeDirection::East, CursorIcon::ResizeEast)),
            (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeNorth)),
            (.., true) => Some((ResizeDirection::South, CursorIcon::ResizeSouth)),
            _ => None,
        };
        if let Some((d, c)) = dir {
            ctx.set_cursor_icon(c);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
            }
        }
    }
}

/// 메뉴 한 행: 높이 32px, 왼쪽 여백 12px, 오른쪽에 단축키(보조색)
fn menu_item(ui: &mut Ui, p: &Palette, label: &str, key: &str, danger: bool) -> bool {
    let (row, resp) = ui.allocate_exact_size(vec2(240.0, 32.0), Sense::click());
    kit::paint_selection(ui, p, row, false, resp.hovered());
    let c = if danger { p.danger } else { p.text };
    ui.painter().text(pos2(row.left() + 12.0, row.center().y), Align2::LEFT_CENTER, label, theme::regular(T_BODY), c);
    if !key.is_empty() {
        ui.painter().text(pos2(row.right() - 12.0, row.center().y), Align2::RIGHT_CENTER, key, theme::regular(T_CAPTION), p.muted);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn page_menu(ui: &mut Ui, p: &Palette, actions: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let sep = |ui: &mut Ui| {
        ui.add_space(4.0);
        let (r, _) = ui.allocate_exact_size(vec2(240.0, 1.0), Sense::hover());
        ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, p.border));
        ui.add_space(4.0);
    };
    let mut close = false;
    let mut push = |a: Action, close: &mut bool| {
        actions.push(a);
        *close = true;
    };
    if menu_item(ui, p, "왼쪽으로 회전", "Ctrl+Shift+R", false) {
        push(Action::Rotate(-90), &mut close);
    }
    if menu_item(ui, p, "오른쪽으로 회전", "Ctrl+R", false) {
        push(Action::Rotate(90), &mut close);
    }
    sep(ui);
    if menu_item(ui, p, "앞으로 이동", "", false) {
        push(Action::MovePages(-1), &mut close);
    }
    if menu_item(ui, p, "뒤로 이동", "", false) {
        push(Action::MovePages(1), &mut close);
    }
    sep(ui);
    if menu_item(ui, p, "빈 페이지 삽입", "", false) {
        push(Action::InsertBlank, &mut close);
    }
    if menu_item(ui, p, "PDF 파일 삽입(병합)…", "", false) {
        push(Action::InsertPdf, &mut close);
    }
    if menu_item(ui, p, "OCR 범위 지정…", "", false) {
        push(Action::OcrDialog, &mut close);
    }
    if menu_item(ui, p, "페이지 추출…", "", false) {
        push(Action::ExtractDialog, &mut close);
    }
    if menu_item(ui, p, "다른 이름으로 저장…", "Ctrl+Shift+S", false) {
        push(Action::SaveAs, &mut close);
    }
    sep(ui);
    if menu_item(ui, p, "페이지 삭제", "Delete", true) {
        push(Action::DeletePages, &mut close);
    }
    if close {
        ui.close();
    }
}

fn synthetic_span(font_res: &[u8], font_name: &str, codes: &[(Vec<u8>, String)], color: [f32; 3], size: f32) -> TextSpan {
    TextSpan {
        ops: Vec::new(),
        text: String::new(),
        font_res: font_res.to_vec(),
        font_name: font_name.to_string(),
        font_subset: false,
        font_embedded: false,
        tfs: size,
        th: 1.0,
        tc: 0.0,
        tw: 0.0,
        ts: 0.0,
        tr: 0,
        base: textlayer::IDENT,
        advance: 0.0,
        color,
        codes: codes.to_vec(),
        source: None,
        font_id: None,
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

fn ranges_text(pages: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < pages.len() {
        let start = pages[i];
        let mut end = start;
        while i + 1 < pages.len() && pages[i + 1] == end + 1 {
            i += 1;
            end = pages[i];
        }
        out.push(if start == end { format!("{}", start + 1) } else { format!("{}-{}", start + 1, end + 1) });
        i += 1;
    }
    out.join(", ")
}

/// 업데이트 상태 화면에 필요한 값 (대화상자와 알림이 함께 씀)
struct UpdView {
    checking: bool,
    info: Option<update::Info>,
    progress: Option<f32>,
    err: Option<String>,
    latest: bool,
    dirty: bool,
}

fn upd_status(ui: &mut Ui, p: &Palette, v: &UpdView, actions: &mut Vec<Action>) {
    if let Some(info) = &v.info {
        ui.label(egui::RichText::new(format!("v{} → v{}", update::CURRENT, info.version)).font(theme::semibold(T_BODY)).color(p.text));
        if !info.notes.trim().is_empty() {
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.label(egui::RichText::new(info.notes.trim()).font(theme::regular(T_CAPTION)).color(p.muted));
            });
        }
        ui.add_space(8.0);
        if let Some(f) = v.progress {
            kit::caption(ui, p, &format!("설치 파일 내려받는 중… {:.0}%", f * 100.0));
            kit::progress(ui, p, f);
        } else {
            if v.dirty {
                kit::caption(ui, p, "업데이트하면 프로그램이 다시 시작됩니다. 먼저 편집 중인 문서를 저장해 주세요.");
            } else {
                kit::caption(ui, p, "내려받아 확인(SHA-256)한 뒤 설치하고 프로그램을 다시 시작합니다.");
            }
            ui.add_space(8.0);
            if kit::button(ui, p, BtnKind::Primary, Some(icon::UPDATE), "지금 업데이트", !v.dirty).clicked() {
                actions.push(Action::StartUpdate);
            }
        }
    } else if v.checking {
        kit::caption(ui, p, "새 버전을 확인하는 중…");
    } else {
        if v.latest {
            kit::notice(ui, p, NoticeKind::Success, "최신 버전을 쓰고 있습니다.", false);
            ui.add_space(8.0);
        }
        if kit::button(ui, p, BtnKind::Standard, Some(icon::UPDATE), "지금 확인", true).clicked() {
            actions.push(Action::CheckUpdate);
        }
    }
    if let Some(e) = &v.err {
        ui.add_space(8.0);
        kit::notice(ui, p, NoticeKind::Error, e, false);
    }
}

/// 스캔 글자 크기 추정: 고른 글꼴로 원래 단어 폭과 같아지는 크기 (글자 높이 기준 추정치의 0.6~1.4배로 제한)
fn scan_size(s: &TextSpan, face: &FaceRef) -> f32 {
    let by_height = (s.size() / 1.15 * 1.25).max(1.0);
    let Ok(src) = crate::font::FontSource::load(face) else { return by_height };
    let w1 = src.text_width(s.text.trim(), 1.0);
    let width_pt = s.advance * s.base[0].hypot(s.base[1]);
    if w1 <= 1e-3 || width_pt <= 1e-3 {
        return by_height;
    }
    let size = (width_pt / w1).clamp(by_height * 0.6, by_height * 1.4);
    (size * 2.0).round() / 2.0
}

/// 사각형(px) 둘레에서 배경색(중앙값), 안쪽에서 배경과 가장 다른 픽셀들의 평균으로 글자색 추출
fn sample_colors(rgba: &[u8], w: u32, h: u32, r: [f32; 4]) -> ([f32; 3], [f32; 3]) {
    let (w, h) = (w as i64, h as i64);
    let px = |x: i64, y: i64| -> Option<[f32; 3]> {
        if x < 0 || y < 0 || x >= w || y >= h {
            return None;
        }
        let i = ((y * w + x) * 4) as usize;
        rgba.get(i..i + 3).map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0])
    };
    let (x0, y0, x1, y1) = (r[0].floor() as i64 - 2, r[1].floor() as i64 - 2, r[2].ceil() as i64 + 2, r[3].ceil() as i64 + 2);
    let mut ring = Vec::new();
    for x in x0..=x1 {
        for y in [y0, y0 + 1, y1 - 1, y1] {
            ring.extend(px(x, y));
        }
    }
    for y in y0..=y1 {
        for x in [x0, x0 + 1, x1 - 1, x1] {
            ring.extend(px(x, y));
        }
    }
    let median = |v: &mut Vec<f32>| -> f32 {
        if v.is_empty() {
            return 1.0;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    let bg = [0, 1, 2].map(|k| median(&mut ring.iter().map(|c| c[k]).collect()));
    let mut inner: Vec<([f32; 3], f32)> = Vec::new();
    for y in (y0 + 2).max(0)..(y1 - 1).min(h) {
        for x in (x0 + 2).max(0)..(x1 - 1).min(w) {
            if let Some(c) = px(x, y) {
                let d = (c[0] - bg[0]).abs() + (c[1] - bg[1]).abs() + (c[2] - bg[2]).abs();
                inner.push((c, d));
            }
        }
    }
    inner.sort_by(|a, b| b.1.total_cmp(&a.1));
    let take = (inner.len() / 20).max(1).min(inner.len());
    let fg = if take == 0 || inner[0].1 < 0.15 {
        [0.0; 3]
    } else {
        let mut acc = [0.0f32; 3];
        for (c, _) in &inner[..take] {
            for k in 0..3 {
                acc[k] += c[k];
            }
        }
        acc.map(|v| v / take as f32)
    };
    (bg, fg)
}
