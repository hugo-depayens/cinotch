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
    /// Горячая клавиша терминала.
    pub term_hotkey: String,
    /// Горячая клавиша истории буфера: выбрать и вставить.
    pub clip_hotkey: String,
    /// Где у верхнего края стоит чёлка: «left», «center», «right».
    pub anchor: String,
    /// «Пульс»: до пяти адресов, которые проверяются раз в минуту (имя, адрес).
    pub health: Vec<(String, String)>,
    /// Живой остров: громкость, яркость, заряд, загрузки, сессии Claude.
    pub island: bool,
    /// Точки камеры и микрофона.
    pub privacy: bool,
    /// Включённые вкладки: ci, claude, ask, pulse, pocket, sys, media, dev. Без «ci» GitHub не опрашивается вовсе.
    pub tabs: Vec<String>,
    /// Язык: «ru» или «en».
    pub lang: String,
    /// Первый запуск пройден (мастер показан).
    pub setup_done: bool,
    /// У края экрана («edge-left», «edge-right»): где по высоте, доля 0..1.
    pub edge_y: f32,
    /// Не давать ноутбуку засыпать.
    pub keep_awake: bool,
    /// Всё, что связано с Claude: вкладки, кольцо лимита, запросы к Anthropic, острова сессий.
    pub claude: bool,
    /// Разделы «Инструментов»: ports, conns, net, picker, tiles.
    pub tools: Vec<String>,
    /// Показывать рутину: службы Windows, внутренние порты программ, виртуальные адаптеры.
    pub show_routine: bool,
    /// Плитки «Системы» по порядку (см. ALL_SYS).
    pub sys_tiles: Vec<String>,
    /// Остров, когда Microsoft Defender что-то нашёл.
    pub av_alerts: bool,
    /// Остров, когда VPN включился или отключился.
    pub vpn_alerts: bool,
    /// Горячие клавиши: выключить микрофон, пипетка.
    pub mic_hotkey: String,
    pub picker_hotkey: String,
    /// История буфера обмена (только в памяти, пароли из менеджеров не попадают).
    pub clipboard: bool,
    /// Общий буфер: включён, код связки, свои компьютеры («адрес» или «адрес:порт»).
    pub clip_sync: bool,
    pub clip_code: String,
    pub clip_peers: Vec<String>,
    /// Календари: ссылки на ICS (Google, Outlook, iCloud дают такую ссылку без ключей).
    pub calendars: Vec<String>,
    /// Свои плитки: (название, команда, раз в сколько секунд).
    pub widgets: Vec<(String, String, u32)>,
    /// Проверять новые версии на GitHub.
    pub updates: bool,
    /// Сколько секунд ждать ответа в чёлке на запрос разрешения Claude (потом — как обычно, в терминале).
    pub perm_wait: u32,
    /// Уведомления других программ на «остров» (по желанию: Windows спросит разрешение).
    pub notes: bool,
}

pub const ALL_TABS: [&str; 9] = ["ci", "claude", "ask", "pulse", "pocket", "sys", "media", "dev", "term"];
/// Плитки «Системы»: кольца лимита Claude, процессор, видеокарта, память, видеопамять, сеть, батарея,
/// диски, ядра, программы, VPN, антивирус, время работы.
pub const ALL_SYS: [&str; 13] = ["claude", "cpu", "gpu", "ram", "vram", "net", "battery", "disk", "cores", "procs", "vpn", "av", "uptime"];
pub const DEFAULT_SYS: [&str; 7] = ["claude", "cpu", "gpu", "ram", "vram", "net", "battery"];
/// Разделы вкладки «Инструменты».
pub const ALL_TOOLS: [&str; 5] = ["ports", "conns", "net", "picker", "tiles"];

impl Config {
    /// Включённые разделы «Инструментов» (номера в ALL_TOOLS); пусто — все.
    pub fn tools_on(&self) -> Vec<usize> {
        let v: Vec<usize> = (0..ALL_TOOLS.len()).filter(|&i| self.tools.iter().any(|t| t == ALL_TOOLS[i])).collect();
        if v.is_empty() {
            (0..ALL_TOOLS.len()).collect()
        } else {
            v
        }
    }

