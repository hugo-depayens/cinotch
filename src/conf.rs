//! Настройки в %APPDATA%\CiNotch\config.json, токен GitHub и автозапуск.
use crate::util::wide_z;
use serde_json::{json, Value};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::*;

#[derive(Clone, Debug)]
pub struct Config {
    /// Организация GitHub; пусто — первая из доступных токену.
    pub org: String,
    /// Какие репозитории показывать; пусто — свежие сами.
    pub repos: Vec<String>,
    /// Учётка для `git credential fill`, если в Git их несколько.
    pub git_username: String,
    /// Свой токен; пусто — GITHUB_TOKEN или токен из Git.
    pub token: String,
    /// 0 — основной экран, дальше по порядку.
    pub monitor: u32,
    pub poll_seconds: u32,
    /// Сама раскрываться на новый коммит и смену статуса CI.
    pub peek: bool,
    pub hide_fullscreen: bool,
    pub glow: bool,
    /// Запуск вместе с Windows (раздел Run в реестре сверяется при каждом старте).
    pub autostart: bool,
    /// Ушко слева: «media» — что играет, «off».
    pub left: String,
    /// Ушко справа: «claude» — лимит Claude Code, «cpu» — температура, «load» — загрузка, «time», «off».
    pub right: String,
    /// Модель для «Спросить Claude»: «sonnet» или «haiku».
    pub ask_model: String,
    /// Горячая клавиша вопроса к Claude, например «ctrl+shift+c».
    pub hotkey: String,
    /// Горячая клавиша списка задач.
    pub todo_hotkey: String,
    /// Где у верхнего края стоит чёлка: «left», «center», «right».
    pub anchor: String,
    /// «Пульс»: до пяти адресов, которые проверяются раз в минуту (имя, адрес).
    pub health: Vec<(String, String)>,
    /// Живой остров: громкость, яркость, заряд, загрузки, сессии Claude.
    pub island: bool,
    /// Точки камеры и микрофона.
    pub privacy: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            org: String::new(),
            repos: Vec::new(),
            git_username: String::new(),
            token: String::new(),
            monitor: 0,
            poll_seconds: 30,
            peek: true,
            hide_fullscreen: true,
            glow: true,
            autostart: true,
            left: "media".into(),
            right: "claude".into(),
            ask_model: "sonnet".into(),
            hotkey: "ctrl+shift+c".into(),
            todo_hotkey: "ctrl+shift+t".into(),
            anchor: "center".into(),
            health: Vec::new(),
            island: true,
            privacy: true,
        }
    }
}

pub fn dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("CiNotch")
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

/// Настройки и признак первого запуска.
pub fn load() -> (Config, bool) {
    let Ok(bytes) = std::fs::read(path()) else {
        let c = Config::default();
        save(&c);
        return (c, true);
    };
    // Блокнот и PowerShell любят писать UTF-8 с BOM — без этого настройки молча сбросились бы.
    let text = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let v: Value = serde_json::from_slice(text).unwrap_or(Value::Null);
    let d = Config::default();
    let s = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let c = Config {
        org: s("org"),
        repos: v["repos"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
        git_username: s("git_username"),
        token: s("token"),
        monitor: v["monitor"].as_u64().unwrap_or(0) as u32,
        poll_seconds: v["poll_seconds"].as_u64().unwrap_or(d.poll_seconds as u64).clamp(10, 3600) as u32,
        peek: v["peek"].as_bool().unwrap_or(d.peek),
        hide_fullscreen: v["hide_fullscreen"].as_bool().unwrap_or(d.hide_fullscreen),
        glow: v["glow"].as_bool().unwrap_or(d.glow),
        autostart: v["autostart"].as_bool().unwrap_or(d.autostart),
        left: v["left"].as_str().map(String::from).unwrap_or(d.left),
        right: v["right"].as_str().map(String::from).unwrap_or(d.right),
        ask_model: v["ask_model"].as_str().map(String::from).unwrap_or(d.ask_model),
        hotkey: v["hotkey"].as_str().map(String::from).unwrap_or(d.hotkey),
        todo_hotkey: v["todo_hotkey"].as_str().map(String::from).unwrap_or(d.todo_hotkey),
        anchor: v["anchor"].as_str().map(String::from).unwrap_or(d.anchor),
        health: v["health"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| Some((x["name"].as_str().unwrap_or("").to_string(), x["url"].as_str()?.to_string()))).take(5).collect())
            .unwrap_or_default(),
        island: v["island"].as_bool().unwrap_or(d.island),
        privacy: v["privacy"].as_bool().unwrap_or(d.privacy),
    };
    (c, false)
}

pub fn save(c: &Config) {
    let v = json!({
        "org": c.org,
        "repos": c.repos,
        "git_username": c.git_username,
        "token": c.token,
        "monitor": c.monitor,
        "poll_seconds": c.poll_seconds,
        "peek": c.peek,
        "hide_fullscreen": c.hide_fullscreen,
        "glow": c.glow,
        "autostart": c.autostart,
        "left": c.left,
        "right": c.right,
        "ask_model": c.ask_model,
        "hotkey": c.hotkey,
        "todo_hotkey": c.todo_hotkey,
        "anchor": c.anchor,
        "health": c.health.iter().map(|(n, u)| json!({ "name": n, "url": u })).collect::<Vec<_>>(),
        "island": c.island,
        "privacy": c.privacy,
    });
    let _ = std::fs::create_dir_all(dir());
    if let Ok(text) = serde_json::to_string_pretty(&v) {
        let _ = std::fs::write(path(), text);
    }
}

