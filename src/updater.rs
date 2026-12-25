//! Manual GitHub Releases update checker & 1-click self-updater using native WinHTTP (zero extra crates).

use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::Win32::UI::Shell::{
    SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL};
use windows_core::{HSTRING, w};

pub const REPO_OWNER: &str = "Sady-Seventeenth";
pub const REPO_NAME: &str = "cmf-tray";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MAX_API_BYTES: usize = 512 * 1024;
const MAX_EXE_BYTES: usize = 15 * 1024 * 1024;
const MIN_EXE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub enum UpdateEvent {
    UpToDate(String),
    Downloading(String),
    ReadyToRestart { exe_path: PathBuf },
    OpenBrowser { tag: String, url: String },
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub html_url: String,
    pub exe_download_url: Option<String>,
}

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

pub fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = parts
        .next()
        .map(|s| s.parse::<u32>().ok())
        .unwrap_or(Some(0))?;
    Some((major, minor, patch))
}

pub fn is_newer(latest_tag: &str, current: &str) -> bool {
    match (parse_semver(latest_tag), parse_semver(current)) {
        (Some(latest), Some(cur)) => latest > cur,
        _ => false,
    }
}

fn split_https_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host.is_empty() || host.contains('@') || host.contains(':') {
        return None;
    }
    Some((host, path))
}

pub fn is_trusted_download_url(url: &str) -> bool {
    let Some((host, _)) = split_https_url(url) else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    )
}

