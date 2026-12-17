//! 글꼴 처리
//! - 시스템 글꼴 색인(Windows Fonts 폴더 스캔, TTC 포함, 한글 이름 포함)
//! - PDF BaseFont 이름 → PC의 같은 글꼴 찾기
//! - 서브셋 임베딩 (Type0 / Identity-H, TrueType·CFF 모두)

// 라이브러리형 API: 화면에서 아직 쓰지 않는 기능(테스트·향후 확장용) 포함
#![allow(dead_code)]

use anyhow::{Result, anyhow};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat, dictionary};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 글꼴 파일 안의 한 서체
#[derive(Clone, Debug, PartialEq)]
pub struct FaceRef {
    pub path: PathBuf,
    pub index: u32,
    /// 화면 표시용 이름 (한글 이름 우선)
    pub display: String,
    pub ps_name: String,
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    keys: Vec<String>,
}

impl FaceRef {
    pub fn from_file(path: &Path, index: u32) -> Option<FaceRef> {
        let data = std::fs::read(path).ok()?;
        face_info(&data, path, index)
    }
}

fn face_info(data: &[u8], path: &Path, index: u32) -> Option<FaceRef> {
    let face = ttf_parser::Face::parse(data, index).ok()?;
    let mut ps = String::new();
    let mut family = String::new();
    let mut ko_family = String::new();
    let mut full = String::new();
    let mut keys = Vec::new();
    for n in face.names() {
        let Some(s) = n.to_string() else { continue };
        match n.name_id {
            ttf_parser::name_id::POST_SCRIPT_NAME if ps.is_empty() => ps = s.clone(),
            ttf_parser::name_id::FAMILY | ttf_parser::name_id::TYPOGRAPHIC_FAMILY => {
                if n.language_id == 0x0412 && ko_family.is_empty() {
                    ko_family = s.clone();
                } else if family.is_empty() && n.language_id == 0x0409 {
                    family = s.clone();
                }
            }
            ttf_parser::name_id::FULL_NAME if full.is_empty() => full = s.clone(),
            _ => {}
        }
        if matches!(n.name_id, 1 | 4 | 6 | 16) {
            keys.push(normalize(&s));
        }
    }
    if ps.is_empty() {
        ps = font_name_any(&face, ttf_parser::name_id::POST_SCRIPT_NAME).unwrap_or_default();
    }
    if family.is_empty() {
        family = font_name_any(&face, ttf_parser::name_id::FAMILY).unwrap_or_else(|| full.clone());
    }
    if full.is_empty() {
        full = font_name_any(&face, ttf_parser::name_id::FULL_NAME).unwrap_or_else(|| family.clone());
    }
    for k in [&ps, &family, &full] {
        if !k.is_empty() {
            keys.push(normalize(k));
        }
    }
    // 스타일 붙인 키 (예: 맑은 고딕 + Bold)
    let bold = face.is_bold() || face.weight().to_number() >= 600;
    let italic = face.is_italic();
    let style = match (bold, italic) {
        (true, true) => "bolditalic",
        (true, false) => "bold",
        (false, true) => "italic",
        _ => "",
    };
    for f in [&family, &ko_family] {
        if !f.is_empty() {
            keys.push(normalize(&format!("{f}{style}")));
        }
    }
    keys.sort();
    keys.dedup();
    let display = if ko_family.is_empty() { full.clone() } else { format!("{ko_family}{}", if style.is_empty() { "" } else { " Bold" }) };
    Some(FaceRef { path: path.to_path_buf(), index, display, ps_name: ps, family, bold, italic, keys })
}

/// 이름 정규화: 소문자, 영숫자·한글만, 흔한 접미사 제거
pub fn normalize(s: &str) -> String {
    let mut n: String = s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect();
    for suf in ["psmt", "mt", "ps", "regular", "roman", "normal", "book"] {
        if n.len() > suf.len() + 2 && n.ends_with(suf) {
            n.truncate(n.len() - suf.len());
        }
    }
    n
}

