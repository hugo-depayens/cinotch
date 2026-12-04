//! Живой статус сессий Claude Code через его хуки. Claude Code на каждое событие (старт, вопрос,
//! «нужно разрешение», «закончил», выход) запускает `ci-notch.exe --hook` и пишет JSON в stdin;
//! мы коротко пересказываем его окну чёлки через WM_COPYDATA и сразу выходим. Ни сети, ни токенов.
#![allow(dead_code)]
use crate::util::now;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SendMessageTimeoutW, SetForegroundWindow, ShowWindow, SMTO_ABORTIFHUNG,
    SW_RESTORE, WM_COPYDATA,
};

/// dwData у WM_COPYDATA от `--hook`.
pub const COPYDATA_ID: usize = 0xC1A0DE;
/// Больше из stdin не берём: вставленный в вопрос мегабайт текста нам не нужен.
const CAP: usize = 256 * 1024;
/// Сколько сессий держим в списке.
const MAX: usize = 12;
/// Закрытая сессия висит в списке ещё 10 минут.
const ENDED_TTL: i64 = 600;
/// На что ставим хуки.
const EVENTS: [&str; 5] = ["SessionStart", "UserPromptSubmit", "Notification", "Stop", "SessionEnd"];
const ANCESTORS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum SessState {
    Working,
    Waiting,
    Done,
    Ended,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    /// Имя папки проекта.
    pub project: String,
    pub cwd: String,
    pub state: SessState,
    /// Последнее «нужно разрешение…» или первая строка последнего вопроса.
    pub message: String,
    /// С какого момента (Unix) сессия в этом состоянии.
    pub since: i64,
    /// Предки процесса хука, от ближнего к дальнему: bash → claude → терминал…
    pub pids: Vec<u32>,
}

/// Что показать в островке (None — ничего).
#[derive(Clone, Debug, PartialEq)]
pub enum Announce {
    Done(String),
    Waiting(String, String),
}

// ---------- `ci-notch.exe --hook` ----------

/// Точка входа хука: прочитать stdin, переслать чёлке, выйти. В stdout не пишем ничего —
/// у некоторых событий Claude Code показывает его модели.
pub fn hook_cli() {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        return;
    }
    // Читаем в потоке: если пишущий не закроет stdin, через 2 с просто уходим.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        let mut seen = 0usize;
        let mut inp = std::io::stdin().lock();
        loop {
            match inp.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    seen += n;
                    let k = n.min(CAP - buf.len());
                    buf.extend_from_slice(&chunk[..k]);
                    // Сверх лимита дочитываем впустую, чтобы Claude Code не получил обрыв трубы.
                    if seen > 16 * CAP {
                        break;
                    }
                }
            }
        }
        let _ = tx.send(buf);
    });
    let Ok(raw) = rx.recv_timeout(Duration::from_secs(2)) else { std::process::exit(0) };
    if raw.iter().all(|b| b.is_ascii_whitespace()) {
        return;
    }
    if let Some(p) = build_payload(&raw, &ancestors(), now()) {
        send(&p);
    }
}

/// JSON хука → короткая посылка чёлке. None — событие нам неинтересно.
pub fn build_payload(raw: &[u8], pids: &[u32], at: i64) -> Option<Vec<u8>> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    let event = v["hook_event_name"].as_str()?;
    let id = v["session_id"].as_str().filter(|s| !s.is_empty())?;
    if event == "SubagentStop" {
        return None;
    }
    let cwd = v["cwd"].as_str().unwrap_or("");
    if own_cwd(cwd) {
        return None;
    }
    let message = match event {
        "Notification" => clip(v["message"].as_str().unwrap_or(""), 300),
        "UserPromptSubmit" => first_line(v["prompt"].as_str().unwrap_or("")),
        _ => String::new(),
    };
    // Подвид: тип уведомления, причина старта или выхода.
    let kind = v["notification_type"].as_str().or(v["source"].as_str()).or(v["reason"].as_str()).unwrap_or("");
    let p = json!({ "event": event, "session_id": id, "cwd": cwd, "message": message, "kind": kind, "pids": pids, "at": at });
    Some(p.to_string().into_bytes())
}

fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

fn first_line(s: &str) -> String {
    clip(s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(""), 160)
}

/// Цепочка предков нашего процесса (Toolhelp32), от родителя вверх.
fn ancestors() -> Vec<u32> {
    let mut all: Vec<(u32, u32)> = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Vec::new() };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            all.push((e.th32ProcessID, e.th32ParentProcessID));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    let mut out = Vec::new();
    let mut cur = unsafe { GetCurrentProcessId() };
    for _ in 0..ANCESTORS {
        let Some(&(_, parent)) = all.iter().find(|(p, _)| *p == cur) else { break };
        // Родитель мог умереть, а его номер — достаться другому: петли обрываем.
        if parent == 0 || parent == cur || out.contains(&parent) {
            break;
        }
        out.push(parent);
        cur = parent;
    }
    out
}

/// Передать посылку окну чёлки. Чёлка не запущена или зависла — молча выходим.
pub fn send(payload: &[u8]) {
    unsafe {
        let Ok(h) = FindWindowW(w!("CiNotchWindow"), PCWSTR::null()) else { return };
        let cds = COPYDATASTRUCT { dwData: COPYDATA_ID, cbData: payload.len() as u32, lpData: payload.as_ptr() as *mut _ };
        let _ = SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, 500, None);
    }
}