    /// Плитки «Системы» в порядке ALL_SYS; кольца Claude — только если Claude включён.
    pub fn sys_on(&self, k: &str) -> bool {
        (k != "claude" || self.claude) && self.sys_tiles.iter().any(|t| t == k)
    }

    pub fn tab_on(&self, k: &str) -> bool {
        if !self.claude && (k == "claude" || k == "ask") {
            return false;
        }
        self.tabs.iter().any(|t| t == k)
    }

    /// Правое ушко с учётом выключенного Claude (тогда вместо кольца лимита — часы).
    pub fn right_ear(&self) -> &str {
        if !self.claude && self.right == "claude" {
            "time"
        } else {
            &self.right
        }
    }

    /// GitHub нужен только вкладке CI/CD.
    pub fn github(&self) -> bool {
        self.tab_on("ci")
    }

    pub fn edge(&self) -> bool {
        self.anchor.starts_with("edge")
    }

    pub fn en(&self) -> bool {
        self.lang == "en"
    }
}

/// Язык Windows: русский, украинский, белорусский, казахский, узбекский — по-русски, иначе английский.
pub fn system_lang() -> String {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff;
    if matches!(id, 0x19 | 0x22 | 0x23 | 0x3f | 0x43) { "ru".into() } else { "en".into() }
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
            term_hotkey: "ctrl+alt+t".into(),
            clip_hotkey: "ctrl+b".into(),
            anchor: "center".into(),
            health: Vec::new(),
            island: true,
            privacy: true,
            tabs: ALL_TABS.iter().map(|s| s.to_string()).collect(),
            lang: system_lang(),
            setup_done: false,
            edge_y: 0.4,
            keep_awake: false,
            claude: true,
            tools: ALL_TOOLS.iter().map(|s| s.to_string()).collect(),
            show_routine: false,
            sys_tiles: DEFAULT_SYS.iter().map(|s| s.to_string()).collect(),
            av_alerts: true,
            clip_sync: false,
            clip_code: String::new(),
            clip_peers: Vec::new(),
            vpn_alerts: true,
            mic_hotkey: "ctrl+alt+m".into(),
            picker_hotkey: "ctrl+alt+p".into(),
            clipboard: true,
            calendars: Vec::new(),
            widgets: Vec::new(),
            updates: true,
            perm_wait: 30,
            notes: false,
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
/// Only the language, without creating the file: for the fast hook modes and startup.
pub fn lang_en() -> bool {
    let Ok(bytes) = std::fs::read(path()) else { return false };
    let text = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    serde_json::from_slice::<Value>(text).ok().and_then(|v| v["lang"].as_str().map(|l| l.trim() == "en")).unwrap_or(false)
}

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
        term_hotkey: v["term_hotkey"].as_str().map(String::from).unwrap_or(d.term_hotkey),
        clip_hotkey: v["clip_hotkey"].as_str().map(String::from).unwrap_or(d.clip_hotkey),
        anchor: v["anchor"].as_str().map(String::from).unwrap_or(d.anchor),
        health: v["health"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| Some((x["name"].as_str().unwrap_or("").to_string(), x["url"].as_str()?.to_string()))).take(5).collect())
            .unwrap_or_default(),
        island: v["island"].as_bool().unwrap_or(d.island),
        privacy: v["privacy"].as_bool().unwrap_or(d.privacy),
        // Старые настройки без списка вкладок: всё включено, как было; «dev» — новая, тоже включаем.
        tabs: v["tabs"]
            .as_array()
            .map(|a| {
                let mut t: Vec<String> = a.iter().filter_map(|x| x.as_str()).filter(|x| ALL_TABS.contains(x)).map(String::from).collect();
                // Вкладка «Терминал» появилась в 0.5 — включаем один раз и тем, кто настраивал вкладки раньше.
                if v["tabs_rev"].as_u64().unwrap_or(0) < 5 && !t.iter().any(|x| x == "term") {
                    t.push("term".into());
                }
                t
            })
            .unwrap_or(d.tabs),
        lang: v["lang"].as_str().filter(|l| *l == "ru" || *l == "en").map(String::from).unwrap_or(d.lang),
        // Файл настроек уже был — человек пользовался программой до мастера, не мучаем его.
        setup_done: v["setup_done"].as_bool().unwrap_or(true),
        edge_y: v["edge_y"].as_f64().map(|f| (f as f32).clamp(0.05, 0.95)).unwrap_or(d.edge_y),
        keep_awake: v["keep_awake"].as_bool().unwrap_or(false),
        claude: v["claude"].as_bool().unwrap_or(true),
        tools: v["tools"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).filter(|x| ALL_TOOLS.contains(x)).map(String::from).collect()).unwrap_or(d.tools),
        show_routine: v["show_routine"].as_bool().unwrap_or(false),
        sys_tiles: v["sys_tiles"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).filter(|x| ALL_SYS.contains(x)).map(String::from).collect()).unwrap_or(d.sys_tiles),
        av_alerts: v["av_alerts"].as_bool().unwrap_or(true),
        clip_sync: v["clip_sync"].as_bool().unwrap_or(false),
        clip_code: v["clip_code"].as_str().unwrap_or("").to_string(),
        clip_peers: v["clip_peers"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(String::from).collect()).unwrap_or_default(),
        vpn_alerts: v["vpn_alerts"].as_bool().unwrap_or(true),
        mic_hotkey: v["mic_hotkey"].as_str().map(String::from).unwrap_or(d.mic_hotkey),
        picker_hotkey: v["picker_hotkey"].as_str().map(String::from).unwrap_or(d.picker_hotkey),
        clipboard: v["clipboard"].as_bool().unwrap_or(d.clipboard),
        calendars: v["calendars"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).take(5).collect()).unwrap_or_default(),
        widgets: v["widgets"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| Some((x["name"].as_str().unwrap_or("").to_string(), x["cmd"].as_str()?.to_string(), x["every"].as_u64().unwrap_or(60).clamp(5, 86400) as u32))).take(8).collect())
            .unwrap_or_default(),
        updates: v["updates"].as_bool().unwrap_or(d.updates),
        perm_wait: v["perm_wait"].as_u64().map(|n| n.min(600) as u32).unwrap_or(d.perm_wait),
        notes: v["notes"].as_bool().unwrap_or(d.notes),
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
        "term_hotkey": c.term_hotkey,
        "clip_hotkey": c.clip_hotkey,
        "anchor": c.anchor,
        "health": c.health.iter().map(|(n, u)| json!({ "name": n, "url": u })).collect::<Vec<_>>(),
        "island": c.island,
        "privacy": c.privacy,
        "tabs": c.tabs,
        "tabs_rev": 5,
        "lang": c.lang,
        "setup_done": c.setup_done,
        "edge_y": c.edge_y,
        "keep_awake": c.keep_awake,
        "claude": c.claude,
        "tools": c.tools,
        "show_routine": c.show_routine,
        "sys_tiles": c.sys_tiles,
        "av_alerts": c.av_alerts,
        "clip_sync": c.clip_sync,
        "clip_code": c.clip_code,
        "clip_peers": c.clip_peers,
        "vpn_alerts": c.vpn_alerts,
        "mic_hotkey": c.mic_hotkey,
        "picker_hotkey": c.picker_hotkey,
        "clipboard": c.clipboard,
        "calendars": c.calendars,
        "widgets": c.widgets.iter().map(|(n, cmd, e)| json!({ "name": n, "cmd": cmd, "every": e })).collect::<Vec<_>>(),
        "updates": c.updates,
        "perm_wait": c.perm_wait,
        "notes": c.notes,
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
