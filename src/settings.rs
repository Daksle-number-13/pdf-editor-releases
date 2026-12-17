//! 설정 저장 (%APPDATA%\DAKSLE PDF Editor\settings.json)

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// 실행할 때와 하루에 한 번 새 버전 확인
    pub update_auto: bool,
    /// latest.json 이 있는 https 주소 또는 공유 폴더 경로 (비우면 기본 주소)
    pub update_source: String,
    /// "이 버전 건너뛰기"로 고른 버전
    pub update_skip: String,
    /// 어두운 화면 (None: Windows 설정 따름)
    pub dark: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { update_auto: true, update_source: String::new(), update_skip: String::new(), dark: None }
    }
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("DAKSLE PDF Editor").join("settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }
}
