//! «Что было открыто»: программы с окнами, запись сессии и запуск волной.
#![allow(dead_code)]
use crate::util::now;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use windows::core::{w, Interface, BOOL, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWM_CLOAKED_SHELL};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HPALETTE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Security::{GetTokenInformation, TokenStatistics, TOKEN_QUERY, TOKEN_STATISTICS};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug, PartialEq)]
pub struct AppEntry {
    /// Полный путь exe; пусто у пакетных (Store/MSIX) — их запускаем по AUMID.
    pub exe: String,
    pub aumid: Option<String>,
    pub name: String,
    /// Опознание: путь exe или AUMID в нижнем регистре.
    pub key: String,
}

impl AppEntry {
    fn to_json(&self) -> Value {
        json!({ "exe": self.exe, "aumid": self.aumid, "name": self.name, "key": self.key })
    }

    fn from_json(v: &Value) -> Option<AppEntry> {
        let exe = v["exe"].as_str().unwrap_or("").to_string();
        let aumid = v["aumid"].as_str().filter(|s| !s.is_empty()).map(String::from);
        if exe.is_empty() && aumid.is_none() {
            return None;
        }
        let key = key_of(&exe, aumid.as_deref());
        let name = v["name"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| fallback_name(&exe, aumid.as_deref()));
        Some(AppEntry { exe, aumid, name, key })
    }

    /// Что отдать оболочке: путь exe или «shell:AppsFolder\AUMID».
    fn shell_path(&self) -> String {
        match &self.aumid {
            Some(a) => format!("shell:AppsFolder\\{a}"),
            None => self.exe.clone(),
        }
    }
}

fn key_of(exe: &str, aumid: Option<&str>) -> String {
    aumid.unwrap_or(exe).to_lowercase()
}

/// «Microsoft.WindowsTerminal_8wekyb3d8bbwe!App» → «WindowsTerminal».
fn aumid_tail(a: &str) -> String {
    let family = a.split('!').next().unwrap_or(a);
    let pkg = family.split('_').next().unwrap_or(family);
    let tail = pkg.rsplit('.').next().unwrap_or(pkg);
    if tail.is_empty() { a.to_string() } else { tail.to_string() }
}

