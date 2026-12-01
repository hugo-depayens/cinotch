//! Что творится вокруг: кто держит камеру и микрофон (как точки приватности на телефоне)
//! и свежие файлы — новые загрузки в «Загрузках» и новые снимки экрана.
//! Всё по событиям системы: реестр (RegNotifyChangeKeyValue) и папки (ReadDirectoryChangesW).
#![allow(dead_code)]
use std::collections::{HashMap, HashSet};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_NOTIFY,
    KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, RRF_RT_REG_QWORD,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, QueryFullProcessImageNameW, ResetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, FOLDERID_Screenshots};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_WATCH: u32 = 0x8000 + 10;
/// wparam сообщения: что поменялось.
pub const EV_PRIVACY: usize = 1;
pub const EV_FRESH: usize = 2;

/// Кто сейчас держит камеру и микрофон (имена приложений, без повторов, по алфавиту).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Privacy {
    pub camera: Vec<String>,
    pub mic: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fresh {
    /// Браузер качает: временный файл растёт. Не чаще раза в секунду на файл.
    Downloading { name: String, bytes: u64 },
    /// Готовый файл появился, и размер не меняется ~1,5 с.
    Downloaded { path: PathBuf, bytes: u64 },
    Screenshot { path: PathBuf },
}

#[derive(Default)]
pub struct WatchShared {
    pub privacy: Mutex<Privacy>,
    /// Очередь для UI: забирать через `std::mem::take`.
    pub events: Mutex<Vec<Fresh>>,
}

/// Больше не копим, если UI не забирает.
const MAX_EVENTS: usize = 64;

pub fn spawn(hwnd: isize) -> Arc<WatchShared> {
    let sh = Arc::new(WatchShared::default());
    let s = sh.clone();
    std::thread::spawn(move || run_privacy(s, hwnd));
    for (id, kind) in [(FOLDERID_Downloads, Kind::Downloads), (FOLDERID_Screenshots, Kind::Screenshots)] {
        let s = sh.clone();
        std::thread::spawn(move || {
            let Some(dir) = crate::install::known(&id).filter(|d| d.is_dir()) else { return };
            let _ = watch_dir(&dir, kind, |f| {
                if let Ok(mut q) = s.events.lock() {
                    if q.len() >= MAX_EVENTS {
                        q.remove(0);
                    }
                    q.push(f);
                }
                post(hwnd, EV_FRESH);
                true
            });
        });
    }
    sh
}

fn post(hwnd: isize, what: usize) {
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_WATCH, WPARAM(what), LPARAM(0));
        }
    }
}

// ───────────────────────── камера и микрофон ─────────────────────────

const CONSENT: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore");
const OWN_STEM: &str = "ci-notch";

/// Запись реестра: ключ приложения и пакетное ли оно.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    raw: String,
    packaged: bool,
    /// LastUsedTimeStart (FILETIME).
    start: u64,
}

/// Запущенные процессы: полные пути и имена тех, чей путь не прочесть (чужие права).
#[derive(Default)]
struct Running {
    paths: HashSet<String>,
    blind: HashSet<String>,
}

impl Running {
    /// «C:#Program Files#Zoom#bin#Zoom.exe» — такой процесс сейчас жив?
    fn has(&self, raw: &str) -> bool {
        self.paths.contains(&raw.replace('#', "\\").to_lowercase()) || self.blind.contains(&exe_file(raw))
    }
}

/// Человеческое имя: «C:#Program Files#Zoom#bin#Zoom.exe» → Zoom,
/// «Microsoft.WindowsCamera_8wekyb3d8bbwe» → WindowsCamera.
fn app_name(raw: &str, packaged: bool) -> String {
    if packaged {
        let fam = raw.split('_').next().unwrap_or(raw);
        fam.rsplit('.').next().unwrap_or(fam).to_string()
    } else {
        let file = raw.rsplit(['#', '\\', '/']).next().unwrap_or(raw);
        match file.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() => stem.to_string(),
            _ => file.to_string(),
        }
    }
}

/// Имя exe в нижнем регистре для сверки с запущенными процессами.
fn exe_file(raw: &str) -> String {
    raw.rsplit(['#', '\\', '/']).next().unwrap_or(raw).to_lowercase()
}