/// Extracts a JSON string value for a given `"key"` starting from `from`.
fn extract_json_string(src: &str, key: &str, from: usize) -> Option<(String, usize)> {
    let needle = format!("\"{key}\"");
    let mut pos = from;
    while let Some(rel) = src[pos..].find(&needle) {
        let key_end = pos + rel + needle.len();
        let after_ws = src[key_end..].trim_start();
        let Some(after_colon) = after_ws.strip_prefix(':') else {
            pos = key_end;
            continue;
        };
        let after_val_ws = after_colon.trim_start();
        if !after_val_ws.starts_with('"') {
            pos = key_end;
            continue;
        }
        let val_start = src.len() - after_val_ws.len() + 1;
        let bytes = src.as_bytes();
        let mut i = val_start;
        let mut out = String::new();
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                match bytes[i] {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    other => out.push(other as char),
                }
                i += 1;
            } else if b == b'"' {
                return Some((out, i + 1));
            } else {
                // Advance safely by UTF-8 char
                let ch = src[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        return None;
    }
    None
}

/// Parses the minimal fields we need from GitHub's `/releases/latest` JSON payload.
pub fn parse_latest_release_json(body: &str) -> Option<ReleaseInfo> {
    let (tag_name, _) = extract_json_string(body, "tag_name", 0)?;

    // Top-level html_url (avoid author.html_url by matching `/releases/`)
    let mut html_url = format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/latest");
    let mut search = 0;
    while let Some((val, next)) = extract_json_string(body, "html_url", search) {
        if val.contains("/releases/") {
            html_url = val;
            break;
        }
        search = next;
    }

    // Prefer an asset ending with `cmftray.exe`, otherwise fall back to any `.exe` asset.
    let mut preferred: Option<String> = None;
    let mut fallback: Option<String> = None;
    let mut pos = 0;
    while let Some((val, next)) = extract_json_string(body, "browser_download_url", pos) {
        let lower = val.to_ascii_lowercase();
        if lower.ends_with("/cmftray.exe") {
            preferred = Some(val);
            break;
        } else if lower.ends_with(".exe") && fallback.is_none() {
            fallback = Some(val);
        }
        pos = next;
    }

    Some(ReleaseInfo {
        tag_name,
        html_url,
        exe_download_url: preferred.or(fallback),
    })
}

fn http_get_bytes(url: &str, is_api: bool, max_bytes: usize) -> Result<Vec<u8>, String> {
    let (host, path) = split_https_url(url).ok_or_else(|| "Недопустимый URL обновления.".to_string())?;
    let host_w = HSTRING::from(host);
    let path_w = HSTRING::from(path);

    unsafe {
        let session_raw = WinHttpOpen(
            w!("CmfTray/2.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        );
        if session_raw.is_null() {
            return Err("Не удалось инициализировать WinHTTP.".to_string());
        }
        let session = WinHttpHandle(session_raw);
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);

        let conn_raw = WinHttpConnect(session.0, &host_w, 443, 0);
        if conn_raw.is_null() {
            return Err("Не удалось подключиться к GitHub.".to_string());
        }
        let conn = WinHttpHandle(conn_raw);

        let req_raw = WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            &path_w,
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req_raw.is_null() {
            return Err("Не удалось создать HTTPS-запрос.".to_string());
        }
        let req = WinHttpHandle(req_raw);

        let api_hdr = w!("Accept: application/vnd.github+json\r\n");
        let headers = if is_api {
            Some(api_hdr.as_wide())
        } else {
            None
        };

        if WinHttpSendRequest(req.0, headers, None, 0, 0, 0).is_err() {
            return Err("Не удалось отправить запрос на GitHub. Проверьте интернет.".to_string());
        }
        if WinHttpReceiveResponse(req.0, std::ptr::null_mut()).is_err() {
            return Err("Нет ответа от GitHub.".to_string());
        }

        let mut status: u32 = 0;
        let mut status_len = size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some((&mut status as *mut u32).cast()),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .is_err()
        {
            return Err("Не удалось прочитать статус ответа GitHub.".to_string());
        }

        match status {
            200 => {}
            404 => return Err("Релизы на GitHub не найдены.".to_string()),
            403 => return Err("Превышен лимит запросов GitHub. Попробуйте позже.".to_string()),
            code => return Err(format!("Ошибка GitHub API (HTTP {code}).")),
        }

        let mut out = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(req.0, &mut avail).is_err() {
                return Err("Ошибка чтения данных обновления.".to_string());
            }
            if avail == 0 {
                break;
            }
            if out.len().saturating_add(avail as usize) > max_bytes {
                return Err("Размер ответа превышает допустимый лимит.".to_string());
            }
            let start = out.len();
            out.resize(start + avail as usize, 0);
            let mut read: u32 = 0;
            if WinHttpReadData(
                req.0,
                out[start..].as_mut_ptr().cast(),
                avail,
                &mut read,
            )
            .is_err()
            {
                return Err("Ошибка загрузки обновления.".to_string());
            }
            out.truncate(start + read as usize);
            if read == 0 {
                break;
            }
        }
        Ok(out)
    }
}

/// Removes a leftover `<current_exe>.old` created during a 1-click self-update,
/// and refreshes Windows Explorer's icon cache right after `--updated` restarts.
pub fn cleanup_old_binary(retry: bool) {
    if retry {
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old = exe.with_extension("exe.old");
    if !old.exists() {
        return;
    }
    let attempts = if retry { 6 } else { 1 };
    for i in 0..attempts {
        if fs::remove_file(&old).is_ok() {
            return;
        }
        if i + 1 < attempts {
            thread::sleep(Duration::from_millis(150));
        }
    }
}

fn apply_downloaded_update(exe_bytes: &[u8]) -> Result<PathBuf, String> {
    if exe_bytes.len() < MIN_EXE_BYTES || !exe_bytes.starts_with(b"MZ") {
        return Err("Скачанный файл повреждён или не является exe.".to_string());
    }
    let cur = std::env::current_exe().map_err(|_| "Не удалось определить путь к CmfTray.exe.".to_string())?;
    let new_path = cur.with_extension("exe.new");
    let old_path = cur.with_extension("exe.old");

    fs::write(&new_path, exe_bytes).map_err(|e| format!("Не удалось записать обновление: {e}"))?;
    let _ = fs::remove_file(&old_path);

    if let Err(e) = fs::rename(&cur, &old_path) {
        let _ = fs::remove_file(&new_path);
        return Err(format!("Не удалось заменить текущий файл: {e}"));
    }
    if let Err(e) = fs::rename(&new_path, &cur) {
        // Best-effort rollback so user is never left without the executable
        let _ = fs::rename(&old_path, &cur);
        let _ = fs::remove_file(&new_path);
        return Err(format!("Не удалось завершить установку обновления: {e}"));
    }
    Ok(cur)
}

fn push_event(hwnd_raw: isize, msg_id: u32, events: &Arc<Mutex<VecDeque<UpdateEvent>>>, ev: UpdateEvent) {
    if let Ok(mut q) = events.lock() {
        q.push_back(ev);
    }
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd_raw as *mut _)),
            msg_id,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

pub fn spawn_update_check(
    hwnd_raw: isize,
    msg_id: u32,
    events: Arc<Mutex<VecDeque<UpdateEvent>>>,
    in_flight: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let api_url = format!(
            "https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest"
        );
        let res = http_get_bytes(&api_url, true, MAX_API_BYTES).and_then(|bytes| {
            let text = String::from_utf8(bytes)
                .map_err(|_| "Некорректный ответ GitHub API.".to_string())?;
            parse_latest_release_json(&text)
                .ok_or_else(|| "Не удалось разобрать информацию о релизе.".to_string())
        });

        match res {
            Err(err) => {
                in_flight.store(false, Ordering::Release);
                push_event(hwnd_raw, msg_id, &events, UpdateEvent::Error(err));
            }
            Ok(info) => {
                if !is_newer(&info.tag_name, CURRENT_VERSION) {
                    in_flight.store(false, Ordering::Release);
                    push_event(
                        hwnd_raw,
                        msg_id,
                        &events,
                        UpdateEvent::UpToDate(CURRENT_VERSION.to_string()),
                    );
                    return;
                }

                if let Some(exe_url) = info.exe_download_url.filter(|u| is_trusted_download_url(u)) {
                    push_event(
                        hwnd_raw,
                        msg_id,
                        &events,
                        UpdateEvent::Downloading(info.tag_name.clone()),
                    );
                    match http_get_bytes(&exe_url, false, MAX_EXE_BYTES)
                        .and_then(|bytes| apply_downloaded_update(&bytes))
                    {
                        Ok(exe_path) => {
                            push_event(
                                hwnd_raw,
                                msg_id,
                                &events,
                                UpdateEvent::ReadyToRestart { exe_path },
                            );
                        }
                        Err(err) => {
                            in_flight.store(false, Ordering::Release);
                            push_event(hwnd_raw, msg_id, &events, UpdateEvent::Error(err));
                        }
                    }
                } else {
                    in_flight.store(false, Ordering::Release);
                    push_event(
                        hwnd_raw,
                        msg_id,
                        &events,
                        UpdateEvent::OpenBrowser {
                            tag: info.tag_name,
                            url: info.html_url,
                        },
                    );
                }
            }
        }
    });
}