fn exe_stem(exe: &str) -> String {
    Path::new(exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn fallback_name(exe: &str, aumid: Option<&str>) -> String {
    aumid.map(aumid_tail).unwrap_or_else(|| exe_stem(exe))
}

/// Свои потоки и чужие вызовы: COM нужен оболочке и WIC; повторный вызов безвреден.
fn com() {
    thread_local!(static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    ON.with(|c| {
        if !c.get() {
            c.set(true);
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
        }
    });
}

// ---------- что открыто сейчас ----------

/// Оболочка Windows и служебные окна — не «программы».
const SKIP_EXE: &[&str] = &[
    "applicationframehost.exe",
    "textinputhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "lockapp.exe",
    "systemsettings.exe",
    "shellhost.exe",
    "widgets.exe",
    "ci-notch.exe",
    // Без аргументов запуска они ничего не откроют.
    "rundll32.exe",
    "dllhost.exe",
    "conhost.exe",
    "openconsole.exe",
];

/// Пакеты оболочки (начало AUMID, нижний регистр). Параметры тоже не восстанавливаем.
const SKIP_AUMID: &[&str] = &[
    "windows.immersivecontrolpanel",
    "microsoft.windows.shellexperiencehost",
    "microsoft.windows.startmenuexperiencehost",
    "microsoftwindows.client.cbs",
    "microsoftwindows.client.core",
    "microsoft.lockapp",
    "microsoft.windows.search",
];

/// Пропустить ли окно: имя exe в нижнем регистре, AUMID и класс окна.
fn skip(exe_name: &str, aumid: Option<&str>, class: &str) -> bool {
    if exe_name == "explorer.exe" {
        // Проводник — только окна папок; рабочий стол и панель задач не в счёт.
        return class != "CabinetWClass";
    }
    if SKIP_EXE.contains(&exe_name) {
        return true;
    }
    let a = aumid.unwrap_or("").to_lowercase();
    !a.is_empty() && SKIP_AUMID.iter().any(|p| a.starts_with(p))
}

unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> BOOL {
    let v = unsafe { &mut *(l.0 as *mut Vec<HWND>) };
    v.push(h);
    TRUE
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Окно как в Alt+Tab: видимое, без владельца, не служебное, с заголовком и размером.
/// Спрятанное оболочкой окно оставляем, только если оно на другом рабочем столе.
unsafe fn is_app_window(h: HWND, vdm: Option<&IVirtualDesktopManager>) -> bool {
    unsafe {
        if !IsWindowVisible(h).as_bool() || GetWindowTextLengthW(h) == 0 {
            return false;
        }
        if GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 && ex & WS_EX_APPWINDOW.0 == 0 {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r).is_err() || r.right <= r.left || r.bottom <= r.top {
            return false;
        }
        let mut cloak = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloak as *mut u32 as _, 4);
        if cloak != 0 {
            let elsewhere = cloak == DWM_CLOAKED_SHELL && vdm.and_then(|m| m.IsWindowOnCurrentVirtualDesktop(h).ok()).is_some_and(|b| !b.as_bool());
            return elsewhere;
        }
        true
    }
}

/// Путь exe и AUMID процесса (AUMID есть только у пакетных).
fn proc_info(pid: u32) -> Option<(String, Option<String>)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let exe = if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        };
        let mut abuf = [0u16; 256];
        let mut alen = abuf.len() as u32;
        let aumid = (GetApplicationUserModelId(h, &mut alen, Some(PWSTR(abuf.as_mut_ptr()))) == ERROR_SUCCESS)
            .then(|| String::from_utf16_lossy(&abuf[..(alen as usize).saturating_sub(1).min(abuf.len())]))
            .filter(|s| !s.is_empty());
        let _ = CloseHandle(h);
        Some((exe, aumid))
    }
}

/// AUMID окна (свойство System.AppUserModel.ID) — так видно UWP-программу за ApplicationFrameHost.
fn window_aumid(h: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
        let key = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };
        let mut pv = store.GetValue(&key).ok()?;
        let s = PropVariantToStringAlloc(&pv).ok();
        let _ = PropVariantClear(&mut pv);
        let s = s?;
        let out = s.to_string().ok();
        CoTaskMemFree(Some(s.0 as _));
        out.filter(|x| !x.is_empty())
    }
}

fn names() -> &'static Mutex<HashMap<String, String>> {
    static N: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    N.get_or_init(Default::default)
}

/// Описание файла из ресурса версии («Google Chrome», «Telegram Desktop»).
fn file_desc(exe: &str) -> Option<String> {
    unsafe {
        let p = HSTRING::from(exe);
        let n = GetFileVersionInfoSizeW(&p, None);
        if n == 0 {
            return None;
        }
        let mut buf = vec![0u8; n as usize];
        GetFileVersionInfoW(&p, None, n, buf.as_mut_ptr() as _).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let mut langs = Vec::new();
        if VerQueryValueW(buf.as_ptr() as _, w!("\\VarFileInfo\\Translation"), &mut ptr, &mut len).as_bool() && len >= 4 && !ptr.is_null() {
            let s = std::slice::from_raw_parts(ptr as *const u16, len as usize / 2);
            langs.extend(s.chunks_exact(2).map(|c| format!("{:04x}{:04x}", c[0], c[1])));
        }
        langs.extend(["040904b0".to_string(), "040904e4".into(), "000004b0".into()]);
        for l in langs {
            let q = HSTRING::from(format!("\\StringFileInfo\\{l}\\FileDescription"));
            if VerQueryValueW(buf.as_ptr() as _, &q, &mut ptr, &mut len).as_bool() && len > 0 && !ptr.is_null() {
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, len as usize));
                let s = s.trim_end_matches('\0').trim();
                if !s.is_empty() {
                    return Some(s.to_string());
                }
            }
        }
        None
    }
}