/// Для wndproc чёлки: байты WM_COPYDATA от `--hook` (None — чужое сообщение). Обработчик возвращает 1.
pub unsafe fn copydata<'a>(lp: LPARAM) -> Option<&'a [u8]> {
    let c = (lp.0 as *const COPYDATASTRUCT).as_ref()?;
    if c.dwData != COPYDATA_ID || c.lpData.is_null() || c.cbData as usize > 2 * CAP {
        return None;
    }
    Some(std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize))
}

// ---------- список сессий ----------

/// «C:\Users\x\» и «/c/Users/x» → «c:/users/x».
fn norm(p: &str) -> String {
    let mut s = p.replace('\\', "/").to_lowercase();
    let b = s.as_bytes();
    if b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/') {
        s = format!("{}:{}", b[1] as char, &s[2..]);
    }
    s.trim_end_matches('/').to_string()
}

/// Свой «Спросить Claude» запускает claude в папке настроек чёлки — его не показываем.
fn own_cwd(cwd: &str) -> bool {
    if cwd.is_empty() {
        return false;
    }
    let (c, own) = (norm(cwd), norm(&crate::conf::dir().to_string_lossy()));
    !own.is_empty() && (c == own || c.starts_with(&format!("{own}/")))
}

fn project_name(cwd: &str) -> String {
    cwd.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or("Claude Code").to_string()
}

/// Уведомления «ждёт человека». Прочие (idle_prompt, auth_success, квоты…) не трогают состояние.
fn waiting_kind(kind: &str) -> bool {
    matches!(kind, "" | "permission_prompt" | "elicitation_dialog" | "elicitation_url_dialog" | "agent_needs_input")
}

/// Убрать сессии, закрытые больше 10 минут назад. Можно звать по таймеру.
pub fn prune(list: &mut Vec<Session>, now: i64) {
    list.retain(|s| !(s.state == SessState::Ended && now - s.since >= ENDED_TTL));
}

/// Посылка от `--hook` → список сессий и что объявить.
pub fn apply(list: &mut Vec<Session>, payload: &[u8], now: i64) -> Option<Announce> {
    prune(list, now);
    let v: Value = serde_json::from_slice(payload).ok()?;
    let ev = v["event"].as_str()?;
    let id = v["session_id"].as_str().filter(|s| !s.is_empty())?;
    let cwd = v["cwd"].as_str().unwrap_or("");
    if own_cwd(cwd) {
        return None;
    }
    let msg = v["message"].as_str().unwrap_or("").trim();
    let state = match ev {
        "SessionStart" | "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => SessState::Working,
        "Notification" if waiting_kind(v["kind"].as_str().unwrap_or("")) => SessState::Waiting,
        "Stop" => SessState::Done,
        "SessionEnd" => SessState::Ended,
        _ => return None,
    };
    let pos = list.iter().position(|s| s.id == id);
    if pos.is_none() && state == SessState::Ended {
        return None;
    }
    let mut s = match pos {
        Some(i) => list.remove(i),
        None => Session { id: id.to_string(), project: String::new(), cwd: String::new(), state: state.clone(), message: String::new(), since: now, pids: Vec::new() },
    };
    if s.state != state || ev == "UserPromptSubmit" {
        s.since = now;
    }
    s.state = state.clone();
    if !cwd.is_empty() || s.project.is_empty() {
        s.cwd = cwd.to_string();
        s.project = project_name(cwd);
    }
    if !msg.is_empty() && matches!(ev, "UserPromptSubmit" | "Notification") {
        s.message = msg.to_string();
    }
    let pids: Vec<u32> = v["pids"].as_array().map(|a| a.iter().filter_map(|p| p.as_u64().map(|p| p as u32)).collect()).unwrap_or_default();
    if !pids.is_empty() {
        s.pids = pids;
    }
    let ann = match state {
        SessState::Done => Some(Announce::Done(s.project.clone())),
        SessState::Waiting => Some(Announce::Waiting(s.project.clone(), s.message.clone())),
        _ => None,
    };
    list.insert(0, s);
    // Сверх 12 первыми уходят закрытые, потом самые давние.
    while list.len() > MAX {
        let i = list.iter().rposition(|s| s.state == SessState::Ended).unwrap_or(list.len() - 1);
        list.remove(i);
    }
    ann
}

// ---------- вывести окно сессии вперёд ----------

unsafe extern "system" fn enum_cb(h: HWND, lp: LPARAM) -> BOOL {
    let v = &mut *(lp.0 as *mut Vec<(u32, i64, HWND)>);
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, Some(&mut pid));
    let mut r = RECT::default();
    if IsWindowVisible(h).as_bool() && GetWindowRect(h, &mut r).is_ok() {
        let (w, hh) = ((r.right - r.left) as i64, (r.bottom - r.top) as i64);
        // Невидимые служебные окна бывают «видимыми» 0×0 — отсекаем мелочь.
        if w >= 120 && hh >= 60 {
            v.push((pid, w * hh, h));
        }
    }
    BOOL(1)
}

