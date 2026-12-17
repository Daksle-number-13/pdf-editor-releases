//! 오프라인 OCR — Windows 내장 OCR 엔진(Windows.Media.Ocr) 사용
//! 인터넷 연결 없이 PC 안에서만 처리된다. 한국어 OCR 엔진은 영문도 함께 인식한다(추정: MS 문서상 언어별 엔진).
//! 한국어 OCR 구성요소가 없으면: 설정 > 시간 및 언어 > 언어 및 지역 > 한국어 > 언어 옵션 > "광학 문자 인식" 설치

use anyhow::Result;
#[cfg(not(windows))]
use anyhow::bail;

/// 이미지 픽셀 좌표 기준 단어
#[derive(Clone, Debug)]
pub struct PixWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub struct OcrPage {
    pub page: usize,
    pub width: u32,
    pub height: u32,
    pub words: Vec<PixWord>,
}

#[cfg(windows)]
mod imp {
    use super::PixWord;
    use anyhow::{Result, anyhow};
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::core::HSTRING;

    pub fn engine_info() -> Result<String> {
        let e = create()?;
        Ok(e.RecognizerLanguage()?.DisplayName()?.to_string_lossy())
    }

    fn create() -> Result<OcrEngine> {
        for tag in ["ko", "ko-KR"] {
            if let Ok(lang) = Language::CreateLanguage(&HSTRING::from(tag))
                && OcrEngine::IsLanguageSupported(&lang).unwrap_or(false)
                && let Ok(e) = OcrEngine::TryCreateFromLanguage(&lang)
            {
                return Ok(e);
            }
        }
        OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
            anyhow!(
                "Windows OCR 엔진을 사용할 수 없습니다. 설정 > 시간 및 언어 > 언어 및 지역 > 한국어 > 언어 옵션에서 '광학 문자 인식'을 설치하세요"
            )
        })
    }

    pub fn max_dimension() -> u32 {
        OcrEngine::MaxImageDimension().unwrap_or(10000)
    }

    pub fn recognize(rgba: &[u8], width: u32, height: u32) -> Result<Vec<PixWord>> {
        let engine = create()?;
        // RGBA → BGRA
        let mut bgra = rgba.to_vec();
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let writer = DataWriter::new()?;
        writer.WriteBytes(&bgra)?;
        let buffer = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            width as i32,
            height as i32,
            BitmapAlphaMode::Premultiplied,
        )?;
        let result = engine.RecognizeAsync(&bitmap)?.join()?;
        let lines = result.Lines()?;
        let mut out = Vec::new();
        for i in 0..lines.Size()? {
            let line = lines.GetAt(i)?;
            let words = line.Words()?;
            for j in 0..words.Size()? {
                let w = words.GetAt(j)?;
                let r = w.BoundingRect()?;
                out.push(PixWord { text: w.Text()?.to_string_lossy(), x: r.X, y: r.Y, w: r.Width, h: r.Height });
            }
        }
        Ok(out)
    }
}

pub fn engine_info() -> Result<String> {
    #[cfg(windows)]
    {
        imp::engine_info()
    }
    #[cfg(not(windows))]
    {
        bail!("OCR은 Windows에서만 지원합니다 (Windows 내장 OCR 엔진 사용)")
    }
}

pub fn max_dimension() -> u32 {
    #[cfg(windows)]
    {
        imp::max_dimension()
    }
    #[cfg(not(windows))]
    {
        10000
    }
}

#[allow(unused_variables)]
pub fn recognize(rgba: &[u8], width: u32, height: u32) -> Result<Vec<PixWord>> {
    #[cfg(windows)]
    {
        imp::recognize(rgba, width, height)
    }
    #[cfg(not(windows))]
    {
        bail!("OCR은 Windows에서만 지원합니다 (Windows 내장 OCR 엔진 사용)")
    }
}

/// 이미지 좌표 단어 → PDF 좌표 OCR 단어
pub fn to_pdf_words(pd: &crate::core::PdfDoc, page: &OcrPage) -> Vec<crate::textlayer::OcrWord> {
    let (iw, ih) = (page.width as f32, page.height as f32);
    page.words
        .iter()
        .filter(|w| !w.text.trim().is_empty())
        .map(|w| {
            let p = |x: f32, y: f32| pd.view_to_pdf(page.page, x / iw, y / ih);
            let bl = p(w.x, w.y + w.h);
            let br = p(w.x + w.w, w.y + w.h);
            let tl = p(w.x, w.y);
            let width = (br.0 - bl.0).hypot(br.1 - bl.1);
            let height = (tl.0 - bl.0).hypot(tl.1 - bl.1);
            let angle = (br.1 - bl.1).atan2(br.0 - bl.0).to_degrees();
            // 기준선은 글자 상자 바닥에서 약간 위 (하강부 고려, 추정치 18%)
            let lift = height * 0.18;
            let (s, c) = (angle + 90.0).to_radians().sin_cos();
            crate::textlayer::OcrWord {
                text: w.text.clone(),
                origin: (bl.0 + c * lift, bl.1 + s * lift),
                width,
                height: height * 0.82,
                angle,
            }
        })
        .collect()
}