/// Журнал ошибок в папке настроек (без токенов) — чтобы причину отказа было видно.
pub fn log_error(text: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir().join("errors.log")) {
        let _ = writeln!(f, "{} {text}", crate::util::now());
    }
}

/// Для `--diag`: какие записи GCM есть и что в них (только длина и начало префикса).
pub fn token_report(c: &Config) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    for t in [format!("git:https://{}@github.com", c.git_username), "git:https://github.com".to_string()] {
        out.push((t.clone(), read_cred(&t)));
    }
    out
}

fn read_cred(target: &str) -> Option<String> {
    use windows::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};
    unsafe {
        let name = wide_z(target);
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        if CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut cred).is_err() || cred.is_null() {
            return None;
        }
        let c = &*cred;
        let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
        let secret = if blob.len() >= 2 && blob[1] == 0 {
            String::from_utf16_lossy(&blob.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect::<Vec<_>>())
        } else {
            String::from_utf8_lossy(blob).to_string()
        };
        CredFree(cred as *const _);
        Some(secret.trim().to_string()).filter(|s| !s.is_empty())
    }
}

/// Все токены GitHub, которые есть на компьютере, по порядку: свой из настроек, переменные окружения,
/// записи Git Credential Manager (сначала нужной учётки, потом остальные), в крайнем случае `git credential fill`.
/// Если GitHub отклонит один — берём следующий.
pub fn token_candidates(c: &Config) -> Vec<String> {
    use windows::Win32::Security::Credentials::{CredEnumerateW, CredFree, CREDENTIALW};
    let mut out: Vec<String> = Vec::new();
    fn push(out: &mut Vec<String>, t: String) {
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    push(&mut out, c.token.clone());
    for k in ["GITHUB_TOKEN", "GH_TOKEN"] {
        push(&mut out, std::env::var(k).unwrap_or_default().trim().to_string());
    }
    let mut targets: Vec<String> = Vec::new();
    unsafe {
        let filter = wide_z("git:https://*github.com*");
        let (mut n, mut list): (u32, *mut *mut CREDENTIALW) = (0, std::ptr::null_mut());
        if CredEnumerateW(PCWSTR(filter.as_ptr()), None, &mut n, &mut list).is_ok() && !list.is_null() {
            for i in 0..n as usize {
                let cr = &**list.add(i);
                if let Ok(t) = cr.TargetName.to_string() {
                    targets.push(t);
                }
            }
            CredFree(list as *const _);
        }
    }
    let mine = format!("git:https://{}@github.com", c.git_username);
    targets.sort_by_key(|t| (!(!c.git_username.is_empty() && t.eq_ignore_ascii_case(&mine)), !t.contains('@'), t.clone()));
    for t in targets {
        if let Some(s) = read_cred(&t) {
            push(&mut out, s);
        }
    }
    if out.is_empty() {
        match git_token(c) {
            Ok(t) => push(&mut out, t),
            Err(e) => log_error(&format!("токен GitHub из git: {e}")),
        }
    }
    out
}

/// git.exe: из PATH, а если его там нет (окружение Проводника бывает урезанным) — из обычных мест установки.
fn git_exe() -> std::path::PathBuf {
    let candidates = [
        std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("Git").join("cmd").join("git.exe")),
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs").join("Git").join("cmd").join("git.exe")),
    ];
    let in_path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d.join("git.exe").exists())).unwrap_or(false);
    if in_path {
        return PathBuf::from("git");
    }
    candidates.into_iter().flatten().find(|p| p.exists()).unwrap_or_else(|| PathBuf::from("git"))
}

fn git_token(c: &Config) -> Result<String, String> {
    let mut input = String::from("protocol=https\nhost=github.com\n");
    if !c.git_username.is_empty() {
        input.push_str(&format!("username={}\n", c.git_username));
    }
    input.push('\n');
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let mut child = Command::new(git_exe())
        .args(["-c", "credential.interactive=false", "credential", "fill"])
        .current_dir(&home)
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|e| format!("git не запустился: {e}"))?;
    child.stdin.take().ok_or("нет stdin")?.write_all(input.as_bytes()).map_err(|e| format!("запись в git: {e}"))?;
    let out = child.wait_with_output().map_err(|e| format!("ожидание git: {e}"))?;
    let token = String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.strip_prefix("password=").map(|s| s.trim().to_string())).filter(|s| !s.is_empty());
    token.ok_or_else(|| {
        let err = String::from_utf8_lossy(&out.stderr);
        format!("git вернул {} без токена: {}", out.status, err.trim().chars().take(300).collect::<String>())
    })
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_NAME: PCWSTR = w!("CiNotch");


pub fn set_autostart(on: bool) {
    set_autostart_path(&std::env::current_exe().unwrap_or_default(), on);
}

pub fn set_autostart_path(exe: &std::path::Path, on: bool) {
    unsafe {
        if on {
            let v = wide_z(&format!("\"{}\"", exe.display()));
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, REG_SZ.0, Some(v.as_ptr() as *const _), (v.len() * 2) as u32);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME);
        }
    }
}