fn alt(up: bool) {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_MENU, wScan: 0x38, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

/// Окно терминала или приложения, где идёт сессия: первый предок с видимым окном (самым крупным).
/// Фокус забираем приёмом с Alt, как в tg.rs. Вкладку в терминале выбрать не можем — только окно.
pub fn focus(s: &Session) -> bool {
    let me = unsafe { GetCurrentProcessId() };
    let mut wins: Vec<(u32, i64, HWND)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut wins as *mut _ as isize));
    }
    for &pid in &s.pids {
        if pid == 0 || pid == me {
            continue;
        }
        if let Some(&(_, _, h)) = wins.iter().filter(|w| w.0 == pid).max_by_key(|w| w.1) {
            unsafe {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                alt(false);
                let _ = SetForegroundWindow(h);
                alt(true);
            }
            return true;
        }
    }
    false
}

// ---------- установка в settings.json ----------

/// ~/.claude/settings.json (или $CLAUDE_CONFIG_DIR/settings.json).
pub fn settings_path() -> PathBuf {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join(".claude")))
        .unwrap_or_else(|| PathBuf::from(".claude"));
    dir.join("settings.json")
}

/// Команда хука. Без пробелов и спецсимволов путь не кавычим — так он работает и в Git Bash,
/// и в PowerShell (если Git Bash нет); с ними — в кавычках для Git Bash.
fn command_for(exe: &Path) -> String {
    let p = exe.to_string_lossy().replace('\\', "/");
    if p.chars().all(|c| c.is_alphanumeric() || "/:._-".contains(c)) {
        format!("{p} --hook")
    } else {
        format!("\"{p}\" --hook")
    }
}

fn handler(exe: &Path) -> J {
    J::Obj(vec![("type".into(), J::Str("command".into())), ("command".into(), J::Str(command_for(exe))), ("timeout".into(), J::Num("5".into()))])
}

fn is_ours(h: &J) -> bool {
    match h.get("command") {
        Some(J::Str(c)) => {
            let c = c.to_lowercase();
            c.contains("ci-notch") && c.contains("--hook")
        }
        _ => false,
    }
}

/// Прочитать настройки: (документ, был ли файл, был ли перевод строки в конце).
fn load_settings(path: &Path) -> Result<(J, bool, bool), String> {
    match std::fs::read(path) {
        Ok(b) => {
            let s = String::from_utf8(b).map_err(|_| "settings.json не в UTF-8".to_string())?;
            let s = s.trim_start_matches('\u{feff}');
            if s.trim().is_empty() {
                return Ok((J::Obj(Vec::new()), true, true));
            }
            let j = parse(s)?;
            if !matches!(j, J::Obj(_)) {
                return Err("settings.json — не объект".into());
            }
            Ok((j, true, s.ends_with('\n')))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((J::Obj(Vec::new()), false, true)),
        Err(e) => Err(format!("settings.json: {e}")),
    }
}

fn save_settings(path: &Path, j: &J, nl: bool) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("папка настроек: {e}"))?;
    }
    let mut s = String::new();
    write_j(j, 0, &mut s);
    if nl {
        s.push('\n');
    }
    let tmp = path.with_extension("json.cinotch-tmp");
    std::fs::write(&tmp, s).map_err(|e| format!("запись: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("запись: {e}")
    })
}

fn backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".cinotch-bak");
    PathBuf::from(s)
}

/// Убрать наши обработчики из массива групп события. keep — оставить первый найденный, заменив на него.
/// Группы, опустевшие из-за нас, удаляются. Возвращает, был ли наш обработчик.
fn strip(groups: &mut Vec<J>, keep: Option<&J>) -> bool {
    let mut found = false;
    groups.retain_mut(|g| {
        let Some(J::Arr(hs)) = g.get_mut("hooks") else { return true };
        let before = hs.len();
        let mut out = Vec::with_capacity(before);
        for h in hs.drain(..) {
            if !is_ours(&h) {
                out.push(h);
            } else if !found {
                found = true;
                if let Some(k) = keep {
                    out.push(k.clone());
                }
            }
        }
        let removed = out.len() < before;
        *hs = out;
        !(removed && hs.is_empty())
    });
    found
}

/// Вписать хуки чёлки в settings.json, не трогая остального. Повторный вызов ничего не меняет.
pub fn install_at(path: &Path, exe: &Path) -> Result<(), String> {
    let (mut root, existed, nl) = load_settings(path)?;
    let orig = root.clone();
    let h = handler(exe);
    {
        let hooks = root.entry("hooks", J::Obj(Vec::new())).ok_or("settings.json: hooks — не объект")?;
        for ev in EVENTS {
            let Some(J::Arr(groups)) = hooks.entry(ev, J::Arr(Vec::new())) else {
                return Err(format!("settings.json: hooks.{ev} — не массив"));
            };
            // Старую запись чёлки (другой путь, другие поля) заменяем на месте.
            if !strip(groups, Some(&h)) {
                groups.push(J::Obj(vec![("hooks".into(), J::Arr(vec![h.clone()]))]));
            }
        }
    }
    if existed && root == orig {
        return Ok(());
    }
    let bak = backup_path(path);
    if existed && !bak.exists() {
        std::fs::copy(path, &bak).map_err(|e| format!("резервная копия: {e}"))?;
    }
    save_settings(path, &root, nl)
}