/// Сейчас пользуется: начало есть, конца нет.
fn in_use(start: u64, stop: u64) -> bool {
    start != 0 && stop == 0
}

/// Имена без повторов и без нас самих. После падения программы «конец» в реестр не пишется,
/// и точка горела бы вечно: отсекаем начатое до загрузки системы и обычные программы без живого процесса.
fn names(entries: &[Entry], boot: u64, running: Option<&Running>) -> Vec<String> {
    let mut v: Vec<String> = entries
        .iter()
        .filter(|e| e.start >= boot)
        .filter(|e| e.packaged || running.map_or(true, |r| r.has(&e.raw)))
        .map(|e| app_name(&e.raw, e.packaged))
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(OWN_STEM))
        .collect();
    v.sort_by_key(|s| s.to_lowercase());
    v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    v
}

struct Key(HKEY);

impl Key {
    fn open(root: HKEY, sub: PCWSTR, access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<Key> {
        let mut k = HKEY::default();
        unsafe { (RegOpenKeyExW(root, sub, None, access, &mut k) == ERROR_SUCCESS).then_some(Key(k)) }
    }

    fn child(&self, name: &str) -> Option<Key> {
        Key::open(self.0, PCWSTR(HSTRING::from(name).as_ptr()), KEY_READ)
    }

    fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = [0u16; 512];
        for i in 0.. {
            let mut len = buf.len() as u32;
            let r = unsafe { RegEnumKeyExW(self.0, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
            if r != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        out
    }

    fn qword(&self, sub: &str, value: PCWSTR) -> u64 {
        let mut v = 0u64;
        let mut n = 8u32;
        let sub = HSTRING::from(sub);
        let r = unsafe { RegGetValueW(self.0, &sub, value, RRF_RT_REG_QWORD, None, Some(&mut v as *mut u64 as *mut _), Some(&mut n)) };
        if r == ERROR_SUCCESS {
            v
        } else {
            0
        }
    }

    /// Время начала, если сейчас пользуется.
    fn busy(&self, sub: &str) -> Option<u64> {
        let start = self.qword(sub, w!("LastUsedTimeStart"));
        in_use(start, self.qword(sub, w!("LastUsedTimeStop"))).then_some(start)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// Кто сейчас держит возможность (webcam / microphone) по одной ветке реестра.
fn scan_cap(root: HKEY, base: PCWSTR, cap: &str, out: &mut Vec<Entry>) {
    let Some(store) = Key::open(root, base, KEY_READ) else { return };
    let Some(k) = store.child(cap) else { return };
    for sub in k.subkeys() {
        if sub.eq_ignore_ascii_case("NonPackaged") {
            let Some(np) = k.child(&sub) else { continue };
            for app in np.subkeys() {
                if let Some(start) = np.busy(&app) {
                    out.push(Entry { raw: app, packaged: false, start });
                }
            }
        } else if let Some(start) = k.busy(&sub) {
            out.push(Entry { raw: sub, packaged: true, start });
        }
    }
}

fn running() -> Running {
    let mut r = Running::default();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return r };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let mut path = None;
            if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                let mut buf = [0u16; 1024];
                let mut len = buf.len() as u32;
                if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
                    path = Some(String::from_utf16_lossy(&buf[..len as usize]).to_lowercase());
                }
                let _ = CloseHandle(h);
            }
            match path {
                Some(p) => {
                    r.paths.insert(p);
                }
                None => {
                    let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
                    r.blind.insert(String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase());
                }
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    r
}

/// Момент загрузки системы в FILETIME (с запасом в минуту на неточность).
fn boot_filetime() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let now_ft = (now.as_nanos() / 100) as u64 + 116_444_736_000_000_000;
    let up = unsafe { GetTickCount64() } + 60_000;
    now_ft.saturating_sub(up * 10_000)
}

/// Снимок «кто сейчас пользуется» из HKCU и HKLM.
pub fn privacy_now() -> Privacy {
    privacy_from(&[(HKEY_CURRENT_USER, CONSENT), (HKEY_LOCAL_MACHINE, CONSENT)])
}

fn privacy_from(stores: &[(HKEY, PCWSTR)]) -> Privacy {
    let (mut cam, mut mic) = (Vec::new(), Vec::new());
    for &(root, base) in stores {
        scan_cap(root, base, "webcam", &mut cam);
        scan_cap(root, base, "microphone", &mut mic);
    }
    // Процессы перебираем, только если есть кого проверять.
    let boot = boot_filetime();
    let live = cam.iter().chain(&mic).any(|e| !e.packaged && e.start >= boot).then(running);
    Privacy { camera: names(&cam, boot, live.as_ref()), mic: names(&mic, boot, live.as_ref()) }
}

fn run_privacy(sh: Arc<WatchShared>, hwnd: isize) {
    // Две ветки: HKCU (обычно всё там) и HKLM (кое-что системное). HKLM может не открыться — не беда.
    let filter = REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME;
    let arm = |k: &Key, ev: HANDLE| unsafe { RegNotifyChangeKeyValue(k.0, true, filter, Some(ev), true) == ERROR_SUCCESS };
    let mut watched: Vec<(Key, HANDLE)> = Vec::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let (Some(k), Ok(ev)) = (Key::open(root, CONSENT, KEY_NOTIFY), unsafe { CreateEventW(None, false, false, None) }) {
            if arm(&k, ev) {
                watched.push((k, ev));
            } else {
                unsafe {
                    let _ = CloseHandle(ev);
                }
            }
        }
    }
    let handles: Vec<HANDLE> = watched.iter().map(|(_, e)| *e).collect();
    let mut last = Privacy::default();
    loop {
        let now = privacy_now();
        if now != last {
            if let Ok(mut p) = sh.privacy.lock() {
                *p = now.clone();
            }
            last = now;
            post(hwnd, EV_PRIVACY);
        }
        if handles.is_empty() {
            std::thread::sleep(Duration::from_secs(30));
            continue;
        }
        // Страховочный пересмотр раз в 30 с.
        let r = unsafe { WaitForMultipleObjects(&handles, false, 30_000) };
        let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if let Some((k, ev)) = watched.get(i) {
            // Подписка разовая — взводим заново только сработавшую, чтобы подписки не копились.
            arm(k, *ev);
            // Запись реестра идёт пачкой (старт, потом стоп) — чуть подождать, чтобы не читать на середине.
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

// ───────────────────────── свежие файлы ─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Downloads,
    Screenshots,
}

/// Временные файлы браузеров на время загрузки.
const TEMP_EXTS: [&str; 6] = [".crdownload", ".part", ".partial", ".download", ".opdownload", ".tmp"];
const TICK: Duration = Duration::from_millis(500);
const STABLE: Duration = Duration::from_millis(1500);
const THROTTLE: Duration = Duration::from_secs(1);
/// Загрузка встала (пауза) — перестаём опрашивать, вернёмся по событию папки.
const STALL: Duration = Duration::from_secs(30);

fn temp_ext(name: &str) -> Option<&'static str> {
    let l = name.to_lowercase();
    TEMP_EXTS.iter().copied().find(|e| l.ends_with(e) && l.len() > e.len())
}

fn is_temp(name: &str) -> bool {
    temp_ext(name).is_some()
}

/// Имя для показа: «file.zip.crdownload» → «file.zip».
fn display_name(name: &str) -> String {
    match temp_ext(name) {
        Some(e) => name[..name.len() - e.len()].to_string(),
        None => name.to_string(),
    }
}

/// Служебные файлы папок, которые не показываем никогда.
fn ignored_name(name: &str) -> bool {
    let l = name.to_lowercase();
    l == "desktop.ini" || l == "thumbs.db" || l.starts_with("~$") || l.starts_with('.')
}

/// Что видно о файле: размер и не прятать ли (скрытый, системный, папка).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stat {
    pub size: u64,
    pub skip: bool,
}

fn stat_path(p: &Path) -> Option<Stat> {
    let m = std::fs::metadata(p).ok()?;
    let hidden_or_system = m.file_attributes() & 0x6 != 0;
    Some(Stat { size: m.len(), skip: m.is_dir() || hidden_or_system })
}

const ACT_ADDED: u32 = 1;
const ACT_REMOVED: u32 = 2;
const ACT_MODIFIED: u32 = 3;
const ACT_RENAMED_OLD: u32 = 4;
const ACT_RENAMED_NEW: u32 = 5;

/// Готовый файл ждёт, пока размер перестанет меняться.
struct Pending {
    name: String,
    size: Option<u64>,
    since: Instant,
}

/// Временный файл загрузки: опрашиваем размер, шлём «качается».
struct Active {
    name: String,
    size: Option<u64>,
    changed: Instant,
    sent: Option<(u64, Instant)>,
}

/// Логика одной папки без системных вызовов: события → ожидание → `Fresh`.
pub struct Tracker {
    dir: PathBuf,
    kind: Kind,
    /// Были при запуске или уже показаны (имена в нижнем регистре).
    old: HashSet<String>,
    pending: HashMap<String, Pending>,
    active: HashMap<String, Active>,
}

impl Tracker {
    pub fn new(dir: &Path, kind: Kind, existing: impl IntoIterator<Item = String>) -> Tracker {
        Tracker {
            dir: dir.to_path_buf(),
            kind,
            old: existing.into_iter().map(|n| n.to_lowercase()).collect(),
            pending: HashMap::new(),
            active: HashMap::new(),
        }
    }