/// Имя пакетной программы, как в «Пуске».
fn packaged_name(aumid: &str) -> Option<String> {
    com();
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(format!("shell:AppsFolder\\{aumid}")), None).ok()?;
        let p = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.filter(|s| !s.is_empty() && !s.contains('!'))
    }
}

fn entry(exe: String, aumid: Option<String>) -> AppEntry {
    let key = key_of(&exe, aumid.as_deref());
    let cached = names().lock().unwrap().get(&key).cloned();
    let name = cached.unwrap_or_else(|| {
        let n = match &aumid {
            Some(a) => packaged_name(a),
            None => file_desc(&exe),
        }
        .unwrap_or_else(|| fallback_name(&exe, aumid.as_deref()));
        names().lock().unwrap().insert(key.clone(), n.clone());
        n
    });
    let exe = if aumid.is_some() { String::new() } else { exe };
    AppEntry { exe, aumid, name, key }
}

/// Программы с окнами прямо сейчас, по одной на программу, в порядке окон сверху вниз.
pub fn running() -> Vec<AppEntry> {
    com();
    let mut wins: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut wins as *mut Vec<HWND> as isize));
    }
    let vdm: Option<IVirtualDesktopManager> = unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL).ok() };
    let me = unsafe { GetCurrentProcessId() };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for h in wins {
        if !unsafe { is_app_window(h, vdm.as_ref()) } {
            continue;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if pid == me {
            continue;
        }
        let Some((exe, mut aumid)) = proc_info(pid) else { continue };
        let exe_name = exe.rsplit('\\').next().unwrap_or("").to_lowercase();
        let class = class_of(h);
        if exe_name == "applicationframehost.exe" {
            // Рамка UWP: настоящая программа — в свойствах окна.
            aumid = window_aumid(h);
            if aumid.is_none() {
                continue;
            }
        } else if skip(&exe_name, aumid.as_deref(), &class) {
            continue;
        }
        if aumid.as_deref().is_some_and(|a| skip("", Some(a), &class)) || (exe.is_empty() && aumid.is_none()) {
            continue;
        }
        let e = entry(exe, aumid);
        if seen.insert(e.key.clone()) {
            out.push(e);
        }
    }
    out
}

// ---------- запись сессии ----------

fn current_path() -> PathBuf {
    crate::conf::dir().join("session-current.json")
}

fn last_path() -> PathBuf {
    crate::conf::dir().join("session-last.json")
}

fn ignore_path() -> PathBuf {
    crate::conf::dir().join("session-ignore.json")
}

fn read_json(p: &Path) -> Value {
    let Ok(bytes) = std::fs::read(p) else { return Value::Null };
    let text = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    serde_json::from_slice(text).unwrap_or(Value::Null)
}

fn write_json(p: &Path, v: &Value) {
    let _ = std::fs::create_dir_all(crate::conf::dir());
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, p);
    }
}

/// Сессия = загрузка Windows (минута старта) + вход пользователя (LUID входа):
/// при «быстром запуске» выключение — это гибернация и время загрузки не меняется, а вход — новый.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SessionId {
    boot: i64,
    logon: u64,
}

fn boot_minute(now: i64, tick_ms: u64) -> i64 {
    let b = now - (tick_ms / 1000) as i64;
    (b + 30).div_euclid(60) * 60
}

fn logon_luid() -> u64 {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return 0;
        }
        let mut st = TOKEN_STATISTICS::default();
        let mut ret = 0u32;
        let ok = GetTokenInformation(tok, TokenStatistics, Some(&mut st as *mut _ as _), std::mem::size_of::<TOKEN_STATISTICS>() as u32, &mut ret).is_ok();
        let _ = CloseHandle(tok);
        if ok { ((st.AuthenticationId.HighPart as u32 as u64) << 32) | st.AuthenticationId.LowPart as u64 } else { 0 }
    }
}

fn current_id() -> SessionId {
    SessionId { boot: boot_minute(now(), unsafe { GetTickCount64() }), logon: logon_luid() }
}