/// Убрать хуки чёлки. Чужие хуки и ключи остаются; пустое, что осталось после нас, удаляется.
pub fn uninstall_at(path: &Path) -> Result<(), String> {
    let (mut root, existed, nl) = load_settings(path)?;
    if !existed {
        return Ok(());
    }
    let orig = root.clone();
    let mut drop_hooks = false;
    if let Some(J::Obj(evs)) = root.get_mut("hooks") {
        evs.retain_mut(|(_, v)| match v {
            J::Arr(groups) => !(strip(groups, None) && groups.is_empty()),
            _ => true,
        });
        drop_hooks = evs.is_empty();
    }
    if drop_hooks && root != orig {
        if let J::Obj(kv) = &mut root {
            kv.retain(|(k, _)| k != "hooks");
        }
    }
    if root == orig {
        return Ok(());
    }
    save_settings(path, &root, nl)
}

/// Стоят ли хуки чёлки на всех нужных событиях.
pub fn installed_at(path: &Path) -> bool {
    let Ok((root, true, _)) = load_settings(path) else { return false };
    let Some(hooks) = root.get("hooks") else { return false };
    EVENTS.iter().all(|ev| match hooks.get(ev) {
        Some(J::Arr(groups)) => groups.iter().any(|g| matches!(g.get("hooks"), Some(J::Arr(hs)) if hs.iter().any(is_ours))),
        _ => false,
    })
}

// ---------- разрешения из чёлки (по желанию) ----------
// Отдельный хук PermissionRequest с командой `--perm`: обычные хуки (`--hook`) он не трогает,
// а они — его. Ставится и снимается только кнопкой в настройках.

const PERM_EVENT: &str = "PermissionRequest";

fn is_perm(h: &J) -> bool {
    match h.get("command") {
        Some(J::Str(c)) => {
            let c = c.to_lowercase();
            c.contains("ci-notch") && c.contains("--perm")
        }
        _ => false,
    }
}

fn perm_handler(exe: &Path, wait: u32) -> J {
    let cmd = command_for(exe).replace(" --hook", " --perm");
    // Claude Code ждёт хук чуть дольше, чем мы ждём ответа в чёлке.
    J::Obj(vec![("type".into(), J::Str("command".into())), ("command".into(), J::Str(cmd)), ("timeout".into(), J::Num((wait + 5).to_string()))])
}

/// Убрать (или заменить на `keep`) наши обработчики разрешений в массиве групп.
fn strip_perm(groups: &mut Vec<J>, keep: Option<&J>) -> bool {
    let mut found = false;
    groups.retain_mut(|g| {
        let Some(J::Arr(hs)) = g.get_mut("hooks") else { return true };
        let before = hs.len();
        let mut out = Vec::with_capacity(before);
        for h in hs.drain(..) {
            if !is_perm(&h) {
                out.push(h);
            } else if !found {
                found = true;
                if let Some(k) = keep {
                    out.push(k.clone());
                }
            }
        }
        let removed = out.len() < before;
        *hs = out;
        !(removed && hs.is_empty())
    });
    found
}

/// Вписать хук разрешений. Остальное в settings.json не меняется; копия прежнего файла — рядом.
pub fn perm_install_at(path: &Path, exe: &Path, wait: u32) -> Result<(), String> {
    let (mut root, existed, nl) = load_settings(path)?;
    let orig = root.clone();
    let h = perm_handler(exe, wait);
    {
        let hooks = root.entry("hooks", J::Obj(Vec::new())).ok_or("settings.json: hooks — не объект")?;
        let Some(J::Arr(groups)) = hooks.entry(PERM_EVENT, J::Arr(Vec::new())) else {
            return Err(format!("settings.json: hooks.{PERM_EVENT} — не массив"));
        };
        if !strip_perm(groups, Some(&h)) {
            groups.push(J::Obj(vec![("hooks".into(), J::Arr(vec![h.clone()]))]));
        }
    }
    if existed && root == orig {
        return Ok(());
    }
    let bak = backup_path(path);
    if existed && !bak.exists() {
        std::fs::copy(path, &bak).map_err(|e| format!("резервная копия: {e}"))?;
    }
    save_settings(path, &root, nl)
}

/// Снять хук разрешений; пустое после нас удаляется.
pub fn perm_uninstall_at(path: &Path) -> Result<(), String> {
    let (mut root, existed, nl) = load_settings(path)?;
    if !existed {
        return Ok(());
    }
    let orig = root.clone();
    let mut drop_hooks = false;
    if let Some(J::Obj(evs)) = root.get_mut("hooks") {
        evs.retain_mut(|(k, v)| match v {
            J::Arr(groups) if k == PERM_EVENT => !(strip_perm(groups, None) && groups.is_empty()),
            _ => true,
        });
        drop_hooks = evs.is_empty();
    }
    if drop_hooks && root != orig {
        if let J::Obj(kv) = &mut root {
            kv.retain(|(k, _)| k != "hooks");
        }
    }
    if root == orig {
        return Ok(());
    }
    save_settings(path, &root, nl)
}

