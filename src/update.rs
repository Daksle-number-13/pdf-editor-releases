//! 새 버전 자동 확인·업데이트
//!
//! 업데이트 주소(기본: GitHub 저장소의 최신 릴리스)에 있는 latest.json 을 읽어
//! 지금 버전보다 새 버전이 있으면 알리고, 사용자가 "지금 업데이트"를 누르면 설치 파일을 내려받아
//! SHA-256 을 확인한 뒤 조용히 설치(/S)하고 다시 실행한다.
//!
//! latest.json 예:
//! { "version": "0.2.0", "url": "DAKSLE-PDF-Editor-Setup-0.2.0.exe", "sha256": "…", "notes": "바뀐 점" }
//! url 이 상대 경로면 latest.json 이 있는 곳 기준. 업데이트 주소는 https 주소 또는 폴더(공유 폴더 포함) 경로.

use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// 빌드할 때 환경 변수 PDFED_UPDATE_URL 로 바꿀 수 있음
pub const DEFAULT_SOURCE: &str = match option_env!("PDFED_UPDATE_URL") {
    Some(s) => s,
    None => "https://github.com/Daksle-number-13/pdf-editor-releases/releases/latest/download/latest.json",
};
/// 설치 프로그램이 쓰는 '프로그램 제거' 등록 키 (installer/setup.nsi 와 같아야 함)
#[cfg(windows)]
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DAKSLE PDF Editor";
const TEMP_DIR: &str = "DAKSLE-PDF-Editor-update";
const MANIFEST: &str = "latest.json";

#[derive(Deserialize, Clone, Debug)]
pub struct Manifest {
    pub version: String,
    pub url: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Debug)]
pub struct Info {
    pub version: String,
    pub setup: String,
    pub sha256: String,
    pub notes: String,
}

pub enum Msg {
    /// 확인 결과 (None: 최신 버전 사용 중)
    Checked(Result<Option<Info>, String>),
    /// 내려받은 설치 파일
    Downloaded(Result<PathBuf, String>),
}

/// "0.12.0" < "0.13.0" 같은 비교 (숫자 부분만, 앞의 v 무시)
pub fn newer(remote: &str, cur: &str) -> bool {
    fn parts(s: &str) -> Vec<u64> {
        s.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
    }
    let (a, b) = (parts(remote), parts(cur));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn is_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

/// 업데이트 주소 → latest.json 위치 (폴더를 적었으면 그 안의 latest.json)
fn manifest_location(source: &str) -> String {
    let s = source.trim().trim_matches('"');
    if is_url(s) {
        return s.to_string();
    }
    let p = PathBuf::from(s);
    if p.is_dir() { p.join(MANIFEST).to_string_lossy().into_owned() } else { s.to_string() }
}

/// latest.json 기준 상대 경로 풀기
fn resolve(manifest_at: &str, url: &str) -> String {
    if is_url(url) || PathBuf::from(url).is_absolute() || url.starts_with("\\\\") {
        return url.to_string();
    }
    if is_url(manifest_at) {
        let base = manifest_at.rsplit_once('/').map(|(b, _)| b).unwrap_or(manifest_at);
        format!("{base}/{url}")
    } else {
        PathBuf::from(manifest_at).parent().map(|d| d.join(url).to_string_lossy().into_owned()).unwrap_or_else(|| url.to_string())
    }
}

fn fetch(loc: &str, progress: Option<&AtomicU32>) -> Result<Vec<u8>, String> {
    if is_url(loc) {
        http::get(loc, progress)
    } else {
        std::fs::read(loc).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("파일을 찾을 수 없습니다: {loc}"),
            _ => format!("{loc}: {e}"),
        })
    }
}

fn check_now(source: &str) -> Result<Option<Info>, String> {
    let at = manifest_location(source);
    let body = fetch(&at, None)?;
    let body = String::from_utf8_lossy(&body);
    let m: Manifest = serde_json::from_str(body.trim_start_matches('\u{feff}')).map_err(|e| format!("latest.json 형식 오류: {e}"))?;
    if !newer(&m.version, CURRENT) {
        return Ok(None);
    }
    Ok(Some(Info { version: m.version.trim_start_matches(['v', 'V']).to_string(), setup: resolve(&at, &m.url), sha256: m.sha256.trim().to_ascii_lowercase(), notes: m.notes }))
}

/// 백그라운드에서 확인
pub fn check(source: String, ctx: eframe::egui::Context) -> Receiver<Msg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        clean_old_downloads();
        let r = check_now(&source);
        let _ = tx.send(Msg::Checked(r));
        ctx.request_repaint();
    });
    rx
}