fn session_json(id: SessionId, apps: &[AppEntry]) -> Value {
    json!({
        "boot": id.boot,
        "logon": id.logon,
        "saved": now(),
        "apps": apps.iter().map(AppEntry::to_json).collect::<Vec<_>>(),
    })
}

fn session_id(v: &Value) -> Option<SessionId> {
    Some(SessionId { boot: v["boot"].as_i64()?, logon: v["logon"].as_u64().unwrap_or(0) })
}

fn session_apps(v: &Value) -> Vec<AppEntry> {
    let mut seen = HashSet::new();
    v["apps"].as_array().map(|a| a.iter().filter_map(AppEntry::from_json).filter(|e| seen.insert(e.key.clone())).collect()).unwrap_or_default()
}

/// Перенести ли прошлый «current» в «last»: другая загрузка (часы могут сдвинуться — допуск 2 мин)
/// или другой вход. Пустой список не переносим, чтобы не затереть хорошую прошлую сессию.
fn should_rotate(old: &Value, cur: SessionId) -> bool {
    let Some(prev) = session_id(old) else { return false };
    let new = (prev.boot - cur.boot).abs() > 120 || prev.logon != cur.logon;
    new && !session_apps(old).is_empty()
}

pub struct Recorder {
    id: SessionId,
    last: Vec<AppEntry>,
    /// Последний записанный список не пуст (под этим замком идёт и запись файла).
    io: Mutex<bool>,
}

impl Recorder {
    fn write(&self, shutdown: bool) {
        let apps = running();
        let mut had = self.io.lock().unwrap();
        // При выключении окна уже закрываются — пустым хороший снимок не затираем.
        if shutdown && apps.is_empty() && *had {
            return;
        }
        write_json(&current_path(), &session_json(self.id, &apps));
        *had = !apps.is_empty();
    }

    /// Записать сейчас. Для выключения лучше звать на WM_QUERYENDSESSION — к WM_ENDSESSION программы уже закрываются.
    pub fn save_now(&self) {
        self.write(true);
    }

    /// Прошлая сессия в порядке записи; пусто, если её ещё нет.
    pub fn last(&self) -> Vec<AppEntry> {
        self.last.clone()
    }

    /// Что предложить вернуть: прошлая сессия без «не восстанавливать» и без уже открытых.
    pub fn pending(&self) -> Vec<AppEntry> {
        let ign: HashSet<String> = ignored().into_iter().collect();
        let busy: HashSet<String> = running().into_iter().map(|e| e.key).collect();
        self.last.iter().filter(|e| !ign.contains(&e.key) && !busy.contains(&e.key)).cloned().collect()
    }
}

/// Перед первой записью новой сессии прошлый «current» становится «last».
pub fn spawn_recorder() -> Arc<Recorder> {
    let id = current_id();
    let old = read_json(&current_path());
    if should_rotate(&old, id) {
        let _ = std::fs::rename(current_path(), last_path());
    }
    let r = Arc::new(Recorder { id, last: session_apps(&read_json(&last_path())), io: Mutex::new(false) });
    let bg = r.clone();
    std::thread::spawn(move || {
        com();
        loop {
            bg.write(false);
            std::thread::sleep(Duration::from_secs(120));
        }
    });
    r
}

// ---------- запуск ----------

/// Запустить одну программу; false — её больше нет (exe удалён, пакет снят) или оболочка отказала.
pub fn launch(e: &AppEntry) -> bool {
    com();
    unsafe {
        let r = match &e.aumid {
            Some(_) => {
                let path = HSTRING::from(e.shell_path());
                if SHCreateItemFromParsingName::<_, _, IShellItem>(&path, None).is_err() {
                    return false;
                }
                ShellExecuteW(None, w!("open"), w!("explorer.exe"), &path, PCWSTR::null(), SW_SHOWNORMAL)
            }
            None => {
                let p = Path::new(&e.exe);
                if !p.is_file() {
                    return false;
                }
                let dir = HSTRING::from(p.parent().map(|d| d.as_os_str()).unwrap_or_default());
                ShellExecuteW(None, w!("open"), &HSTRING::from(&e.exe), PCWSTR::null(), &dir, SW_SHOWNORMAL)
            }
        };
        r.0 as usize > 32
    }
}