pub fn perm_installed_at(path: &Path) -> bool {
    let Ok((root, true, _)) = load_settings(path) else { return false };
    match root.get("hooks").and_then(|h| h.get(PERM_EVENT)) {
        Some(J::Arr(groups)) => groups.iter().any(|g| matches!(g.get("hooks"), Some(J::Arr(hs)) if hs.iter().any(is_perm))),
        _ => false,
    }
}

/// Папка ответов чёлки на запросы разрешений.
pub fn perm_dir() -> PathBuf {
    crate::conf::dir().join("perm")
}

/// Коротко, что просит Claude: команда, файл или адрес.
pub fn perm_detail(tool: &str, input: &Value) -> String {
    let pick = ["command", "file_path", "path", "url", "pattern", "description", "prompt"].iter().find_map(|k| input[*k].as_str().filter(|s| !s.is_empty()));
    match pick {
        Some(s) => clip(&first_line(s), 160),
        None if tool.is_empty() => String::new(),
        None => clip(&input.to_string(), 160),
    }
}

/// Решение для Claude Code: разрешить или отклонить.
pub fn perm_output(allow: bool) -> String {
    let decision = if allow { json!({ "behavior": "allow" }) } else { json!({ "behavior": "deny", "message": crate::i18n::tr("Отклонено в CiNotch") }) };
    json!({ "hookSpecificOutput": { "hookEventName": PERM_EVENT, "decision": decision } }).to_string()
}

/// `ci-notch.exe --perm`: показать запрос в чёлке и подождать ответа. Не ответили, чёлки нет
/// или ждать выключено — ничего не печатаем, и Claude Code спросит в терминале как обычно.
pub fn perm_cli() {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::stdin().lock().take(CAP as u64).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let Ok(raw) = rx.recv_timeout(Duration::from_secs(2)) else { std::process::exit(0) };
    let Ok(v) = serde_json::from_slice::<Value>(&raw) else { return };
    let cwd = v["cwd"].as_str().unwrap_or("");
    if own_cwd(cwd) {
        return;
    }
    let cfg = crate::conf::load().0;
    let wait = cfg.perm_wait;
    if wait == 0 || !cfg.claude {
        return;
    }
    let tool = v["tool_name"].as_str().unwrap_or("").to_string();
    let id = format!("{}-{}", unsafe { GetCurrentProcessId() }, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let ask = json!({ "event": "PermAsk", "id": id, "project": project_name(cwd), "tool": tool, "detail": perm_detail(&tool, &v["tool_input"]), "wait": wait, "session_id": v["session_id"], "at": now() });
    let dir = perm_dir();
    let _ = std::fs::create_dir_all(&dir);
    let answer = dir.join(&id);
    if !send_checked(ask.to_string().as_bytes()) {
        return;
    }
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(wait as u64) {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(a) = std::fs::read_to_string(&answer) {
            let _ = std::fs::remove_file(&answer);
            match a.trim() {
                "allow" => println!("{}", perm_output(true)),
                "deny" => println!("{}", perm_output(false)),
                _ => {}
            }
            return;
        }
    }
    // Не дождались — убрать кнопки из чёлки; спросит терминал.
    send(json!({ "event": "PermGone", "id": id }).to_string().as_bytes());
}

/// Как `send`, но говорит, дошла ли посылка (окно чёлки есть и ответило).
fn send_checked(payload: &[u8]) -> bool {
    unsafe {
        let Ok(h) = FindWindowW(w!("CiNotchWindow"), PCWSTR::null()) else { return false };
        let cds = COPYDATASTRUCT { dwData: COPYDATA_ID, cbData: payload.len() as u32, lpData: payload.as_ptr() as *mut _ };
        let mut res = 0usize;
        SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, 500, Some(&mut res)).0 != 0 && res == 1
    }
}

// ---------- JSON с сохранением порядка ключей ----------
// serde_json без preserve_order сортирует ключи — настройки человека перемешались бы.
// Поэтому свой крошечный разбор: объекты — списки пар, числа — как были написаны.

#[derive(Clone, Debug, PartialEq)]
enum J {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    fn get(&self, k: &str) -> Option<&J> {
        match self {
            J::Obj(kv) => kv.iter().find(|(a, _)| a == k).map(|(_, v)| v),
            _ => None,
        }
    }
    fn get_mut(&mut self, k: &str) -> Option<&mut J> {
        match self {
            J::Obj(kv) => kv.iter_mut().find(|(a, _)| a == k).map(|(_, v)| v),
            _ => None,
        }
    }
    /// Значение ключа объекта; нет ключа — дописать в конец. None — значение не того типа.
    fn entry(&mut self, k: &str, default: J) -> Option<&mut J> {
        let J::Obj(kv) = self else { return None };
        let i = match kv.iter().position(|(a, _)| a == k) {
            Some(i) => i,
            None => {
                kv.push((k.to_string(), default.clone()));
                kv.len() - 1
            }
        };
        let v = &mut kv[i].1;
        (std::mem::discriminant(v) == std::mem::discriminant(&default)).then_some(v)
    }
}