pub fn open_url_in_browser(url: &str) {
    if !url.starts_with("https://github.com/") {
        return;
    }
    let hurl = HSTRING::from(url);
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &hurl, None, None, SW_SHOWNORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parses_v_prefix_and_suffixes() {
        assert_eq!(parse_semver("v1.1.1-ru"), Some((1, 1, 1)));
        assert_eq!(parse_semver("V2.0.0"), Some((2, 0, 0)));
        assert_eq!(parse_semver("2.1"), Some((2, 1, 0)));
        assert!(is_newer("v2.0.0", "1.1.1"));
        assert!(is_newer("v2.0.1", "2.0.0"));
        assert!(!is_newer("v1.1.1-ru", "2.0.0"));
        assert!(!is_newer("v2.0.0", "2.0.0"));
    }

    #[test]
    fn parses_github_latest_release_json() {
        let sample = r#"{
            "tag_name": "v2.1.0",
            "author": { "html_url": "https://github.com/someone" },
            "html_url": "https:\/\/github.com\/Sady-Seventeenth\/cmf-tray\/releases\/tag\/v2.1.0",
            "assets": [
                {
                    "name": "CmfTray.exe",
                    "browser_download_url": "https://github.com/Sady-Seventeenth/cmf-tray/releases/download/v2.1.0/CmfTray.exe"
                }
            ]
        }"#;
        let info = parse_latest_release_json(sample).expect("parse failed");
        assert_eq!(info.tag_name, "v2.1.0");
        assert_eq!(
            info.html_url,
            "https://github.com/Sady-Seventeenth/cmf-tray/releases/tag/v2.1.0"
        );
        assert_eq!(
            info.exe_download_url.as_deref(),
            Some("https://github.com/Sady-Seventeenth/cmf-tray/releases/download/v2.1.0/CmfTray.exe")
        );
    }

    #[test]
    fn trusted_url_rejects_http_and_foreign_hosts() {
        assert!(is_trusted_download_url(
            "https://github.com/Sady-Seventeenth/cmf-tray/releases/download/v2.0.0/CmfTray.exe"
        ));
        assert!(is_trusted_download_url(
            "https://objects.githubusercontent.com/some-asset"
        ));
        assert!(!is_trusted_download_url(
            "http://github.com/Sady-Seventeenth/cmf-tray/releases/download/v2.0.0/CmfTray.exe"
        ));
        assert!(!is_trusted_download_url(
            "https://evil.example.com/CmfTray.exe"
        ));
    }
}