/// PDF BaseFont 이름 해석: 서브셋 접두어(ABCDEF+) 제거, EUC-KR 이름 복원
pub fn decode_base_font(raw: &[u8]) -> String {
    let s = match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::EUC_KR.decode(raw).0.to_string(),
    };
    match s.split_once('+') {
        Some((p, rest)) if p.len() == 6 && p.chars().all(|c| c.is_ascii_uppercase()) => rest.to_string(),
        _ => s,
    }
}

pub fn is_subset_name(raw: &[u8]) -> bool {
    raw.len() > 7 && raw[6] == b'+' && raw[..6].iter().all(|c| c.is_ascii_uppercase())
}

/// 시스템 글꼴 색인
#[derive(Default)]
pub struct FontIndex {
    pub faces: Vec<FaceRef>,
}

impl FontIndex {
    pub fn scan() -> Self {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        dirs.push(PathBuf::from(format!("{windir}\\Fonts")));
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
        }
        if !cfg!(windows) {
            dirs.push("/usr/share/fonts".into());
            dirs.push("/tmp/fonts".into());
        }
        let mut faces = Vec::new();
        let mut stack = dirs;
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if !matches!(ext.as_str(), "ttf" | "otf" | "ttc") {
                    continue;
                }
                // 전체를 읽지 않고 메모리 매핑 (글꼴 폴더가 수 GB여도 빠르게)
                let Ok(file) = std::fs::File::open(&p) else { continue };
                // SAFETY: 읽기 전용 매핑, 스캔하는 동안 글꼴 파일이 바뀌지 않는다고 가정
                let Ok(map) = (unsafe { memmap2::Mmap::map(&file) }) else { continue };
                let data: &[u8] = &map;
                let n = ttf_parser::fonts_in_collection(data).unwrap_or(1);
                for i in 0..n {
                    if let Some(f) = face_info(data, &p, i) {
                        faces.push(f);
                    }
                }
            }
        }
        faces.sort_by(|a, b| a.display.cmp(&b.display));
        Self { faces }
    }

    /// PDF 글꼴 이름과 같은 시스템 글꼴 찾기
    pub fn find(&self, base_font: &str) -> Option<&FaceRef> {
        let full = normalize(base_font);
        if full.is_empty() {
            return None;
        }
        if let Some(f) = self.faces.iter().find(|f| normalize(&f.ps_name) == full || f.keys.contains(&full)) {
            return Some(f);
        }
        // "Malgun Gothic,Bold" / "MalgunGothicBold" 형태
        let lower = base_font.to_lowercase();
        let want_bold = lower.contains("bold") || lower.contains("black") || lower.contains("heavy");
        let want_italic = lower.contains("italic") || lower.contains("oblique");
        let mut fam = full.clone();
        for s in ["bolditalic", "boldoblique", "bold", "italic", "oblique", "black", "heavy"] {
            fam = fam.replace(s, "");
        }
        let mut cands: Vec<&FaceRef> =
            self.faces.iter().filter(|f| normalize(&f.family) == fam || f.keys.iter().any(|k| *k == fam)).collect();
        cands.sort_by_key(|f| (f.bold != want_bold) as u8 * 2 + (f.italic != want_italic) as u8);
        cands.first().copied()
    }

    pub fn default_substitute(&self) -> Option<&FaceRef> {
        self.find("MalgunGothic").or_else(|| self.find("NanumGothic")).or_else(|| self.faces.first())
    }
}

// ------------------------------------------------------------------ 임베딩

pub struct FontSource {
    data: Arc<Vec<u8>>,
    index: u32,
    ps_name: String,
    upem: f32,
    cff: bool,
}

/// 문서에 실제로 들어간 서브셋 글꼴 (문자 → 새 글리프 코드)
pub struct EmbeddedInstance {
    pub id: ObjectId,
    map: HashMap<char, u16>,
    widths: HashMap<char, f32>,
}

impl EmbeddedInstance {
    pub fn encode(&self, text: &str) -> Vec<u8> {
        text.chars().filter(|c| !c.is_control()).flat_map(|c| self.map.get(&c).copied().unwrap_or(0).to_be_bytes()).collect()
    }
    /// 글자 폭 합계 (1000 단위 → size 적용)
    pub fn text_width(&self, text: &str, size: f32) -> f32 {
        text.chars().map(|c| self.widths.get(&c).copied().unwrap_or(0.0)).sum::<f32>() * size / 1000.0
    }
}