fn parse(s: &str) -> Result<J, String> {
    let mut p = P { s: s.as_bytes(), src: s, i: 0 };
    let v = p.value(0)?;
    p.ws();
    if p.i != p.s.len() {
        return Err(p.err());
    }
    Ok(v)
}

struct P<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
}

impl P<'_> {
    fn err(&self) -> String {
        format!("settings.json не разобрать (символ {})", self.i)
    }
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn lit(&mut self, w: &str, v: J) -> Result<J, String> {
        if self.s[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            Ok(v)
        } else {
            Err(self.err())
        }
    }
    fn string(&mut self) -> Result<String, String> {
        let start = self.i;
        self.i += 1;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'\\' => self.i += 2,
                b'"' => {
                    self.i += 1;
                    return serde_json::from_str(&self.src[start..self.i]).map_err(|_| self.err());
                }
                _ => self.i += 1,
            }
        }
        Err(self.err())
    }
    fn value(&mut self, depth: usize) -> Result<J, String> {
        self.ws();
        if depth > 128 || self.i >= self.s.len() {
            return Err(self.err());
        }
        match self.s[self.i] {
            b'{' => {
                self.i += 1;
                let mut kv = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(J::Obj(kv));
                }
                loop {
                    self.ws();
                    if self.s.get(self.i) != Some(&b'"') {
                        return Err(self.err());
                    }
                    let k = self.string()?;
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return Err(self.err());
                    }
                    self.i += 1;
                    kv.push((k, self.value(depth + 1)?));
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(J::Obj(kv));
                        }
                        _ => return Err(self.err()),
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(J::Arr(a));
                }
                loop {
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(J::Arr(a));
                        }
                        _ => return Err(self.err()),
                    }
                }
            }
            b'"' => Ok(J::Str(self.string()?)),
            b't' => self.lit("true", J::Bool(true)),
            b'f' => self.lit("false", J::Bool(false)),
            b'n' => self.lit("null", J::Null),
            _ => {
                let start = self.i;
                while self.i < self.s.len() && matches!(self.s[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    self.i += 1;
                }
                let n = &self.src[start..self.i];
                if n.is_empty() || n.parse::<f64>().is_err() {
                    return Err(self.err());
                }
                Ok(J::Num(n.to_string()))
            }
        }
    }
}