    /// Есть кого опрашивать — нужен таймер; иначе спим до события.
    pub fn busy(&self) -> bool {
        !self.pending.is_empty() || !self.active.is_empty()
    }

    pub fn on_event(&mut self, action: u32, name: &str, now: Instant) {
        if name.is_empty() || name.contains('\\') || ignored_name(name) {
            return;
        }
        let key = name.to_lowercase();
        match action {
            ACT_REMOVED | ACT_RENAMED_OLD => {
                self.old.remove(&key);
                self.pending.remove(&key);
                self.active.remove(&key);
            }
            ACT_ADDED | ACT_MODIFIED | ACT_RENAMED_NEW => {
                if self.old.contains(&key) {
                    return;
                }
                if is_temp(name) {
                    if self.kind == Kind::Downloads {
                        let a = self.active.entry(key).or_insert(Active { name: name.to_string(), size: None, changed: now, sent: None });
                        a.changed = now;
                    }
                } else {
                    self.pending.entry(key).or_insert(Pending { name: name.to_string(), size: None, since: now });
                }
            }
            _ => {}
        }
    }

    /// После переполнения буфера событий: всё новое в папке — как «добавлено».
    pub fn rescan(&mut self, names: impl IntoIterator<Item = String>, now: Instant) {
        for n in names {
            let k = n.to_lowercase();
            if !self.old.contains(&k) && !self.pending.contains_key(&k) && !self.active.contains_key(&k) {
                self.on_event(ACT_ADDED, &n, now);
            }
        }
    }