impl FontSource {
    /// 글꼴 파일은 한 번 읽으면 메모리에 보관 (입력할 때마다 다시 읽지 않도록)
    pub fn load(face: &FaceRef) -> Result<Self> {
        static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, Arc<Vec<u8>>>>> = std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        let cached = cache.lock().ok().and_then(|c| c.get(&face.path).cloned());
        let data = match cached {
            Some(d) => d,
            None => {
                let d = Arc::new(std::fs::read(&face.path).map_err(|e| anyhow!("글꼴을 읽을 수 없습니다 ({}): {e}", face.path.display()))?);
                if let Ok(mut c) = cache.lock() {
                    if c.len() > 24 {
                        c.clear();
                    }
                    c.insert(face.path.clone(), d.clone());
                }
                d
            }
        };
        Self::from_data(data, face.index)
    }

    pub fn from_data(data: Arc<Vec<u8>>, index: u32) -> Result<Self> {
        let face = ttf_parser::Face::parse(&data, index).map_err(|e| anyhow!("글꼴 해석 실패: {e}"))?;
        let cff = face.tables().glyf.is_none();
        let ps_name: String = font_name_any(&face, ttf_parser::name_id::POST_SCRIPT_NAME)
            .or_else(|| font_name_any(&face, ttf_parser::name_id::FAMILY))
            .unwrap_or_else(|| "EmbeddedFont".into())
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let upem = face.units_per_em() as f32;
        Ok(Self { data, index, ps_name, upem, cff })
    }