/// Как JSON.stringify(v, null, 2) — так settings.json пишет сам Claude Code.
fn write_j(j: &J, ind: usize, out: &mut String) {
    let pad = |n: usize, out: &mut String| out.extend(std::iter::repeat(' ').take(n));
    match j {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(n),
        J::Str(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        J::Arr(a) if a.is_empty() => out.push_str("[]"),
        J::Obj(kv) if kv.is_empty() => out.push_str("{}"),
        J::Arr(a) => {
            out.push_str("[\n");
            for (i, v) in a.iter().enumerate() {
                pad(ind + 2, out);
                write_j(v, ind + 2, out);
                out.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
            }
            pad(ind, out);
            out.push(']');
        }
        J::Obj(kv) => {
            out.push_str("{\n");
            for (i, (k, v)) in kv.iter().enumerate() {
                pad(ind + 2, out);
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push_str(": ");
                write_j(v, ind + 2, out);
                out.push_str(if i + 1 < kv.len() { ",\n" } else { "\n" });
            }
            pad(ind, out);
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(event: &str, id: &str, cwd: &str, extra: Value) -> Vec<u8> {
        let mut v = json!({ "hook_event_name": event, "session_id": id, "cwd": cwd });
        if let (Value::Object(a), Value::Object(b)) = (&mut v, extra) {
            a.extend(b);
        }
        build_payload(v.to_string().as_bytes(), &[30, 20, 10], 1).unwrap_or_default()
    }

    #[test]
    fn payload_round_trip() {
        let raw = br#"{"hook_event_name":"UserPromptSubmit","session_id":"s1","cwd":"C:\\Work\\demo","prompt":"\n  fix the build\nsecond line"}"#;
        let p = build_payload(raw, &[7, 8], 42).unwrap();
        let v: Value = serde_json::from_slice(&p).unwrap();
        assert_eq!(v["event"], "UserPromptSubmit");
        assert_eq!(v["message"], "fix the build");
        assert_eq!(v["pids"], json!([7, 8]));
        assert_eq!(v["at"], 42);
        let mut l = Vec::new();
        assert_eq!(apply(&mut l, &p, 100), None);
        assert_eq!(l[0].project, "demo");
        assert_eq!(l[0].pids, vec![7, 8]);
        assert_eq!(l[0].state, SessState::Working);
        assert!(build_payload(b"{\"hook_event_name\":\"SubagentStop\",\"session_id\":\"s1\"}", &[], 0).is_none());
        assert!(build_payload(b"not json", &[], 0).is_none());
        assert!(build_payload(b"{\"hook_event_name\":\"Stop\"}", &[], 0).is_none());
    }

    #[test]
    fn ancestors_and_copydata() {
        let a = ancestors();
        assert!(!a.is_empty() && a.len() <= ANCESTORS);
        assert!(!a.contains(&unsafe { GetCurrentProcessId() }));
        let p = b"{\"event\":\"Stop\"}";
        let cds = COPYDATASTRUCT { dwData: COPYDATA_ID, cbData: p.len() as u32, lpData: p.as_ptr() as *mut _ };
        assert_eq!(unsafe { copydata(LPARAM(&cds as *const _ as isize)) }, Some(&p[..]));
        let other = COPYDATASTRUCT { dwData: 1, ..cds };
        assert_eq!(unsafe { copydata(LPARAM(&other as *const _ as isize)) }, None);
    }

    #[test]
    fn state_machine() {
        let mut l = Vec::new();
        assert_eq!(apply(&mut l, &ev("SessionStart", "a", "D:/p/alpha", json!({"source": "startup"})), 10), None);
        assert_eq!(l[0].state, SessState::Working);
        apply(&mut l, &ev("UserPromptSubmit", "a", "D:/p/alpha", json!({"prompt": "сделай чёлку"})), 11);
        assert_eq!(l[0].message, "сделай чёлку");
        let w = apply(&mut l, &ev("Notification", "a", "D:/p/alpha", json!({"message": "Claude needs your permission to use Bash", "notification_type": "permission_prompt"})), 12);
        assert_eq!(w, Some(Announce::Waiting("alpha".into(), "Claude needs your permission to use Bash".into())));
        assert_eq!((l[0].state.clone(), l[0].since), (SessState::Waiting, 12));
        // idle_prompt и прочие уведомления состояние не меняют
        assert_eq!(apply(&mut l, &ev("Notification", "a", "D:/p/alpha", json!({"message": "idle", "notification_type": "idle_prompt"})), 13), None);
        assert_eq!(l[0].state, SessState::Waiting);
        assert_eq!(apply(&mut l, &ev("Stop", "a", "D:/p/alpha", json!({"stop_hook_active": false})), 14), Some(Announce::Done("alpha".into())));
        assert_eq!(l[0].state, SessState::Done);
        // новая сессия встаёт первой, Stop неизвестной сессии её заводит
        assert_eq!(apply(&mut l, &ev("Stop", "b", "C:\\x\\beta", json!({})), 15), Some(Announce::Done("beta".into())));
        assert_eq!(l.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        // SessionEnd: Ended, через 10 минут — прочь; незнакомая — не заводим
        assert_eq!(apply(&mut l, &ev("SessionEnd", "a", "D:/p/alpha", json!({"reason": "prompt_input_exit"})), 20), None);
        assert_eq!(l[0].state, SessState::Ended);
        apply(&mut l, &ev("SessionEnd", "zzz", "D:/p/z", json!({})), 21);
        assert_eq!(l.len(), 2);
        prune(&mut l, 20 + ENDED_TTL - 1);
        assert_eq!(l.len(), 2);
        prune(&mut l, 20 + ENDED_TTL);
        assert_eq!(l.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn ignores_own_cwd() {
        let mut l = Vec::new();
        let own = crate::conf::dir().join("ask");
        let p = json!({ "event": "Stop", "session_id": "me", "cwd": own.to_string_lossy(), "pids": [] }).to_string();
        assert_eq!(apply(&mut l, p.as_bytes(), 1), None);
        let p2 = json!({ "event": "Stop", "session_id": "me", "cwd": norm(&crate::conf::dir().to_string_lossy()).to_uppercase(), "pids": [] }).to_string();
        assert_eq!(apply(&mut l, p2.as_bytes(), 1), None);
        assert!(l.is_empty());
        // соседняя папка с тем же началом имени — не наша
        let p3 = json!({ "event": "Stop", "session_id": "x", "cwd": format!("{}2", crate::conf::dir().to_string_lossy()), "pids": [] }).to_string();
        assert!(apply(&mut l, p3.as_bytes(), 1).is_some());
        assert!(own_cwd("/c/Users/whoever/AppData/Roaming/CiNotch/ask") == (norm(&crate::conf::dir().to_string_lossy()) == "c:/users/whoever/appdata/roaming/cinotch"));
    }

    #[test]
    fn cap_twelve() {
        let mut l = Vec::new();
        apply(&mut l, &ev("SessionStart", "old-ended", "D:/p/e", json!({})), 1);
        apply(&mut l, &ev("SessionEnd", "old-ended", "D:/p/e", json!({})), 2);
        for i in 0..14 {
            apply(&mut l, &ev("UserPromptSubmit", &format!("s{i}"), &format!("D:/p/{i}"), json!({"prompt": "x"})), 10 + i);
        }
        assert_eq!(l.len(), MAX);
        assert_eq!(l[0].id, "s13");
        assert!(!l.iter().any(|s| s.id == "old-ended"));
        assert!(!l.iter().any(|s| s.id == "s0" || s.id == "s1"));
    }

    #[test]
    fn perm_install_uninstall() {
        let p = tmp("perm");
        std::fs::write(&p, USER).unwrap();
        let exe = Path::new("C:/Users/u/AppData/Local/Programs/CiNotch/ci-notch.exe");
        install_at(&p, exe).unwrap();
        assert!(!perm_installed_at(&p));
        perm_install_at(&p, exe, 30).unwrap();
        assert!(perm_installed_at(&p));
        assert!(installed_at(&p), "обычные хуки на месте");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("ci-notch.exe --perm") && s.contains("\"timeout\": 35"));
        // Повторно — без дублей, с новым сроком.
        perm_install_at(&p, exe, 60).unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert_eq!(s.matches("--perm").count(), 1);
        assert!(s.contains("\"timeout\": 65"));
        // Снятие обычных хуков не трогает хук разрешений, и наоборот.
        uninstall_at(&p).unwrap();
        assert!(perm_installed_at(&p));
        perm_uninstall_at(&p).unwrap();
        assert!(!perm_installed_at(&p));
        // Поставить и снять — файл как был.
        install_at(&p, exe).unwrap();
        let before = std::fs::read_to_string(&p).unwrap();
        perm_install_at(&p, exe, 30).unwrap();
        perm_uninstall_at(&p).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before);
    }

    #[test]
    fn perm_json() {
        let a: Value = serde_json::from_str(&perm_output(true)).unwrap();
        assert_eq!(a["hookSpecificOutput"]["hookEventName"], "PermissionRequest");
        assert_eq!(a["hookSpecificOutput"]["decision"]["behavior"], "allow");
        let d: Value = serde_json::from_str(&perm_output(false)).unwrap();
        assert_eq!(d["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(perm_detail("Bash", &json!({ "command": "cargo test\nsecond", "description": "x" })), "cargo test");
        assert_eq!(perm_detail("Edit", &json!({ "file_path": "src/a.rs" })), "src/a.rs");
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cinotch-hooks-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("settings.json")
    }

    const USER: &str = r#"{
  "statusLine": {
    "type": "command",
    "command": "C:/Users/u/AppData/Local/Programs/CiNotch/ci-notch.exe --statusline"
  },
  "env": {
    "A": "1"
  },
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "notify-send done"
          },
          {
            "type": "command",
            "command": "C:/old/ci-notch.exe --hook"
          }
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "echo ok",
            "timeout": 1.5e1
          }
        ]
      }
    ]
  },
  "alwaysThinkingEnabled": true
}
"#;

    #[test]
    fn json_round_trip() {
        assert_eq!(USER.trim_end(), { let mut s = String::new(); write_j(&parse(USER).unwrap(), 0, &mut s); s });
        assert!(parse("{\"a\": 1,}").is_err());
        assert!(parse("{\"a\": \"\\u0436\\\"\"}").unwrap().get("a") == Some(&J::Str("ж\"".into())));
    }

    #[test]
    fn install_uninstall() {
        let path = tmp("inst");
        std::fs::write(&path, USER).unwrap();
        let exe = Path::new(r"C:\Users\u\AppData\Local\Programs\CiNotch\ci-notch.exe");
        install_at(&path, exe).unwrap();
        let bak = backup_path(&path);
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), USER);
        let once = std::fs::read_to_string(&path).unwrap();
        // порядок ключей и чужие хуки на месте, старая запись заменена, а не продублирована
        let (a, b, c) = (once.find("\"statusLine\"").unwrap(), once.find("\"env\"").unwrap(), once.find("\"alwaysThinkingEnabled\"").unwrap());
        assert!(a < b && b < c);
        assert!(once.contains("notify-send done") && once.contains("\"matcher\": \"Bash\"") && once.contains("1.5e1"));
        assert!(!once.contains("C:/old/"));
        assert_eq!(once.matches("ci-notch.exe --hook").count(), 5);
        assert!(once.find("notify-send").unwrap() < once.find("C:/Users/u/AppData/Local/Programs/CiNotch/ci-notch.exe --hook").unwrap());
        assert!(installed_at(&path));
        // повтор ничего не меняет
        install_at(&path, exe).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), once);
        // другой путь — запись заменяется, копия остаётся первой версией
        install_at(&path, Path::new("D:/My Apps/ci-notch.exe")).unwrap();
        let moved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(moved.matches("--hook").count(), 5);
        assert!(moved.contains(r#""command": "\"D:/My Apps/ci-notch.exe\" --hook""#));
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), USER);
        // снятие: чужое остаётся, пустые события, заведённые нами, уходят
        uninstall_at(&path).unwrap();
        let un = std::fs::read_to_string(&path).unwrap();
        assert!(!installed_at(&path));
        assert!(!un.contains("--hook") && !un.contains("SessionStart") && !un.contains("Notification"));
        assert!(un.contains("notify-send done") && un.contains("\"PreToolUse\"") && un.contains("--statusline"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn install_fresh_and_broken() {
        let path = tmp("fresh");
        install_at(&path, Path::new("C:/x/ci-notch.exe")).unwrap();
        assert!(installed_at(&path));
        assert!(!backup_path(&path).exists());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["hooks"]["Stop"], json!([{ "hooks": [{ "type": "command", "command": "C:/x/ci-notch.exe --hook", "timeout": 5 }] }]));
        uninstall_at(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}\n");
        // битый JSON — ошибка, файл не тронут
        std::fs::write(&path, "{ \"a\": 1, // comment\n}").unwrap();
        assert!(install_at(&path, Path::new("C:/x/ci-notch.exe")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ \"a\": 1, // comment\n}");
        assert!(!backup_path(&path).exists());
        // hooks не того типа — ошибка
        std::fs::write(&path, "{\"hooks\": []}").unwrap();
        assert!(install_at(&path, Path::new("C:/x/ci-notch.exe")).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
