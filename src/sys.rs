//! Телеметрия: процессор, память, видеокарта (NVML) и лимиты Claude Code из строки состояния.
use crate::http::Http;
use crate::util::{now, parse_iso, tz_offset};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Instant;
use windows::core::PWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Performance::*;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Clone, Copy, Debug, Default)]
pub struct Window {
    pub pct: f32,
    pub resets_at: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Claude {
    pub five: Option<Window>,
    pub week: Option<Window>,
    pub captured_at: i64,
}

impl Claude {
    /// Окно, чей сброс уже прошёл, начинается заново — считаем 0%.
    pub fn pct(w: Option<Window>, now: i64) -> Option<f32> {
        w.map(|w| if w.resets_at > 0 && w.resets_at <= now { 0.0 } else { w.pct })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Gpu {
    pub name: String,
    pub temp: u32,
    pub util: u32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub power_w: f32,
}

#[derive(Default)]
pub struct Telemetry {
    pub cpu_name: String,
    pub cpu_temp: Option<f32>,
    pub cpu_load: f32,
    pub ram_used: u64,
    pub ram_total: u64,
    pub gpu: Option<Gpu>,
    pub cpu_hist: VecDeque<f32>,
    pub gpu_hist: VecDeque<f32>,
    pub claude: Option<Claude>,
    /// Почему лимиты сейчас не обновляются (для подписи в панели).
    pub claude_note: Option<String>,
    /// По выбору в «Системе»: диски, ядра, программы, антивирус.
    pub disks: Vec<crate::hw::Disk>,
    pub cores: Vec<f32>,
    pub procs: Vec<crate::hw::Proc>,
    pub av: Option<crate::hw::Av>,
}

/// Что ещё собирать (биты в SysShared::want).
pub const WANT_DISKS: u32 = 1;
pub const WANT_CORES: u32 = 2;
pub const WANT_PROCS: u32 = 4;
pub const WANT_AV: u32 = 8;

pub struct SysShared {
    pub t: Mutex<Telemetry>,
    /// Видеокарту опрашиваем только при открытой панели — иначе NVML будит спящую дискретку.
    pub want_gpu: AtomicBool,
    /// Claude выключен — не читаем его вход и не спрашиваем Anthropic о лимитах.
    pub want_claude: AtomicBool,
    /// Биты WANT_*: диски, ядра и программы — только при открытой «Системе», антивирус — всегда, если включён.
    pub want: AtomicU32,
}

pub fn usage_path() -> PathBuf {
    crate::conf::dir().join("claude-usage.json")
}

pub fn save_claude(c: &Claude, source: &str) {
    let win = |w: Option<Window>| w.map(|w| json!({ "used_percentage": w.pct, "resets_at": w.resets_at })).unwrap_or(Value::Null);
    let snap = json!({ "captured_at": c.captured_at, "source": source, "five_hour": win(c.five), "seven_day": win(c.week) });
    let _ = std::fs::create_dir_all(crate::conf::dir());
    let tmp = usage_path().with_extension("tmp");
    if std::fs::write(&tmp, snap.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, usage_path());
    }
}

/// Токен входа терминального Claude Code: только читаем, никогда не обновляем сами.
fn oauth_token() -> Option<(String, i64)> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".claude")))?;
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join(".credentials.json")).ok()?).ok()?;
    let o = &v["claudeAiOauth"];
    Some((o["accessToken"].as_str()?.to_string(), o["expiresAt"].as_i64().unwrap_or(0) / 1000))
}

/// Неофициально: тот же адрес, откуда берёт данные `/usage`. Если формат поменяется — просто нет данных.
fn fetch_usage(http: &Http, token: &str) -> Result<Claude, String> {
    let auth = format!("Bearer {token}");
    let r = http.get("https://api.anthropic.com/api/oauth/usage", &[("Authorization", &auth), ("anthropic-beta", "oauth-2025-04-20"), ("Accept", "application/json")])?;
    match r.status {
        200 => {}
        401 | 403 => return Err("вход Claude Code устарел".into()),
        s => return Err(format!("лимиты недоступны ({s})")),
    }
    let v: Value = serde_json::from_slice(&r.body).map_err(|_| "непонятный ответ про лимиты".to_string())?;
    let win = |k: &str| -> Option<Window> {
        let w = &v[k];
        let pct = w["utilization"].as_f64().or_else(|| w["used_percentage"].as_f64())? as f32;
        let resets_at = w["resets_at"].as_i64().or_else(|| w["resets_at"].as_str().and_then(parse_iso)).unwrap_or(0);
        Some(Window { pct, resets_at })
    };
    let c = Claude { five: win("five_hour"), week: win("seven_day"), captured_at: now() };
    if c.five.is_none() && c.week.is_none() {
        return Err("в ответе нет лимитов".into());
    }
    Ok(c)
}