    fn face(&self) -> ttf_parser::Face<'_> {
        ttf_parser::Face::parse(&self.data, self.index).expect("검증된 글꼴")
    }

    pub fn has_char(&self, c: char) -> bool {
        self.face().glyph_index(c).is_some()
    }

    /// 글자 폭 합계(pt): 글꼴 크기 size 기준
    pub fn text_width(&self, text: &str, size: f32) -> f32 {
        let face = self.face();
        let units: f32 = text
            .chars()
            .filter(|c| !c.is_control())
            .map(|c| face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g)).unwrap_or(0) as f32)
            .sum();
        units / self.upem * size
    }

    /// 글꼴에 없는 글자 목록
    pub fn missing_chars(&self, text: &str) -> Vec<char> {
        let face = self.face();
        let mut v: Vec<char> = text.chars().filter(|c| !c.is_whitespace() && !c.is_control() && face.glyph_index(*c).is_none()).collect();
        v.dedup();
        v
    }

    fn sc(&self, v: f32) -> f32 {
        v * 1000.0 / self.upem
    }

    /// text에 쓰인 글자만 서브셋으로 만들어 Type0 글꼴로 추가
    pub fn embed(&self, doc: &mut Document, text: &str) -> Result<EmbeddedInstance> {
        let face = self.face();
        let mut chars: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        chars.sort_unstable();
        chars.dedup();
        let mut remapper = subsetter::GlyphRemapper::new();
        let mut old: BTreeMap<char, u16> = BTreeMap::new();
        for &c in &chars {
            let g = face.glyph_index(c).map(|g| g.0).unwrap_or(0);
            remapper.remap(g);
            old.insert(c, g);
        }
        let sub = subsetter::subset(&self.data, self.index, &remapper).map_err(|e| anyhow!("글꼴 서브셋 생성 실패: {e:?}"))?;

        let mut map = HashMap::new();
        let mut widths = HashMap::new();
        let mut w_arr: BTreeMap<u16, f32> = BTreeMap::new();
        let mut to_uni: BTreeMap<u16, char> = BTreeMap::new();
        for (&c, &g) in &old {
            let ng = remapper.get(g).unwrap_or(0);
            let adv = self.sc(face.glyph_hor_advance(ttf_parser::GlyphId(g)).unwrap_or(0) as f32);
            map.insert(c, ng);
            widths.insert(c, adv);
            w_arr.insert(ng, adv);
            if ng != 0 {
                to_uni.entry(ng).or_insert(c);
            }
        }

        // 서브셋 이름 태그 (ABCDEF+Name)
        let tag: String = {
            let mut h: u64 = 1469598103934665603;
            for b in text.bytes().chain(self.ps_name.bytes()) {
                h = (h ^ b as u64).wrapping_mul(1099511628211);
            }
            (0..6).map(|i| (b'A' + ((h >> (i * 5)) % 26) as u8) as char).collect()
        };
        let name = format!("{tag}+{}", self.ps_name);

        let file_id = if self.cff {
            let mut s = Stream::new(dictionary! { "Subtype" => "OpenType" }, sub);
            let _ = s.compress();
            doc.add_object(s)
        } else {
            let mut s = Stream::new(dictionary! { "Length1" => 0 }, sub.clone());
            s.dict.set("Length1", sub.len() as i64);
            let _ = s.compress();
            doc.add_object(s)
        };
        let bb = face.global_bounding_box();
        let cap = face.capital_height().unwrap_or(face.ascender()) as f32;
        let mut desc = dictionary! {
            "Type" => "FontDescriptor",
            "FontName" => name.as_str(),
            "Flags" => 4,
            "FontBBox" => vec![
                self.sc(bb.x_min as f32).into(), self.sc(bb.y_min as f32).into(),
                self.sc(bb.x_max as f32).into(), self.sc(bb.y_max as f32).into(),
            ],
            "ItalicAngle" => 0,
            "Ascent" => self.sc(face.ascender() as f32),
            "Descent" => self.sc(face.descender() as f32),
            "CapHeight" => self.sc(cap),
            "StemV" => 80,
        };
        desc.set(if self.cff { "FontFile3" } else { "FontFile2" }, file_id);
        let desc_id = doc.add_object(desc);

        let mut w: Vec<Object> = Vec::new();
        for (g, adv) in &w_arr {
            w.push((*g as i64).into());
            w.push(vec![adv.round().into()].into());
        }
        let to_unicode = doc.add_object(Stream::new(Dictionary::new(), to_unicode_cmap(&to_uni).into_bytes()));
        let mut cid = dictionary! {
            "Type" => "Font",
            "Subtype" => if self.cff { "CIDFontType0" } else { "CIDFontType2" },
            "BaseFont" => name.as_str(),
            "CIDSystemInfo" => dictionary! {
                "Registry" => Object::String(b"Adobe".to_vec(), StringFormat::Literal),
                "Ordering" => Object::String(b"Identity".to_vec(), StringFormat::Literal),
                "Supplement" => 0,
            },
            "FontDescriptor" => desc_id,
            "DW" => 1000,
            "W" => w,
        };
        if !self.cff {
            cid.set("CIDToGIDMap", "Identity");
        }
        let cid_id = doc.add_object(cid);
        let id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "BaseFont" => name.as_str(),
            "Encoding" => "Identity-H",
            "DescendantFonts" => vec![Object::Reference(cid_id)],
            "ToUnicode" => to_unicode,
        });
        Ok(EmbeddedInstance { id, map, widths })
    }
}

/// 이름 레코드 읽기 (유니코드 레코드 우선, 없으면 Mac Roman 레코드를 ASCII로)
fn font_name_any(face: &ttf_parser::Face, id: u16) -> Option<String> {
    let names: Vec<_> = face.names().into_iter().filter(|n| n.name_id == id).collect();
    names
        .iter()
        .find_map(|n| n.to_string())
        .or_else(|| names.iter().find(|n| n.name.is_ascii()).map(|n| String::from_utf8_lossy(n.name).to_string()))
        .filter(|s| !s.is_empty())
}

fn to_unicode_cmap(map: &BTreeMap<u16, char>) -> String {
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    let entries: Vec<(&u16, &char)> = map.iter().collect();
    for chunk in entries.chunks(100) {
        cmap.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for (gid, ch) in chunk {
            let mut buf = [0u16; 2];
            let hex: String = ch.encode_utf16(&mut buf).iter().map(|u| format!("{u:04X}")).collect();
            cmap.push_str(&format!("<{gid:04X}> <{hex}>\n"));
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    cmap
}

/// 한글 대체 기본 글꼴 경로 (렌더링 폴백용)
pub fn default_korean_font() -> Option<PathBuf> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    [format!("{windir}\\Fonts\\malgun.ttf"), "/usr/share/fonts/truetype/nanum/NanumGothic.ttf".into(), "/tmp/fonts/ng.ttf".into()]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
}