/// 백그라운드에서 설치 파일 내려받기 (progress: 0~1000)
pub fn download(info: Info, ctx: eframe::egui::Context) -> (Receiver<Msg>, Arc<AtomicU32>) {
    let (tx, rx) = channel();
    let prog = Arc::new(AtomicU32::new(0));
    let p2 = prog.clone();
    std::thread::spawn(move || {
        let r = download_now(&info, &p2);
        let _ = tx.send(Msg::Downloaded(r));
        ctx.request_repaint();
    });
    (rx, prog)
}

fn download_now(info: &Info, prog: &AtomicU32) -> Result<PathBuf, String> {
    let data = fetch(&info.setup, Some(prog))?;
    if data.len() < 100_000 || &data[..2] != b"MZ" {
        return Err("내려받은 파일이 설치 파일이 아닙니다".into());
    }
    if !info.sha256.is_empty() {
        let got = sha256_hex(&data);
        if got != info.sha256 {
            return Err("설치 파일 검증(SHA-256) 실패: 파일이 손상되었거나 바뀌었습니다".into());
        }
    }
    let dir = std::env::temp_dir().join(TEMP_DIR);
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("DAKSLE-PDF-Editor-Setup-{}.exe", info.version));
    std::fs::write(&path, &data).map_err(|e| format!("임시 폴더에 저장 실패: {e}"))?;
    prog.store(1000, Ordering::Relaxed);
    Ok(path)
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// 설치 파일 실행. 설치형이면 조용히(/S) 덮어쓰고 다시 실행, zip(설치 없이)으로 쓰는 중이면 설치 화면을 보여 줌
pub fn run_installer(path: &std::path::Path, silent: bool) -> Result<(), String> {
    let mut c = std::process::Command::new(path);
    if silent {
        c.arg("/S");
    }
    c.spawn().map(|_| ()).map_err(|e| format!("설치 프로그램 실행 실패: {e}"))
}

/// 설치 프로그램으로 설치된 exe 인지 (zip 으로 풀어 쓰는 exe 는 false → 조용히 설치하면 다른 곳에 깔리므로)
#[cfg(windows)]
pub fn is_installed() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let key = w(UNINSTALL_KEY);
    let val = w("InstallLocation");
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // 한글 경로도 그대로 읽도록 reg.exe 출력(CP949) 대신 레지스트리 API 사용
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut len) };
    if r != 0 {
        return false;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let loc = String::from_utf16_lossy(&buf[..n]);
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_string_lossy().replace(r"\\?\", "")));
    exe_dir.is_some_and(|d| d.trim_end_matches('\\').to_lowercase() == loc.trim().trim_end_matches('\\').to_lowercase())
}

#[cfg(not(windows))]
pub fn is_installed() -> bool {
    true
}

/// 지난 업데이트 때 내려받은 설치 파일 지우기 (1시간 지난 것만: 막 끝난 설치 프로그램은 남겨 둠)
pub fn clean_old_downloads() {
    let dir = std::env::temp_dir().join(TEMP_DIR);
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 3600);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(windows)]
mod http {
    //! Windows 기본 HTTP(WinHTTP): 시스템 프록시와 Windows 인증서 저장소를 그대로 사용 (회사망 대응)
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Networking::WinHttp::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    struct H(*mut core::ffi::c_void);
    impl Drop for H {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    fn last_err(what: &str) -> String {
        let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        let hint = match code {
            12002 => " (시간 초과)",
            12007 => " (서버 이름을 찾을 수 없음: 인터넷 연결 확인)",
            12029 | 12030 => " (연결 실패)",
            12175 | 12045 | 12044 => " (보안 인증서 오류)",
            _ => "",
        };
        format!("{what} 실패: 오류 {code}{hint}")
    }