    /// Опрос размеров. `stat` получает имя файла в папке.
    pub fn tick(&mut self, now: Instant, stat: impl Fn(&str) -> Option<Stat>) -> Vec<Fresh> {
        let mut out = Vec::new();

        self.active.retain(|_, a| {
            let Some(s) = stat(&a.name) else { return false };
            if s.skip {
                return false;
            }
            if a.size != Some(s.size) {
                a.size = Some(s.size);
                a.changed = now;
            }
            let fresh_size = a.sent.map_or(true, |(b, _)| b != s.size);
            let may = a.sent.map_or(true, |(_, t)| now.duration_since(t) >= THROTTLE);
            if fresh_size && may {
                out.push(Fresh::Downloading { name: display_name(&a.name), bytes: s.size });
                a.sent = Some((s.size, now));
            }
            // Встала и всё уже показано — бросаем опрос до следующего события.
            let shown = a.sent.is_some_and(|(b, _)| b == s.size);
            !(shown && now.duration_since(a.changed) >= STALL)
        });

        let mut done = Vec::new();
        self.pending.retain(|key, p| {
            let Some(s) = stat(&p.name) else { return false };
            if s.skip {
                done.push(key.clone());
                return false;
            }
            if p.size != Some(s.size) {
                p.size = Some(s.size);
                p.since = now;
                return true;
            }
            if now.duration_since(p.since) < STABLE {
                return true;
            }
            if s.size == 0 {
                // Пустая заглушка (Firefox кладёт её рядом с .part) — не загрузка; вырастет — придёт событие.
                return false;
            }
            // Рядом ещё лежит «name.part» и т. п. — загрузка не кончилась.
            if self.kind == Kind::Downloads && TEMP_EXTS.iter().any(|e| stat(&format!("{}{}", p.name, e)).is_some()) {
                return true;
            }
            let path = self.dir.join(&p.name);
            out.push(match self.kind {
                Kind::Downloads => Fresh::Downloaded { path, bytes: s.size },
                Kind::Screenshots => Fresh::Screenshot { path },
            });
            done.push(key.clone());
            false
        });
        self.old.extend(done);
        out
    }
}

/// Разбор буфера FILE_NOTIFY_INFORMATION: (действие, имя файла).
fn parse_notify(buf: &[u8]) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let mut off = 0usize;
    let rd = |at: usize| -> Option<u32> { buf.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])) };
    loop {
        let (Some(next), Some(action), Some(len)) = (rd(off), rd(off + 4), rd(off + 8)) else { break };
        let start = off + 12;
        let Some(bytes) = buf.get(start..start + len as usize) else { break };
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        out.push((action, String::from_utf16_lossy(&units)));
        if next == 0 {
            break;
        }
        off += next as usize;
    }
    out
}