/// Запустить волной в фоне: по одной раз в ~350 мс, уже открытые пропускаем.
pub fn launch_wave(list: Vec<AppEntry>) {
    std::thread::spawn(move || {
        com();
        let mut skip: HashSet<String> = running().into_iter().map(|e| e.key).collect();
        let mut first = true;
        for e in list {
            if !skip.insert(e.key.clone()) {
                continue;
            }
            if !first {
                std::thread::sleep(Duration::from_millis(350));
            }
            first = false;
            launch(&e);
        }
    });
}

// ---------- значки ----------

fn icons() -> &'static Mutex<HashMap<String, Option<Vec<u8>>>> {
    static I: OnceLock<Mutex<HashMap<String, Option<Vec<u8>>>>> = OnceLock::new();
    I.get_or_init(Default::default)
}

/// PNG значка программы px×px с прозрачностью; кэшируется в памяти.
pub fn icon_png(e: &AppEntry, px: u32) -> Option<Vec<u8>> {
    let ck = format!("{}|{px}", e.key);
    if let Some(v) = icons().lock().unwrap().get(&ck) {
        return v.clone();
    }
    com();
    let v = unsafe { render_icon(&e.shell_path(), px.clamp(8, 256)).ok() };
    icons().lock().unwrap().insert(ck, v.clone());
    v
}

unsafe fn render_icon(path: &str, px: u32) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let f: IShellItemImageFactory = item.cast()?;
        let hb = f.GetImage(SIZE { cx: px as i32, cy: px as i32 }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)?;
        let r = encode_png(hb, px);
        let _ = DeleteObject(hb.into());
        r
    }
}

/// Оболочка отдаёт альфу то умноженной, то прямой; совсем без альфы — непрозрачная картинка.
fn fix_alpha(px: &mut [u8]) {
    if px.chunks_exact(4).all(|p| p[3] == 0) {
        px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        return;
    }
    let premul = px.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
    if premul {
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a != 0 && a != 255 {
                for c in &mut p[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
}

unsafe fn encode_png(hb: HBITMAP, px: u32) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bmp = wic.CreateBitmapFromHBITMAP(hb, HPALETTE::default(), WICBitmapUseAlpha)?;
        let (mut w, mut h) = (0u32, 0u32);
        bmp.GetSize(&mut w, &mut h)?;
        let src: IWICBitmapSource = if w != px || h != px {
            let sc = wic.CreateBitmapScaler()?;
            sc.Initialize(&bmp, px, px, WICBitmapInterpolationModeHighQualityCubic)?;
            sc.cast()?
        } else {
            bmp.cast()?
        };
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(&src, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None::<&IWICPalette>, 0.0, WICBitmapPaletteTypeMedianCut)?;
        let mut buf = vec![0u8; (px * px * 4) as usize];
        conv.CopyPixels(std::ptr::null(), px * 4, &mut buf)?;
        fix_alpha(&mut buf);
        let out = wic.CreateBitmapFromMemory(px, px, &GUID_WICPixelFormat32bppBGRA, px * 4, &buf)?;
        let stream = SHCreateMemStream(None).ok_or_else(|| windows::core::Error::from(E_OUTOFMEMORY))?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut props) = (None, None);
        enc.CreateNewFrame(&mut frame, &mut props)?;
        let frame = frame.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        frame.Initialize(props.as_ref())?;
        frame.SetSize(px, px)?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt)?;
        frame.WriteSource(&out, std::ptr::null())?;
        frame.Commit()?;
        enc.Commit()?;
        let mut size = 0u64;
        stream.Seek(0, STREAM_SEEK_END, Some(&mut size))?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut data = vec![0u8; size as usize];
        let mut read = 0u32;
        stream.Read(data.as_mut_ptr() as _, size as u32, Some(&mut read)).ok()?;
        data.truncate(read as usize);
        Ok(data)
    }
}