    pub fn get(url: &str, progress: Option<&AtomicU32>) -> Result<Vec<u8>, String> {
        unsafe {
            let wurl = w(url);
            let mut host = vec![0u16; 512];
            let mut path = vec![0u16; 4096];
            let mut uc: URL_COMPONENTS = std::mem::zeroed();
            uc.dwStructSize = std::mem::size_of::<URL_COMPONENTS>() as u32;
            uc.lpszHostName = host.as_mut_ptr();
            uc.dwHostNameLength = host.len() as u32;
            uc.lpszUrlPath = path.as_mut_ptr();
            uc.dwUrlPathLength = path.len() as u32;
            let mut extra = vec![0u16; 4096];
            uc.lpszExtraInfo = extra.as_mut_ptr();
            uc.dwExtraInfoLength = extra.len() as u32;
            if WinHttpCrackUrl(wurl.as_ptr(), 0, 0, &mut uc) == 0 {
                return Err(last_err("주소 해석"));
            }
            let mut object: Vec<u16> = path[..uc.dwUrlPathLength as usize].to_vec();
            object.extend_from_slice(&extra[..uc.dwExtraInfoLength as usize]);
            object.push(0);
            host.truncate(uc.dwHostNameLength as usize);
            host.push(0);

            let agent = w(concat!("DAKSLE-PDF-Editor/", env!("CARGO_PKG_VERSION")));
            // 4 = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY (Windows 8.1+: 시스템 프록시·PAC 자동)
            let mut ses = H(WinHttpOpen(agent.as_ptr(), 4, std::ptr::null(), std::ptr::null(), 0));
            if ses.0.is_null() {
                ses = H(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, std::ptr::null(), std::ptr::null(), 0));
            }
            if ses.0.is_null() {
                return Err(last_err("인터넷 연결 준비"));
            }
            WinHttpSetTimeouts(ses.0, 15_000, 15_000, 20_000, 60_000);
            let con = H(WinHttpConnect(ses.0, host.as_ptr(), uc.nPort, 0));
            if con.0.is_null() {
                return Err(last_err("서버 연결"));
            }
            let secure = if uc.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS { WINHTTP_FLAG_SECURE } else { 0 };
            let verb = w("GET");
            let req = H(WinHttpOpenRequest(con.0, verb.as_ptr(), object.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), secure));
            if req.0.is_null() {
                return Err(last_err("요청 준비"));
            }
            if WinHttpSendRequest(req.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) == 0 {
                return Err(last_err("요청 보내기"));
            }
            if WinHttpReceiveResponse(req.0, std::ptr::null_mut()) == 0 {
                return Err(last_err("응답 받기"));
            }
            let mut status: u32 = 0;
            let mut len = 4u32;
            WinHttpQueryHeaders(req.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), &mut status as *mut u32 as *mut _, &mut len, std::ptr::null_mut());
            if status != 200 {
                return Err(match status {
                    404 => "서버에 업데이트 파일이 없습니다 (404)".to_string(),
                    s => format!("서버 응답 오류 ({s})"),
                });
            }
            let mut total: u32 = 0;
            let mut len = 4u32;
            WinHttpQueryHeaders(req.0, WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), &mut total as *mut u32 as *mut _, &mut len, std::ptr::null_mut());
            let mut out = Vec::with_capacity(total as usize);
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut got = 0u32;
                if WinHttpReadData(req.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got) == 0 {
                    return Err(last_err("내려받기"));
                }
                if got == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..got as usize]);
                if let (Some(p), true) = (progress, total > 0) {
                    p.store(((out.len() as u64 * 1000) / total as u64).min(999) as u32, Ordering::Relaxed);
                }
            }
            Ok(out)
        }
    }
}

#[cfg(not(windows))]
mod http {
    //! 개발용(Linux): curl 사용
    use std::sync::atomic::AtomicU32;
    pub fn get(url: &str, _progress: Option<&AtomicU32>) -> Result<Vec<u8>, String> {
        let o = std::process::Command::new("curl").args(["-fsSL", "--max-time", "60", url]).output().map_err(|e| e.to_string())?;
        if o.status.success() { Ok(o.stdout) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(newer("0.13.0", "0.12.0"));
        assert!(newer("v0.12.1", "0.12.0"));
        assert!(newer("1.0", "0.99.9"));
        assert!(!newer("0.12.0", "0.12.0"));
        assert!(!newer("0.11.9", "0.12.0"));
    }

    #[test]
    fn relative_url() {
        assert_eq!(resolve("https://a.com/x/latest.json", "S.exe"), "https://a.com/x/S.exe");
        assert_eq!(resolve("https://a.com/x/latest.json", "https://b.com/S.exe"), "https://b.com/S.exe");
    }

    #[test]
    fn folder_source() {
        let d = std::env::temp_dir().join("pdfed-upd-test");
        let _ = std::fs::create_dir_all(&d);
        std::fs::write(d.join("latest.json"), r#"{"version":"99.0.0","url":"Setup.exe","sha256":"AB","notes":"n"}"#).unwrap();
        let i = check_now(d.to_str().unwrap()).unwrap().unwrap();
        assert_eq!(i.version, "99.0.0");
        assert_eq!(i.sha256, "ab");
        assert!(i.setup.ends_with("Setup.exe"));
        std::fs::write(d.join("latest.json"), r#"{"version":"0.1.0","url":"Setup.exe"}"#).unwrap();
        assert!(check_now(d.to_str().unwrap()).unwrap().is_none());
    }
}