fn list_names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

/// Следить за папкой (без подпапок), пока `sink` возвращает true.
/// Файлы, что были при запуске, не показываются. Ошибка — папку не открыть или её удалили.
pub fn watch_dir(dir: &Path, kind: Kind, mut sink: impl FnMut(Fresh) -> bool) -> Result<(), String> {
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
    unsafe {
        let h = CreateFileW(
            &HSTRING::from(dir.as_os_str()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
        .map_err(|e| format!("папка {}: {e}", dir.display()))?;
        let ev = match CreateEventW(None, true, false, None) {
            Ok(e) => e,
            Err(e) => {
                let _ = CloseHandle(h);
                return Err(e.to_string());
            }
        };
        // Выровнено по 4 байта, 64 КБ — предел и для сетевых папок.
        let mut buf = vec![0u32; 16 * 1024];
        let mut ov = OVERLAPPED { hEvent: ev, ..Default::default() };
        let arm = |buf: &mut Vec<u32>, ov: &mut OVERLAPPED| {
            let _ = ResetEvent(ev);
            ReadDirectoryChangesW(h, buf.as_mut_ptr() as *mut _, (buf.len() * 4) as u32, false, filter, None, Some(ov), None)
        };
        let mut result = arm(&mut buf, &mut ov).map_err(|e| e.to_string());
        // Список «старых» — уже после подписки: что появится между ними, тоже сочтём старым.
        let mut tr = Tracker::new(dir, kind, list_names(dir));
        let stat = |n: &str| stat_path(&dir.join(n));
        let mut pending_io = result.is_ok();
        while result.is_ok() {
            let wait = WaitForSingleObject(ev, if tr.busy() { TICK.as_millis() as u32 } else { INFINITE });
            let now = Instant::now();
            if wait == WAIT_OBJECT_0 {
                pending_io = false;
                let mut n = 0u32;
                if let Err(e) = GetOverlappedResult(h, &ov, &mut n, false) {
                    result = Err(e.to_string());
                    break;
                }
                let bytes = std::slice::from_raw_parts(buf.as_ptr() as *const u8, (n as usize).min(buf.len() * 4));
                if n == 0 {
                    // Буфер переполнился — событий не знаем, пересматриваем папку.
                    tr.rescan(list_names(dir), now);
                } else {
                    for (act, name) in parse_notify(bytes) {
                        tr.on_event(act, &name, now);
                    }
                }
                if let Err(e) = arm(&mut buf, &mut ov) {
                    result = Err(e.to_string());
                    break;
                }
                pending_io = true;
            }
            let mut stop = false;
            for f in tr.tick(now, stat) {
                if !sink(f) {
                    stop = true;
                    break;
                }
            }
            if stop {
                break;
            }
        }
        if pending_io {
            // Ядро ещё может писать в buf — отменяем и дожидаемся.
            let _ = CancelIoEx(h, Some(&ov));
            let mut n = 0u32;
            let _ = GetOverlappedResult(h, &ov, &mut n, true);
        }
        let _ = CloseHandle(ev);
        let _ = CloseHandle(h);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_registry_keys() {
        assert_eq!(app_name("C:#Program Files#Zoom#bin#Zoom.exe", false), "Zoom");
        assert_eq!(app_name("C:#Users#me#AppData#Local#Discord#app-1.0#Discord.EXE", false), "Discord");
        assert_eq!(app_name("Microsoft.WindowsCamera_8wekyb3d8bbwe", true), "WindowsCamera");
        assert_eq!(app_name("MSTeams_8wekyb3d8bbwe", true), "MSTeams");
        assert_eq!(exe_file("C:#Program Files#Zoom#bin#Zoom.exe"), "zoom.exe");
        assert!(in_use(5, 0));
        assert!(!in_use(5, 6));
        assert!(!in_use(0, 0));
    }

    #[test]
    fn names_dedupe_skip_self_and_dead() {
        let e = |raw: &str, packaged, start| Entry { raw: raw.into(), packaged, start };
        let list = [
            e("C:#Program Files#Zoom#bin#Zoom.exe", false, 100),
            e("D:#Zoom#zoom.exe", false, 100),
            e("C:#Users#u#AppData#Local#Programs#CiNotch#ci-notch.exe", false, 100),
            e("C:#Old#Dead.exe", false, 100),
            e("C:#Apps#Discord#app-1#Discord.exe", false, 100),
            e("C:#Apps#Secure.exe", false, 100),
            e("Microsoft.WindowsCamera_8wekyb3d8bbwe", true, 100),
            e("Old.Before_boot", true, 5),
        ];
        let mut r = Running::default();
        r.paths.insert(r"c:\program files\zoom\bin\zoom.exe".into());
        r.paths.insert(r"c:\users\u\appdata\local\programs\cinotch\ci-notch.exe".into());
        // Discord жив, но другой версии — запись от старой, не считаем.
        r.paths.insert(r"c:\apps\discord\app-2\discord.exe".into());
        // Путь не прочесть — сверяем по имени.
        r.blind.insert("secure.exe".into());
        assert_eq!(names(&list, 50, Some(&r)), vec!["Secure", "WindowsCamera", "Zoom"]);
        // Без списка процессов — верим реестру, но не тому, что до загрузки.
        assert_eq!(names(&list, 50, None), vec!["Dead", "Discord", "Secure", "WindowsCamera", "Zoom"]);
    }

    #[test]
    fn temp_rules() {
        assert!(is_temp("a.zip.crdownload"));
        assert!(is_temp("A.ZIP.PART"));
        assert!(is_temp("Unconfirmed 123.crdownload"));
        assert!(is_temp("x.tmp"));
        assert!(!is_temp("a.zip"));
        assert!(!is_temp(".part"));
        assert!(!is_temp("report.partial.pdf"));
        assert_eq!(display_name("file.zip.crdownload"), "file.zip");
        assert_eq!(display_name("file.zip"), "file.zip");
        assert!(ignored_name("desktop.ini"));
        assert!(ignored_name("~$doc.docx"));
        assert!(!ignored_name("doc.docx"));
    }

    #[test]
    fn parse_buffer() {
        let mut b = Vec::new();
        let rec = |b: &mut Vec<u8>, act: u32, name: &str, last: bool| {
            let n: Vec<u16> = name.encode_utf16().collect();
            let len = (n.len() * 2) as u32;
            let size = (12 + len as usize + 3) & !3;
            b.extend((if last { 0 } else { size as u32 }).to_le_bytes());
            b.extend(act.to_le_bytes());
            b.extend(len.to_le_bytes());
            for u in n {
                b.extend(u.to_le_bytes());
            }
            while b.len() % 4 != 0 {
                b.push(0);
            }
        };
        rec(&mut b, 1, "a.zip.crdownload", false);
        rec(&mut b, 5, "Скачано.zip", true);
        assert_eq!(parse_notify(&b), vec![(1, "a.zip.crdownload".to_string()), (5, "Скачано.zip".to_string())]);
        assert!(parse_notify(&[1, 2]).is_empty());
    }

    /// Папка понарошку: имя → размер.
    fn fake(files: &[(&str, u64)]) -> impl Fn(&str) -> Option<Stat> {
        let m: HashMap<String, u64> = files.iter().map(|(n, s)| (n.to_lowercase(), *s)).collect();
        move |n: &str| m.get(&n.to_lowercase()).map(|s| Stat { size: *s, skip: false })
    }

    #[test]
    fn download_flow_throttle_and_stable() {
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let dir = Path::new("C:\\D");
        let mut tr = Tracker::new(dir, Kind::Downloads, vec!["old.zip".to_string()]);

        // Старый файл не показываем.
        tr.on_event(ACT_MODIFIED, "OLD.zip", ms(0));
        assert!(!tr.busy());

        tr.on_event(ACT_ADDED, "big.iso.crdownload", ms(0));
        assert_eq!(tr.tick(ms(0), fake(&[("big.iso.crdownload", 10)])), vec![Fresh::Downloading { name: "big.iso".into(), bytes: 10 }]);
        // Через 0,5 с вырос — но ещё секунды не прошло.
        assert!(tr.tick(ms(500), fake(&[("big.iso.crdownload", 20)])).is_empty());
        assert_eq!(tr.tick(ms(1000), fake(&[("big.iso.crdownload", 30)])), vec![Fresh::Downloading { name: "big.iso".into(), bytes: 30 }]);
        // Размер тот же — повтора нет.
        assert!(tr.tick(ms(2100), fake(&[("big.iso.crdownload", 30)])).is_empty());

        // Переименовали во что-то готовое.
        tr.on_event(ACT_RENAMED_OLD, "big.iso.crdownload", ms(2200));
        tr.on_event(ACT_RENAMED_NEW, "big.iso", ms(2200));
        let f = fake(&[("big.iso", 30)]);
        assert!(tr.tick(ms(2200), &f).is_empty());
        assert!(tr.tick(ms(2700), &f).is_empty());
        assert!(tr.tick(ms(3200), &f).is_empty());
        assert_eq!(tr.tick(ms(3700), &f), vec![Fresh::Downloaded { path: dir.join("big.iso"), bytes: 30 }]);
        assert!(!tr.busy());
        // Повторные «изменён» уже показанного — тишина.
        tr.on_event(ACT_MODIFIED, "big.iso", ms(4000));
        assert!(!tr.busy());
    }

    #[test]
    fn firefox_placeholder_waits_for_part() {
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let mut tr = Tracker::new(Path::new("C:\\D"), Kind::Downloads, Vec::<String>::new());
        tr.on_event(ACT_ADDED, "f.bin", ms(0));
        tr.on_event(ACT_ADDED, "f.bin.part", ms(0));
        let mut seen = Vec::new();
        for i in 0..6 {
            seen.extend(tr.tick(ms(i * 500), fake(&[("f.bin", 0), ("f.bin.part", 100)])));
        }
        assert!(seen.iter().all(|f| matches!(f, Fresh::Downloading { .. })));
        // Пустая заглушка отпала, .part остался.
        assert!(!tr.pending.contains_key("f.bin"));
        // Готово: .part переехал на место заглушки.
        tr.on_event(ACT_REMOVED, "f.bin", ms(3000));
        tr.on_event(ACT_RENAMED_OLD, "f.bin.part", ms(3000));
        tr.on_event(ACT_RENAMED_NEW, "f.bin", ms(3000));
        let f = fake(&[("f.bin", 100)]);
        let mut out = Vec::new();
        for i in 0..5 {
            out.extend(tr.tick(ms(3000 + i * 500), &f));
        }
        assert_eq!(out, vec![Fresh::Downloaded { path: Path::new("C:\\D").join("f.bin"), bytes: 100 }]);
    }

    #[test]
    fn screenshot_and_growing_file() {
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let mut tr = Tracker::new(Path::new("C:\\S"), Kind::Screenshots, Vec::<String>::new());
        tr.on_event(ACT_ADDED, "Screenshot 1.png", ms(0));
        tr.on_event(ACT_ADDED, "desktop.ini", ms(0));
        tr.on_event(ACT_ADDED, "x.tmp", ms(0));
        let mut out = Vec::new();
        for (i, size) in [100, 200, 300, 300, 300, 300].into_iter().enumerate() {
            out.extend(tr.tick(ms(i as u64 * 500), fake(&[("Screenshot 1.png", size)])));
        }
        assert_eq!(out, vec![Fresh::Screenshot { path: Path::new("C:\\S").join("Screenshot 1.png") }]);
        assert!(!tr.busy());
    }

    /// Ручная проверка: `cargo test --release watch::tests::manual -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn manual() {
        println!("Privacy сейчас: {:?}", privacy_now());
        println!("Downloads: {:?}", crate::install::known(&FOLDERID_Downloads));
        println!("Screenshots: {:?}", crate::install::known(&FOLDERID_Screenshots));

        // Своё дерево HKCU\Software\CiNotchWatchTest в том же виде, что ConsentStore; потом удаляем.
        let reg = |args: &[&str]| {
            let ok = std::process::Command::new("reg").args(args).output().map(|o| o.status.success()).unwrap_or(false);
            assert!(ok, "reg {args:?}");
        };
        let base = r"HKCU\Software\CiNotchWatchTest";
        let exe = std::env::current_exe().unwrap();
        let me = exe.to_string_lossy().replace('\\', "#");
        let start = (boot_filetime() + 120_000_000_000).to_string(); // после загрузки
        let add = |key: String, start: &str, stop: &str| {
            reg(&["add", &key, "/v", "LastUsedTimeStart", "/t", "REG_QWORD", "/d", start, "/f"]);
            reg(&["add", &key, "/v", "LastUsedTimeStop", "/t", "REG_QWORD", "/d", stop, "/f"]);
        };
        add(format!(r"{base}\webcam\NonPackaged\{me}"), &start, "0"); // мы сами, живы
        add(format!(r"{base}\webcam\NonPackaged\C:#Nowhere#Ghost.exe"), &start, "0"); // процесса нет
        add(format!(r"{base}\webcam\Microsoft.WindowsCamera_8wekyb3d8bbwe"), &start, "0");
        add(format!(r"{base}\microphone\Some.Recorder_abc"), &start, &start); // уже отпустил
        let p = privacy_from(&[(HKEY_CURRENT_USER, w!(r"Software\CiNotchWatchTest"))]);
        reg(&["delete", base, "/f"]);
        println!("Privacy из пробного дерева: {p:?}");
        let mut want = vec![exe.file_stem().unwrap().to_string_lossy().into_owned(), "WindowsCamera".to_string()];
        want.sort_by_key(|s| s.to_lowercase());
        assert_eq!(p.camera, want);
        assert!(p.mic.is_empty());

        let dir = std::env::temp_dir().join(format!("ci-notch-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.txt"), b"old").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let d2 = dir.clone();
        let th = std::thread::spawn(move || {
            watch_dir(&d2, Kind::Downloads, |f| {
                let last = matches!(f, Fresh::Downloaded { .. });
                let _ = tx.send(f);
                !last
            })
        });
        std::thread::sleep(Duration::from_millis(300));
        // Как браузер: временный файл растёт, потом переименование.
        let tmp = dir.join("demo.zip.crdownload");
        for i in 1..=4 {
            std::fs::write(&tmp, vec![7u8; 100_000 * i]).unwrap();
            std::fs::write(dir.join("old.txt"), b"old changed").unwrap();
            std::thread::sleep(Duration::from_millis(600));
        }
        std::fs::rename(&tmp, dir.join("demo.zip")).unwrap();
        let t0 = Instant::now();
        let mut got = Vec::new();
        while let Ok(f) = rx.recv_timeout(Duration::from_secs(10)) {
            println!("{:>6} мс  {:?}", t0.elapsed().as_millis(), f);
            let end = matches!(f, Fresh::Downloaded { .. });
            got.push(f);
            if end {
                break;
            }
        }
        println!("watch_dir вернул: {:?}", th.join().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(got.iter().any(|f| matches!(f, Fresh::Downloading { name, .. } if name == "demo.zip")));
        assert_eq!(got.last(), Some(&Fresh::Downloaded { path: dir.join("demo.zip"), bytes: 400_000 }));
    }
}