// ---------- «не восстанавливать» ----------

pub fn ignored() -> Vec<String> {
    parse_ignored(&read_json(&ignore_path()))
}

fn parse_ignored(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(|s| s.to_lowercase()).collect()).unwrap_or_default()
}

pub fn set_ignored(key: &str, on: bool) {
    let mut list = ignored();
    let key = key.to_lowercase();
    list.retain(|k| *k != key);
    if on {
        list.push(key);
    }
    write_json(&ignore_path(), &json!(list));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe(p: &str, name: &str) -> AppEntry {
        AppEntry { exe: p.into(), aumid: None, name: name.into(), key: p.to_lowercase() }
    }

    #[test]
    fn json_round_trip() {
        let apps = vec![
            exe(r"C:\Program Files\Google\Chrome\Application\chrome.exe", "Google Chrome"),
            AppEntry { exe: String::new(), aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()), name: "Терминал".into(), key: "microsoft.windowsterminal_8wekyb3d8bbwe!app".into() },
        ];
        let id = SessionId { boot: 1_764_000_000, logon: 0x1_0000_abcd };
        let v: Value = serde_json::from_str(&session_json(id, &apps).to_string()).unwrap();
        assert_eq!(session_apps(&v), apps);
        assert_eq!(session_id(&v), Some(id));
    }

    #[test]
    fn corrupt_and_partial() {
        assert!(session_apps(&Value::Null).is_empty());
        assert!(session_apps(&json!({"apps": "x"})).is_empty());
        // Без имени — имя из пути; пустые и повторы выкидываем.
        let v = json!({"apps": [{"exe": r"C:\X\Foo.exe"}, {"exe": ""}, {"exe": r"c:\x\foo.EXE"}, 5]});
        let a = session_apps(&v);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "Foo");
        assert_eq!(a[0].key, r"c:\x\foo.exe");
        assert!(parse_ignored(&json!({"a": 1})).is_empty());
        assert_eq!(parse_ignored(&json!(["A", 3, "b"])), vec!["a", "b"]);
    }

    #[test]
    fn rotation() {
        let cur = SessionId { boot: 1_000_020, logon: 7 };
        let apps = [exe(r"c:\a.exe", "a")];
        let same = session_json(SessionId { boot: 1_000_080, logon: 7 }, &apps);
        let reboot = session_json(SessionId { boot: 990_000, logon: 7 }, &apps);
        let relogon = session_json(SessionId { boot: 1_000_020, logon: 9 }, &apps);
        let empty = session_json(SessionId { boot: 990_000, logon: 7 }, &[]);
        assert!(!should_rotate(&same, cur));
        assert!(should_rotate(&reboot, cur));
        assert!(should_rotate(&relogon, cur));
        assert!(!should_rotate(&empty, cur));
        assert!(!should_rotate(&Value::Null, cur));
        assert_eq!(boot_minute(10_000, 3_029_000), 6_960);
        assert_eq!(boot_minute(10_000, 3_031_000), 6_960);
    }

    #[test]
    fn exclusions() {
        assert!(skip("explorer.exe", None, "Progman"));
        assert!(skip("explorer.exe", None, "Shell_TrayWnd"));
        assert!(!skip("explorer.exe", None, "CabinetWClass"));
        assert!(skip("textinputhost.exe", None, "x"));
        assert!(skip("ci-notch.exe", None, "CiNotchWindow"));
        assert!(skip("", Some("windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"), ""));
        assert!(skip("searchhost.exe", Some("MicrosoftWindows.Client.CBS_cw5n1h2txyewy!CrossDevice"), ""));
        assert!(!skip("chrome.exe", None, "Chrome_WidgetWin_1"));
        assert!(!skip("windowsterminal.exe", Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), "CASCADIA_HOSTING_WINDOW_CLASS"));
    }

    #[test]
    fn names_and_alpha() {
        assert_eq!(aumid_tail("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), "WindowsTerminal");
        assert_eq!(aumid_tail("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "SpotifyMusic");
        assert_eq!(exe_stem(r"C:\Program Files\App\Some.App.exe"), "Some.App");
        let mut p = vec![0, 0, 0, 0, 10, 20, 30, 0];
        fix_alpha(&mut p);
        assert_eq!(p, vec![0, 0, 0, 255, 10, 20, 30, 255]);
        let mut p = vec![64, 64, 64, 128, 1, 2, 3, 255];
        fix_alpha(&mut p);
        assert_eq!(p, vec![128, 128, 128, 128, 1, 2, 3, 255]);
        let mut p = vec![200, 10, 10, 128];
        fix_alpha(&mut p);
        assert_eq!(p, vec![200, 10, 10, 128]);
    }

    /// Файлы сессии во временной папке: cargo test --release apps::tests::recorder_files -- --ignored
    #[test]
    #[ignore]
    fn recorder_files() {
        let tmp = std::env::temp_dir().join("cinotch-apps-test");
        let _ = std::fs::remove_dir_all(&tmp);
        unsafe { std::env::set_var("APPDATA", &tmp) };
        let old = [exe(r"c:\old\one.exe", "One")];
        write_json(&current_path(), &session_json(SessionId { boot: 1000, logon: 1 }, &old));
        set_ignored(r"C:\Old\One.exe", true);
        assert_eq!(ignored(), vec![r"c:\old\one.exe"]);
        let r = spawn_recorder();
        assert_eq!(r.last(), old);
        assert!(r.pending().is_empty());
        set_ignored(r"c:\old\one.exe", false);
        assert_eq!(r.pending(), old);
        r.save_now();
        let cur = read_json(&current_path());
        assert_eq!(session_id(&cur), Some(r.id));
        assert!(!session_apps(&cur).is_empty());
        // Повторный старт в той же сессии ничего не переносит.
        assert!(!should_rotate(&cur, current_id()));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Ручная проверка: cargo test --release apps::tests::manual -- --ignored --nocapture
    #[test]
    #[ignore]
    fn manual() {
        let list = running();
        unsafe {
            let mut wins: Vec<HWND> = Vec::new();
            let _ = EnumWindows(Some(collect), LPARAM(&mut wins as *mut Vec<HWND> as isize));
            let vdm: Option<IVirtualDesktopManager> = CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL).ok();
            let mut classes: HashMap<String, Vec<String>> = HashMap::new();
            for h in wins.into_iter().filter(|&h| is_app_window(h, vdm.as_ref())) {
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let exe = proc_info(pid).map(|p| p.0).unwrap_or_default();
                let n = exe.rsplit('\\').next().unwrap_or("").to_lowercase();
                let a = if n == "applicationframehost.exe" { format!(" aumid={:?}", window_aumid(h)) } else { String::new() };
                classes.entry(n).or_default().push(class_of(h) + &a);
            }
            println!("-- окна, прошедшие фильтр Alt+Tab (exe: классы):");
            for (k, v) in &classes {
                println!("   {k}: {v:?}");
            }
        }
        println!("-- running(): {}", list.len());
        for e in &list {
            let file = e.exe.rsplit('\\').next().unwrap_or("");
            println!("   {:<28} exe={:<24} aumid={:?}", e.name, file, e.aumid);
        }
        let e = list.iter().find(|e| e.aumid.is_some()).or(list.first()).expect("нет окон");
        let png = icon_png(e, 48).expect("значок");
        let out = std::env::temp_dir().join("cinotch-icon-test.png");
        std::fs::write(&out, &png).unwrap();
        println!("-- значок {} → {} ({} байт)", e.name, out.display(), png.len());
        if let Some(e2) = list.iter().find(|e| e.aumid.is_none()) {
            println!("-- значок exe {}: {:?} байт", e2.name, icon_png(e2, 48).map(|p| p.len()));
        }
    }
}
