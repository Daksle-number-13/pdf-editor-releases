//! 백그라운드 렌더링 워커 (hayro, 순수 Rust — 외부 DLL 불필요)

use eframe::egui::ColorImage;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_interpret::hayro_cmap::CidFamily;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// 페이지 하나를 RGBA로 렌더링 (OCR용, 동기)
pub fn render_rgba(bytes: Arc<Vec<u8>>, page: usize, scale: f32) -> Option<(u32, u32, Vec<u8>)> {
    let pdf = Pdf::new(bytes).ok()?;
    let page = pdf.pages().get(page)?;
    let pix = render(
        page,
        &RenderCache::new(),
        &interpreter_settings(),
        &RenderSettings::default(),
        &PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE },
    );
    Some((pix.width() as u32, pix.height() as u32, pix.data_as_u8_slice().to_vec()))
}


pub struct Job {
    /// 문서 세대 번호 (편집할 때마다 증가)
    pub generation: u64,
    pub bytes: Arc<Vec<u8>>,
    pub page: usize,
    /// 1pt 당 픽셀 수
    pub scale: f32,
    /// 결과 구분용 키 (썸네일/미리보기)
    pub key: RenderKey,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RenderKey {
    Thumb(usize),
    Page(usize),
}

pub struct Done {
    pub generation: u64,
    pub key: RenderKey,
    pub scale: f32,
    pub image: Option<ColorImage>,
}

pub struct Renderer {
    tx: Sender<Job>,
    pub rx: Receiver<Done>,
}

impl Renderer {
    pub fn spawn(repaint: impl Fn() + Send + 'static) -> Self {
        let (tx, job_rx) = channel::<Job>();
        let (done_tx, rx) = channel::<Done>();
        std::thread::spawn(move || worker(job_rx, done_tx, repaint));
        Self { tx, rx }
    }

    pub fn submit(&self, job: Job) {
        let _ = self.tx.send(job);
    }
}

fn worker(rx: Receiver<Job>, tx: Sender<Done>, repaint: impl Fn()) {
    let settings = interpreter_settings();
    let mut current: Option<(u64, Pdf)> = None;
    while let Ok(first) = rx.recv() {
        // 밀린 작업 중 최신 세대만 처리 (오래된 요청은 버림)
        let mut jobs = vec![first];
        jobs.extend(rx.try_iter());
        let newest = jobs.iter().map(|j| j.generation).max().unwrap_or(0);
        jobs.retain(|j| j.generation == newest);
        // 미리보기를 먼저 처리
        jobs.sort_by_key(|j| !matches!(j.key, RenderKey::Page(_)));

        for job in jobs {
            if current.as_ref().map(|(g, _)| *g) != Some(job.generation) {
                current = Pdf::new(job.bytes.clone()).ok().map(|p| (job.generation, p));
            }
            let image = current.as_ref().and_then(|(_, pdf)| {
                let page = pdf.pages().get(job.page)?;
                let cache = RenderCache::new();
                let pix = render(
                    page,
                    &cache,
                    &settings,
                    &RenderSettings::default(),
                    &PixmapSettings { x_scale: job.scale, y_scale: job.scale, bg_color: WHITE },
                );
                let size = [pix.width() as usize, pix.height() as usize];
                // 흰 배경 위에 그렸으므로 premultiplied == straight
                Some(ColorImage::from_rgba_premultiplied(size, pix.data_as_u8_slice()))
            });
            if tx.send(Done { generation: job.generation, key: job.key, scale: job.scale, image }).is_err() {
                return;
            }
            repaint();
        }
    }
}

pub fn interpreter_settings() -> InterpreterSettings {
    // 임베딩되지 않은 한글(CJK) 폰트 대체용
    let cjk: Option<FontData> = crate::font::default_korean_font()
        .and_then(|p| std::fs::read(p).ok())
        .map(|d| Arc::new(d) as FontData);
    InterpreterSettings {
        font_resolver: Arc::new(move |query| match query {
            FontQuery::Standard(s) => Some(s.get_font_data()),
            FontQuery::Fallback(f) => {
                let is_cjk = f.character_collection.as_ref().is_some_and(|cc| {
                    matches!(cc.family, CidFamily::AdobeKorea1 | CidFamily::AdobeJapan1 | CidFamily::AdobeGB1 | CidFamily::AdobeCNS1)
                });
                if is_cjk && let Some(d) = &cjk {
                    return Some((d.clone(), 0));
                }
                Some(f.pick_standard_font().get_font_data())
            }
        }),
        ..Default::default()
    }
}