/// Открыто ли приложение Claude (не терминальный `claude`): его Claude.exe лежит в WindowsApps.
fn desktop_running() -> bool {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok && !found {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case("claude.exe") {
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                    let mut buf = [0u16; 520];
                    let mut len = buf.len() as u32;
                    if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
                        let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
                        found = path.contains(r"\windowsapps\claude") || path.ends_with(r"\app\claude.exe");
                    }
                    let _ = CloseHandle(h);
                }
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// Тихо запускает `claude auth status`: в модель ничего не уходит, лимит не тратится.
/// Если терминальный Claude Code при этом сам освежит вход — у чёлки снова будет свежий токен.
/// Терминальный `claude` без окна, в чистом окружении: переменные приложения Claude (его прокси и сессия) ему не нужны.
pub fn claude_command(dir: &std::path::Path) -> Command {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let local = home.join(".local").join("bin").join("claude.exe");
    let exe = if local.exists() { local } else { PathBuf::from("claude") };
    let mut cmd = Command::new(exe);
    cmd.current_dir(dir).creation_flags(0x0800_0000);
    for (k, _) in std::env::vars_os() {
        if let Some(k) = k.to_str() {
            if (k.starts_with("CLAUDE") && k != "CLAUDE_CONFIG_DIR") || k.starts_with("ANTHROPIC") {
                cmd.env_remove(k);
            }
        }
    }
    cmd
}

fn nudge_login() {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let mut cmd = claude_command(&home);
    cmd.args(["auth", "status", "--json"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if start.elapsed() < Duration::from_secs(60) => std::thread::sleep(Duration::from_millis(250)),
            _ => {
                let _ = child.kill();
                return;
            }
        }
    }
}

/// `ci-notch.exe --diag`: открыто ли приложение Claude и сколько ещё живёт вход терминального Claude Code.
pub fn diag() {
    let left = oauth_token().map(|(_, e)| (e - now()) / 60);
    let mut out = std::io::stdout();
    let _ = writeln!(out, "приложение Claude открыто: {}", desktop_running());
    let _ = writeln!(out, "вход терминального Claude Code: {}", left.map(|m| format!("ещё {m} мин")).unwrap_or("нет".into()));
    let (cfg, _) = crate::conf::load();
    let http = Http::new();
    for (target, tok) in crate::conf::token_report(&cfg) {
        let check = match (&tok, &http) {
            (Some(t), Some(h)) => {
                let auth = format!("Bearer {t}");
                match h.get("https://api.github.com/user", &[("Authorization", &auth), ("User-Agent", "CiNotch")]) {
                    Ok(r) => {
                        let login = serde_json::from_slice::<Value>(&r.body).ok().and_then(|v| v["login"].as_str().map(String::from)).unwrap_or_default();
                        format!("GitHub {} {}", r.status, login)
                    }
                    Err(e) => e,
                }
            }
            _ => String::new(),
        };
        let shape = tok.as_ref().map(|t| format!("токен есть, длина {}", t.len())).unwrap_or("нет записи".into());
        let _ = writeln!(out, "{target}: {shape} {check}");
    }
}

fn log_line(text: &str) {
    let p = crate::conf::dir().join("login-refresh.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let t = now() + tz_offset();
        let _ = writeln!(f, "{:02}.{:02} {:02}:{:02} {text}", crate::util::civil_from_days(t.div_euclid(86400)).2, crate::util::civil_from_days(t.div_euclid(86400)).1, t.rem_euclid(86400) / 3600, t.rem_euclid(86400) % 3600 / 60);
    }
}

pub fn read_claude() -> Option<Claude> {
    let v: Value = serde_json::from_slice(&std::fs::read(usage_path()).ok()?).ok()?;
    let win = |k: &str| -> Option<Window> {
        let w = &v[k];
        Some(Window { pct: w["used_percentage"].as_f64()? as f32, resets_at: w["resets_at"].as_i64().unwrap_or(0) })
    };
    Some(Claude { five: win("five_hour"), week: win("seven_day"), captured_at: v["captured_at"].as_i64().unwrap_or(0) })
}

/// `ci-notch.exe --statusline`: команда строки состояния Claude Code.
/// Запоминает лимиты (rate_limits) в файл для чёлки и печатает короткую строку.
pub fn statusline() {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let rl = &v["rate_limits"];
    let pick = |k: &str| -> Value {
        let w = &rl[k];
        if w["used_percentage"].is_number() {
            json!({ "used_percentage": w["used_percentage"], "resets_at": w["resets_at"] })
        } else {
            Value::Null
        }
    };
    let (five, week) = (pick("five_hour"), pick("seven_day"));
    if !five.is_null() || !week.is_null() {
        let snap = json!({ "captured_at": now(), "version": v["version"], "five_hour": five, "seven_day": week });
        let _ = std::fs::create_dir_all(crate::conf::dir());
        let tmp = usage_path().with_extension("tmp");
        if std::fs::write(&tmp, snap.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, usage_path());
        }
    }
    // Стоимость и контекст этой сессии — чёлке, для списка сессий (не ждём её ответа долго).
    if let Some(id) = v["session_id"].as_str().filter(|s| !s.is_empty()) {
        let stat = json!({ "event": "SessStat", "session_id": id, "cost": v["cost"]["total_cost_usd"], "ctx": v["context_window"]["used_percentage"] });
        crate::hooks::send(stat.to_string().as_bytes());
    }
    let mut parts = Vec::new();
    if let Some(m) = v["model"]["display_name"].as_str() {
        parts.push(m.to_string());
    }
    if let Some(p) = five["used_percentage"].as_f64() {
        parts.push(crate::i18n::tr(&format!("5ч {}%", p.round())).into_owned());
    }
    if let Some(p) = week["used_percentage"].as_f64() {
        parts.push(crate::i18n::tr(&format!("неделя {}%", p.round())).into_owned());
    }
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{}", parts.join(" · "));
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

fn cpu_name() -> String {
    unsafe {
        let key = w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0");
        let mut buf = [0u16; 128];
        let mut len = (buf.len() * 2) as u32;
        if RegGetValueW(HKEY_LOCAL_MACHINE, key, w!("ProcessorNameString"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut c_void), Some(&mut len)) != ERROR_SUCCESS {
            return String::new();
        }
        let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
        let s = String::from_utf16_lossy(&buf[..n]);
        // «AMD Ryzen 7 7435HS with Radeon Graphics» → «Ryzen 7 7435HS»
        s.replace("AMD ", "").replace("Intel(R) Core(TM) ", "Core ").split(" with ").next().unwrap_or("").trim().to_string()
    }
}

/// Температура ACPI-зоны: на ноутбуках это обычно датчик процессора. Без прав администратора.
struct Thermal {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl Thermal {
    fn new() -> Option<Thermal> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut counter = PDH_HCOUNTER::default();
            if PdhAddEnglishCounterW(query, w!("\\Thermal Zone Information(*)\\High Precision Temperature"), 0, &mut counter) != 0 {
                return None;
            }
            Some(Thermal { query, counter })
        }
    }

    fn read(&self) -> Option<f32> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut size, mut count) = (0u32, 0u32);
            let r = PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
            if r != PDH_MORE_DATA || size == 0 {
                return None;
            }
            let mut buf = vec![0u64; size as usize / 8 + 1];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) != 0 {
                return None;
            }
            let vals = std::slice::from_raw_parts(items, count as usize);
            // Десятые доли кельвина → °C; берём самую горячую зону.
            vals.iter().map(|i| (i.FmtValue.Anonymous.doubleValue / 10.0 - 273.15) as f32).filter(|t| *t > 5.0 && *t < 125.0).reduce(f32::max)
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct NvUtil {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
#[derive(Default)]
struct NvMem {
    total: u64,
    free: u64,
    used: u64,
}

type NvInit = unsafe extern "C" fn() -> u32;
type NvHandle = unsafe extern "C" fn(u32, *mut *mut c_void) -> u32;
type NvTemp = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> u32;
type NvUtilFn = unsafe extern "C" fn(*mut c_void, *mut NvUtil) -> u32;
type NvMemFn = unsafe extern "C" fn(*mut c_void, *mut NvMem) -> u32;
type NvPower = unsafe extern "C" fn(*mut c_void, *mut u32) -> u32;
type NvName = unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> u32;

/// NVIDIA через nvml.dll из драйвера; без видеокарты NVIDIA просто нет данных.
struct Nvml {
    dev: *mut c_void,
    temp: NvTemp,
    util: NvUtilFn,
    mem: NvMemFn,
    power: NvPower,
    name: String,
}

impl Nvml {
    fn load() -> Option<Nvml> {
        unsafe {
            let lib: HMODULE = LoadLibraryW(w!("nvml.dll")).ok()?;
            let f = |n: windows::core::PCSTR| GetProcAddress(lib, n);
            let init: NvInit = std::mem::transmute(f(s!("nvmlInit_v2"))?);
            let handle: NvHandle = std::mem::transmute(f(s!("nvmlDeviceGetHandleByIndex_v2"))?);
            let name_fn: NvName = std::mem::transmute(f(s!("nvmlDeviceGetName"))?);
            let n = Nvml {
                dev: std::ptr::null_mut(),
                temp: std::mem::transmute(f(s!("nvmlDeviceGetTemperature"))?),
                util: std::mem::transmute(f(s!("nvmlDeviceGetUtilizationRates"))?),
                mem: std::mem::transmute(f(s!("nvmlDeviceGetMemoryInfo"))?),
                power: std::mem::transmute(f(s!("nvmlDeviceGetPowerUsage"))?),
                name: String::new(),
            };
            if init() != 0 {
                return None;
            }
            let mut dev = std::ptr::null_mut();
            if handle(0, &mut dev) != 0 {
                return None;
            }
            let mut buf = [0u8; 96];
            let name = if name_fn(dev, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                let end = buf.iter().position(|c| *c == 0).unwrap_or(0);
                String::from_utf8_lossy(&buf[..end]).replace("NVIDIA GeForce ", "").replace(" Laptop GPU", "")
            } else {
                String::new()
            };
            Some(Nvml { dev, name, ..n })
        }
    }

    fn read(&self) -> Option<Gpu> {
        unsafe {
            let mut t = 0u32;
            if (self.temp)(self.dev, 0, &mut t) != 0 {
                return None;
            }
            let mut u = NvUtil::default();
            let _ = (self.util)(self.dev, &mut u);
            let mut m = NvMem::default();
            let _ = (self.mem)(self.dev, &mut m);
            let mut p = 0u32;
            let _ = (self.power)(self.dev, &mut p);
            Some(Gpu { name: self.name.clone(), temp: t, util: u.gpu, mem_used: m.used, mem_total: m.total, power_w: p as f32 / 1000.0 })
        }
    }
}

// Указатель устройства NVML используется только в потоке телеметрии.
unsafe impl Send for Nvml {}

fn push(h: &mut VecDeque<f32>, v: f32) {
    if h.len() >= 60 {
        h.pop_front();
    }
    h.push_back(v);
}

pub fn spawn() -> Arc<SysShared> {
    let sh = Arc::new(SysShared { t: Mutex::new(Telemetry::default()), want_gpu: AtomicBool::new(false), want_claude: AtomicBool::new(crate::conf::load().0.claude), want: AtomicU32::new(0) });
    let s2 = sh.clone();
    std::thread::spawn(move || run(s2));
    let s3 = sh.clone();
    std::thread::spawn(move || av_loop(s3));
    sh
}

/// Антивирус: раз в 10 минут (первый раз — через 20 с после запуска), если включено.
fn av_loop(sh: Arc<SysShared>) {
    std::thread::sleep(Duration::from_secs(20));
    loop {
        if sh.want.load(Ordering::Relaxed) & WANT_AV != 0 {
            if let Some(a) = crate::hw::av_scan() {
                sh.t.lock().unwrap().av = Some(a);
            }
            std::thread::sleep(Duration::from_secs(600));
        } else {
            std::thread::sleep(Duration::from_secs(5));
        }
    }
}

fn run(sh: Arc<SysShared>) {
    let thermal = Thermal::new();
    let mut cores: Option<crate::hw::Cores> = None;
    let mut procs = crate::hw::ProcSampler::default();
    let mut disks_at = 0i64;
    let mut procs_at = 0i64;
    let mut nvml: Option<Nvml> = None;
    let mut nvml_tried = false;
    let mut prev = (0u64, 0u64);
    let mut usage_mtime: Option<SystemTime> = None;
    let http = Http::new();
    let mut usage_at = 0i64;
    let mut nudge_at = 0i64;
    sh.t.lock().unwrap().cpu_name = cpu_name();
    sh.t.lock().unwrap().claude = read_claude();
    loop {
        // Процессор: доля не-простоя за секунду.
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        let load = unsafe {
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let (i, t) = (ft(idle), ft(kernel) + ft(user));
                let (di, dt) = (i.saturating_sub(prev.0), t.saturating_sub(prev.1));
                prev = (i, t);
                if dt > 0 { (1.0 - di as f32 / dt as f32).clamp(0.0, 1.0) * 100.0 } else { 0.0 }
            } else {
                0.0
            }
        };
        let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        let _ = unsafe { GlobalMemoryStatusEx(&mut mem) };
        let temp = thermal.as_ref().and_then(|t| t.read());

        let gpu = if sh.want_gpu.load(Ordering::Relaxed) {
            if !nvml_tried {
                nvml_tried = true;
                nvml = Nvml::load();
            }
            nvml.as_ref().and_then(|n| n.read())
        } else {
            None
        };

        // Лимиты: раз в 2 минуты (при открытой «Системе» — раз в 30 с), пока вход Claude Code действителен.
        let tick = now();
        let every = if sh.want_gpu.load(Ordering::Relaxed) { 30 } else { 120 };
        let mut note: Option<Option<String>> = None;
        if tick - usage_at >= every && sh.want_claude.load(Ordering::Relaxed) {
            usage_at = tick;
            // Вход истекает или истёк, а приложение Claude открыто — пробуем тихо освежить (не чаще раза в 30 мин).
            if let Some((_, exp)) = oauth_token() {
                if exp - tick < 15 * 60 && tick - nudge_at >= 30 * 60 && desktop_running() {
                    nudge_at = tick;
                    nudge_login();
                    let after = oauth_token().map(|(_, e)| e).unwrap_or(0);
                    if after > exp {
                        log_line(&format!("auth status освежил вход: ещё {} мин", (after - now()) / 60));
                    } else {
                        log_line("auth status не освежил вход");
                    }
                }
            }
            match (oauth_token(), http.as_ref()) {
                (Some((tok, exp)), Some(h)) if exp > tick + 30 => match fetch_usage(h, &tok) {
                    Ok(c) => {
                        save_claude(&c, "oauth");
                        note = Some(None);
                    }
                    Err(e) => note = Some(Some(e)),
                },
                (Some(_), _) => note = Some(Some("вход Claude Code в терминале устарел — обновится после запуска claude".into())),
                (None, _) => note = Some(Some("Claude Code в терминале не входил — лимиты придут из строки состояния".into())),
            }
        }
        let mtime = std::fs::metadata(usage_path()).and_then(|m| m.modified()).ok();
        let claude = if mtime != usage_mtime {
            usage_mtime = mtime;
            Some(read_claude())
        } else {
            None
        };

        // Подробности — только пока «Система» открыта и плитка выбрана.
        let open = sh.want_gpu.load(Ordering::Relaxed);
        let want = if open { sh.want.load(Ordering::Relaxed) } else { 0 };
        let disks = (want & WANT_DISKS != 0 && tick - disks_at >= 20).then(|| {
            disks_at = tick;
            crate::hw::disks()
        });
        let core_load = if want & WANT_CORES != 0 {
            if cores.is_none() {
                cores = crate::hw::Cores::new();
            }
            cores.as_ref().map(|c| c.read())
        } else {
            None
        };
        let top = (want & WANT_PROCS != 0 && tick - procs_at >= 2).then(|| {
            procs_at = tick;
            let mut v = procs.sample();
            v.truncate(8);
            v
        });

        {
            let mut t = sh.t.lock().unwrap();
            if let Some(d) = disks {
                t.disks = d;
            }
            if let Some(c) = core_load {
                t.cores = c;
            }
            if let Some(p) = top {
                t.procs = p;
            }
            t.cpu_load = load;
            push(&mut t.cpu_hist, load);
            t.cpu_temp = temp;
            t.ram_total = mem.ullTotalPhys;
            t.ram_used = mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys);
            if let Some(g) = &gpu {
                push(&mut t.gpu_hist, g.util as f32);
            }
            if gpu.is_some() || !sh.want_gpu.load(Ordering::Relaxed) {
                t.gpu = gpu.or(t.gpu.take());
            }
            if let Some(c) = claude {
                t.claude = c;
            }
            if let Some(n) = note {
                t.claude_note = n;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
