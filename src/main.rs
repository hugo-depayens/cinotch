#![recursion_limit = "256"]
//! CiNotch — чёлка под камерой: статусы GitHub Actions и коммиты организации.
#![windows_subsystem = "windows"]

mod apps;
mod bg;
mod conf;
mod drop;
mod edit;
mod gfx;
mod gh;
mod http;
mod i18n;
mod ask;
mod install;
mod md;
mod health;
mod hooks;
mod media;
mod osd;
mod snapshot;
mod pocket;
mod sys;
mod tools;
mod net;
mod hw;
mod appvol;
mod clipsync;
mod clip;
mod term;
mod notes;
mod tg;
mod ui;
mod update;
mod util;
mod watch;

use conf::Config;
use gfx::Gfx;
use gh::{Cmd, Shared, Snapshot, EV_RUN_DONE, EV_RUN_START, WM_APP_DATA};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicBool, Ordering};
use edit::{LineEdit, Move};
use ui::{Act, EditTarget, Hit, IslandView, Mode, View, LEFTS, PAGES, POLLS, RIGHTS};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER: usize = 1;
/// Повтор чтения буфера обмена (RDP, виртуалки).
const TIMER_CLIP: usize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Повторный запуск (ярлык на рабочем столе) просит уже работающую копию раскрыться.
const WM_APP_SHOW: u32 = 0x8000 + 2;
const CLASS: PCWSTR = w!("CiNotchWindow");
const WM_APP_MEDIA_MSG: u32 = media::WM_APP_MEDIA;
const WM_APP_ASK_MSG: u32 = ask::WM_APP_ASK;
/// Кадр анимации: шлёт поток, который ждёт обновления экрана (DwmFlush) — движение в такт монитору.
const WM_APP_FRAME: u32 = 0x8000 + 8;
/// Иконки программ и файлов посчитаны в фоне.
const WM_APP_ICONS: u32 = 0x8000 + 12;
const HOTKEY_ASK: i32 = 1;
const HOTKEY_ESC: i32 = 2;
const HOTKEY_TODO: i32 = 3;
/// Стрелки ←→↑↓ (4..=7), пока панель раскрыта.
const HOTKEY_ARROW: i32 = 4;
/// Микрофон вкл/выкл и пипетка.
const HOTKEY_MIC: i32 = 8;
const HOTKEY_PICK: i32 = 9;
const HOTKEY_TERM: i32 = 10;
const HOTKEY_CLIP: i32 = 11;
const ARROWS: [VIRTUAL_KEY; 4] = [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN];

/// Имя exe процесса, которому принадлежит окно (в нижнем регистре).
fn window_exe(h: HWND) -> String {
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(p);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
        path.rsplit('\\').next().unwrap_or("").to_string()
    }
}

/// Программы скриншотов и записи экрана: их окно выделения на весь экран — не игра и не видео.
const CAPTURE_TOOLS: [&str; 10] = [
    "screenclippinghost.exe",
    "snippingtool.exe",
    "screensketch.exe",
    "sharex.exe",
    "lightshot.exe",
    "greenshot.exe",
    "flameshot.exe",
    "snipaste.exe",
    "obs64.exe",
    "gamebar.exe",
];

/// «ctrl+shift+c» → модификаторы и клавиша для RegisterHotKey.
fn parse_hotkey(s: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = MOD_NOREPEAT;
    let mut key = None;
    for part in s.to_lowercase().split('+').map(str::trim) {
        match part {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "shift" => mods |= MOD_SHIFT,
            "alt" => mods |= MOD_ALT,
            "win" => mods |= MOD_WIN,
            "space" => key = Some(0x20),
            k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => key = Some(k.to_ascii_uppercase().as_bytes()[0] as u32),
            k if k.starts_with('f') && k[1..].parse::<u32>().is_ok_and(|n| (1..=12).contains(&n)) => key = Some(0x6F + k[1..].parse::<u32>().ok()?),
            _ => return None,
        }
    }
    key.map(|k| (mods, k))
}

fn hotkey_label(s: &str) -> String {
    s.split('+').map(|p| {
        let p = p.trim();
        match p.to_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_string(),
            "shift" => "Shift".into(),
            "alt" => "Alt".into(),
            "win" => "Win".into(),
            "space" => "Пробел".into(),
            other => other.to_uppercase(),
        }
    }).collect::<Vec<_>>().join("+")
}

fn copy_text(hwnd: HWND, text: &str) {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    let w: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                let _ = GlobalUnlock(h);
                let _ = SetClipboardData(13, Some(HANDLE(h.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

fn paste_text(hwnd: HWND) -> Option<String> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let out = GetClipboardData(13).ok().and_then(|h| {
            let hg = HGLOBAL(h.0);
            let p = GlobalLock(hg) as *const u16;
            if p.is_null() {
                return None;
            }
            let mut n = 0;
            while *p.add(n) != 0 && n < 100_000 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(hg);
            Some(s)
        });
        let _ = CloseClipboard();
        out
    }
}

struct Mon {
    rect: RECT,
    dpi: u32,
}

struct App {
    hwnd: HWND,
    g: Gfx,
    sh: Arc<Shared>,
    tx: Sender<Cmd>,
    /// 0 — свёрнута, 1 — раскрыта; пружина с лёгким перелётом.
    x: f32,
    vel: f32,
    target: f32,
    last: Instant,
    start: Instant,
    page: usize,
    settings: bool,
    mouse: Option<(f32, f32)>,
    inside: bool,
    tracking: bool,
    hover_since: Option<Instant>,
    leave_at: Option<Instant>,
    peek_until: Option<Instant>,
    hits: Vec<Hit>,
    hidden: bool,
    fs_check: Instant,
    timer_ms: u32,
    mon: Mon,
    monitors: usize,
    scale: f32,
    /// `--open`: держать раскрытой (для снимков и отладки).
    pinned: bool,
    /// Прокрутка: копим рывки тачпада до «щелчка» колеса, после листания ждём паузы.
    wheel_acc: i32,
    wheel_last: Instant,
    wheel_quiet: Option<Instant>,
    /// Что показывает панель: CI, музыку или систему (по клику на ушко).
    mode: Mode,
    media: Arc<Mutex<media::Media>>,
    media_tx: Sender<media::Cmd>,
    sys: Arc<sys::SysShared>,
    /// Перемотка перетаскиванием: полоса и куда тянут.
    drag: Option<gfx::Rect>,
    seek: Option<f32>,
    tz: i64,
    /// «Спросить Claude»: вопросы, ввод с клавиатуры (окно принимает фокус только в этом режиме).
    ask: Arc<ask::AskShared>,
    focus: bool,
    high: Option<u16>,
    ask_max: f32,
    idle_at: Instant,
    /// Esc закрывает панель: клавиша перехватывается, только пока панель раскрыта по вашему желанию.
    esc_on: bool,
    arrows_on: bool,
    /// Какое окно было впереди, когда открыли вопрос: ушли в другое — прячемся.
    fg_open: isize,
    /// Сколько проверок подряд впереди полноэкранное окно (прячемся не сразу).
    fs_hits: u32,
    /// Панель раскрылась сама по событию CI — тогда Esc не перехватываем (вы, может, печатаете в другом окне).
    peek_auto: bool,
    /// Прокрутка ответа Claude, которая плавно догоняет цель.
    ask_scroll: f32,
    ask_tgt: f32,
    frames: Arc<Frames>,
    frame_thread: std::thread::Thread,
    frames_on: bool,
    /// Перетаскивание файла: что несут, «кармашек», его сдвиг за курсором и вытягивание вниз.
    dnd: Arc<Mutex<drop::DragState>>,
    pocket: Option<ui::DropView>,
    pocket_until: Option<Instant>,
    pull: f32,
    pull_vel: f32,
    pull_target: f32,
    reach: f32,
    reach_target: f32,
    cursor: (f32, f32),
    /// «Живой остров»: что показать, до какого времени, что делать по щелчку; и пружина вытягивания.
    island: Option<(IslandView, Instant, IslandAct)>,
    isl: f32,
    isl_vel: f32,
    osd: Arc<osd::OsdShared>,
    health: Arc<health::HealthShared>,
    /// «Карман»: полка и задачи; вкладка; поле ввода панели (задача, адрес).
    bag: pocket::Pocket,
    pocket_tab: usize,
    health_detail: Option<usize>,
    edit: Option<(EditTarget, LineEdit)>,
    /// Поле ввода на экране и его прокрутка — для щелчков в тексте; тянем выделение мышью.
    field_geo: Option<(gfx::Rect, f32)>,
    selecting: bool,
    /// Сессии Claude Code (через хуки).
    sessions: Vec<hooks::Session>,
    hooks_ok: bool,
    recorder: Arc<apps::Recorder>,
    apps_list: Vec<(apps::AppEntry, bool)>,
    icons: std::collections::HashMap<String, Arc<Vec<u8>>>,
    icons_rx: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
    icons_asked: std::collections::HashSet<String>,
    timer: Option<i64>,
    net: Option<(f64, f64)>,
    net_prev: Option<(Instant, u64, u64)>,
    net_hist: std::collections::VecDeque<f64>,
    battery: Option<(u8, bool)>,
    /// Куда тянется «остров» (1 — показан); анимация идёт, пока не доехал.
    isl_tgt: f32,
    tg_ok: bool,
    drop_left: bool,
    drop_text: bool,
    /// Перенос чёлки мышью: где нажали (экран), за какую точку держим окно, плавный доезд на место.
    press: Option<(i32, i32)>,
    moving: Option<(i32, i32)>,
    win: (i32, i32, i32, i32),
    slide: Option<(i32, i32, Instant)>,
    /// Нажали на файл полки — если потянут, вытаскиваем его наружу.
    shelf_press: Option<(usize, i32, i32)>,
    watch: Arc<watch::WatchShared>,
    camera: bool,
    mic: bool,
    /// Раздел настроек; мастер первого запуска (шаг); ждём новое сочетание клавиш (строка).
    set_tab: usize,
    setup: Option<usize>,
    capture: Option<u8>,
    /// Вышла новая версия (номер).
    update: Option<String>,
    /// «Инструменты»: вкладка, порты (и когда опрошены), «Стоп» ждёт подтверждения, пипетка, микрофон.
    dev_tab: usize,
    ports: Vec<tools::Port>,
    ports_at: Option<Instant>,
    port_confirm: Option<(u16, Instant)>,
    /// Соединения и адаптеры (когда опрошены), внешний адрес («…» — узнаём), фильтр, прокрутка, выбор разделов.
    conns: Vec<net::Conn>,
    conns_at: Option<Instant>,
    adapters: Vec<net::Adapter>,
    adapters_at: Option<Instant>,
    public_ip: Option<String>,
    /// Последнее известное: (название VPN, системный прокси); None — ещё не смотрели.
    vpn_state: Option<(Option<String>, Option<String>)>,
    /// Самая свежая находка антивируса, о которой уже сказали.
    av_seen: Option<i64>,
    sys_setup: bool,
    /// Тянут полосу громкости программы: (полоса, значение).
    vol_drag: Option<(gfx::Rect, f32)>,
    sys_scroll: usize,
    sys_wheel: i32,
    net_filter: String,
    dev_scroll: usize,
    dev_wheel: i32,
    dev_setup: bool,
    colors: Vec<String>,
    mic_muted: Option<bool>,
    /// История буфера — только в памяти.
    clips: Vec<clip::Clip>,
    /// Открыли сочетанием: выбор стрелками и вставка в прежнее окно.
    clip_pick: Option<usize>,
    /// Номер содержимого буфера, которое уже прочли (подстраховка, если уведомление не пришло).
    clip_seq: u32,
    clip_seq_at: Instant,
    term: term::Term,
    /// Подсказки терминала считаются, только когда меняется набранное или папка.
    term_sugg: (String, Option<String>, Vec<(String, String)>),
    /// Повторы чтения буфера, когда он занят (RDP, виртуалки).
    clip_tries: u8,
    /// Текст, который мы сами положили из общего буфера, и от кого — не отправлять обратно.
    clip_echo: Option<(String, String)>,
    clip_net: Option<clipsync::Sync>,
    clip_setup: bool,
    /// Состояние общего буфера для подвала (ошибка, «отправлено на 1 из 2»).
    clip_status: Arc<Mutex<Option<String>>>,
    /// Плитки, календарь, уведомления, новая версия.
    bg: Arc<bg::BgShared>,
    updating: bool,
    /// Запросы разрешений Claude Code: номер, проект, инструмент, что, до какого времени ждём.
    perms: Vec<(String, String, String, String, Instant)>,
    perm_ok: bool,
    /// Стоимость и контекст сессий: номер сессии → ($, %).
    stats: std::collections::HashMap<String, (Option<f32>, Option<f32>)>,
}

/// Что делает щелчок по «острову».
#[derive(Clone, Debug)]
enum IslandAct {
    None,
    Mode(Mode),
    Session(String),
    Pocket(usize),
    /// Открыть ссылку (подключиться к встрече).
    Url(String),
    /// Открыть раздел настроек.
    Settings(usize),
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// Поток кадров: пока идёт анимация, раз за обновление экрана просит окно нарисовать следующий кадр.
struct Frames {
    on: AtomicBool,
    pending: AtomicBool,
}

fn spawn_frames(hwnd: isize) -> (Arc<Frames>, std::thread::Thread) {
    let f = Arc::new(Frames { on: AtomicBool::new(false), pending: AtomicBool::new(false) });
    let f2 = f.clone();
    let t = std::thread::spawn(move || loop {
        if !f2.on.load(Ordering::Acquire) {
            std::thread::park();
            continue;
        }
        if unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_err() {
            std::thread::sleep(Duration::from_millis(8));
        }
        if f2.on.load(Ordering::Acquire) && !f2.pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_FRAME, WPARAM(0), LPARAM(0));
            }
        }
    });
    (f, t.thread().clone())
}

/// «отчёт.pdf и ещё 2».
fn summary(files: &[std::path::PathBuf]) -> String {
    let first = files.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    match files.len() {
        0 | 1 => first,
        n => format!("{first} и ещё {}", n - 1),
    }
}

unsafe extern "system" fn mon_cb(h: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
    let v = &mut *(lp.0 as *mut Vec<HMONITOR>);
    v.push(h);
    BOOL(1)
}

/// Экраны: основной первым, дальше слева направо.
fn monitors() -> Vec<Mon> {
    let mut hs: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(mon_cb), LPARAM(&mut hs as *mut _ as isize));
    }
    let mut out: Vec<(bool, Mon)> = hs
        .into_iter()
        .filter_map(|h| unsafe {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(h, &mut mi).as_bool() {
                return None;
            }
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            Some((mi.dwFlags & MONITORINFOF_PRIMARY != 0, Mon { rect: mi.rcMonitor, dpi: dx }))
        })
        .collect();
    out.sort_by_key(|(p, m)| (!*p, m.rect.left, m.rect.top));
    out.into_iter().map(|(_, m)| m).collect()
}

const DEFENDER_URL: &str = "windowsdefender://threat/";

fn open_url(url: &str) {
    // Плюс журнал защиты Windows (остров о находке Defender).
    if url.starts_with("https://") || url.starts_with("http://localhost:") || url == DEFENDER_URL {
        unsafe {
            ShellExecuteW(None, w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }
}

/// Журнал для отладки: включается переменной CINOTCH_LOG=путь.
pub fn log(msg: &str) {
    if let Some(p) = std::env::var_os("CINOTCH_LOG") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{} {msg}", util::now());
        }
    }
}

fn lo(lp: LPARAM) -> i32 {
    (lp.0 & 0xffff) as u16 as i16 as i32
}

fn hi(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) & 0xffff) as u16 as i16 as i32
}

impl App {
    fn cfg(&self) -> Config {
        self.sh.cfg.lock().unwrap().clone()
    }

    fn edit(&self, f: impl FnOnce(&mut Config)) {
        let mut c = self.sh.cfg.lock().unwrap();
        f(&mut c);
        i18n::set_en(c.en());
        conf::save(&c);
    }

    fn refresh(&self) {
        let _ = self.tx.send(Cmd::Refresh);
    }

    fn place(&mut self) {
        let mons = monitors();
        self.monitors = mons.len();
        let want = self.cfg().monitor as usize;
        let idx = if want < self.monitors { want } else { 0 };
        if let Some(m) = mons.into_iter().nth(idx) {
            self.scale = m.dpi as f32 / 96.0;
            self.g.dpi = m.dpi as f32;
            self.mon = m;
        }
    }

    fn render(&mut self) {
        if self.hidden {
            return;
        }
        let cfg = self.cfg();
        let drop_mode = self.mode == Mode::Drop;
        let ew = ui::panel_w(self.mode);
        let eh = if drop_mode { ui::DH + self.reach } else { ui::panel_h(self.mode) };
        let edge = cfg.edge();
        let (wd, hd) = if edge {
            ui::size_edge(self.x.max(0.0), ew, eh, self.isl.clamp(0.0, 1.2))
        } else {
            ui::size(self.x.max(0.0), ui::has_sides(&cfg), ew, eh, self.isl.clamp(0.0, 1.2))
        };
        // «Кармашку» нужен запас по бокам (он съезжает за курсором) и снизу (ореол, ловящий курсор).
        let margin = if drop_mode && !edge { ui::PULL } else { 0.0 };
        let (wd, hd) = (wd + 2.0 * margin, hd + if drop_mode && !edge { 44.0 } else { 0.0 });
        let s = self.scale;
        let (wp, hp) = ((wd * s).ceil() as i32 + 1, (hd * s).ceil() as i32 + 1);
        let dx = if edge { 0.0 } else { margin + self.pull };
        let pocket = self.pocket.clone().map(|mut p| {
            p.cx = wd / 2.0 + self.cursor.0 - dx;
            p.cy = self.cursor.1;
            p
        });
        let ex = self.extra();
        let view = View {
            x: self.x,
            page: self.page,
            settings: self.settings,
            mouse: self.mouse,
            t: self.start.elapsed().as_secs_f32(),
            now: util::now(),
            autostart: cfg.autostart,
            monitors: self.monitors,
            mode: self.mode,
            seek: self.seek,
            tz: self.tz,
            eh,
            focus: self.focus,
            hotkey: hotkey_label(&cfg.hotkey),
            ask_max: std::cell::Cell::new(0.0),
            ask_scroll: self.ask_scroll,
            ew,
            dx,
            drop: pocket,
            ex,
            field: std::cell::Cell::new(None),
        };
        if let Err(e) = self.g.ensure_dib(wp, hp).and_then(|_| self.g.begin(wp, hp)) {
            log(&format!("begin {wp}x{hp}: {e}"));
            return;
        }
        let hits = {
            let snap = self.sh.snap.lock().unwrap();
            let media = self.media.lock().unwrap();
            let tele = self.sys.t.lock().unwrap();
            let ask = self.ask.st.lock().unwrap();
            ui::draw(&mut self.g, &view, &snap, &cfg, &media, &tele, &ask)
        };
        self.ask_max = view.ask_max.get();
        self.field_geo = view.field.get();
        if let Err(e) = self.g.end() {
            log(&format!("end: {e}"));
        }
        self.hits = hits;
        let (x, y) = self.position(wp, hp, &cfg);
        self.win = (x, y, wp, hp);
        self.g.present(self.hwnd, x, y, wp, hp);
    }

    /// Где окно: у верхнего края по центру, слева или справа; пока тянут — за курсором; после — доезжает.
    fn position(&mut self, wp: i32, hp: i32, cfg: &Config) -> (i32, i32) {
        let anchor = cfg.anchor.as_str();
        let r = self.mon.rect;
        if let Some((gx, gy)) = self.moving {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            return (pt.x - gx, pt.y - gy);
        }
        let pad = (12.0 * self.scale) as i32;
        let x = match anchor {
            "left" => r.left + pad,
            "right" | "edge-right" => r.right - wp,
            "edge-left" => r.left,
            _ => r.left + ((r.right - r.left) - wp) / 2,
        };
        let x = if anchor == "right" { x - pad } else { x };
        // У края: середина окна на высоте edge_y, но целиком на экране.
        let y = if cfg.edge() {
            let cy = r.top + (cfg.edge_y * (r.bottom - r.top) as f32) as i32;
            (cy - hp / 2).clamp(r.top, (r.bottom - hp).max(r.top))
        } else {
            r.top
        };
        if let Some((fx, fy, t)) = self.slide {
            let k = (t.elapsed().as_secs_f32() / 0.28).min(1.0);
            if k >= 1.0 {
                self.slide = None;
            } else {
                let e = 1.0 - (1.0 - k).powi(3);
                return (fx + ((x - fx) as f32 * e) as i32, fy + ((y - fy) as f32 * e) as i32);
            }
        }
        (x, y)
    }

    /// Данные для новых панелей.
    fn extra(&mut self) -> ui::Extra {
        let sys_open = self.mode == Mode::Sys && self.target > 0.5;
        // Сеть и батарея — раз в 2 с и только при открытой «Системе» (опрос сетевых карт не бесплатный).
        if sys_open && self.net_prev.is_none_or(|(t, _, _)| t.elapsed() >= Duration::from_secs(2)) {
            let (rx, tx) = osd::net_bytes();
            let now = Instant::now();
            if let Some((t, r0, t0)) = self.net_prev {
                let dt = (now - t).as_secs_f64();
                let down = rx.saturating_sub(r0) as f64 / dt;
                self.net = Some((down, tx.saturating_sub(t0) as f64 / dt));
                self.net_hist.push_back(down);
                while self.net_hist.len() > 30 {
                    self.net_hist.pop_front();
                }
            }
            self.net_prev = Some((now, rx, tx));
            self.battery = osd::battery();
        }
        let st = |s: &hooks::SessState| match s {
            hooks::SessState::Working => 0,
            hooks::SessState::Waiting => 1,
            hooks::SessState::Done => 2,
            hooks::SessState::Ended => 3,
        };
        let term_v = self.term_view();
        ui::Extra {
            island: self.island.as_ref().map(|i| i.0.clone()),
            isl: self.isl.clamp(0.0, 1.15),
            sessions: self.sessions.iter().map(|s| {
                let (cost, ctx) = self.stats.get(&s.id).copied().unwrap_or((None, None));
                ui::SessView { project: s.project.clone(), state: st(&s.state), message: s.message.clone(), since: s.since, cost, ctx }
            }).collect(),
            hooks_ok: self.hooks_ok,
            health: self.health.checks.lock().unwrap().clone(),
            pocket: self.bag.clone(),
            pocket_tab: self.pocket_tab,
            health_detail: self.health_detail,
            apps: self.apps_list.iter().map(|(a, on)| ui::AppView { key: a.key.clone(), name: a.name.clone(), on: *on, running: false }).collect(),
            icons: self.icons.clone(),
            camera: self.camera && self.cfg().privacy,
            mic: self.mic && self.cfg().privacy,
            timer: self.timer,
            net: if sys_open { self.net } else { None },
            battery: if sys_open { self.battery } else { None },
            net_hist: {
                let max = self.net_hist.iter().copied().fold(1.0, f64::max);
                self.net_hist.iter().map(|d| (d / max * 100.0) as f32).collect()
            },
            edit: self.edit.clone(),
            tg_ok: self.tg_ok,
            drop_left: self.drop_left,
            drop_text: self.drop_text,
            live: true,
            set_tab: self.set_tab,
            setup: self.setup,
            capture: self.capture,
            keys: {
                let c = self.cfg();
                [c.hotkey, c.todo_hotkey, c.mic_hotkey, c.picker_hotkey, c.term_hotkey, c.clip_hotkey].iter().map(|k| if k.is_empty() { "выкл".to_string() } else { hotkey_label(k) }).collect()
            },
            perm_on: self.perm_ok,
            update: self.update.clone(),
            dev_tab: self.dev_tab,
            ports: self.ports.clone(),
            port_confirm: self.port_confirm.filter(|(_, t)| t.elapsed() < Duration::from_secs(4)).map(|(p, _)| p),
            conns: self.conns.clone(),
            adapters: self.adapters.clone(),
            lan_ip: net::lan_ip(&self.adapters),
            public_ip: self.public_ip.clone(),
            net_filter: match &self.edit {
                Some((EditTarget::NetFilter, e)) => e.text(),
                _ => self.net_filter.clone(),
            },
            dev_scroll: self.dev_scroll,
            dev_setup: self.dev_setup,
            sys_setup: self.sys_setup,
            sys_scroll: self.sys_scroll,
            vpn: self.vpn_state.as_ref().and_then(|s| s.0.clone()),
            proxy: self.vpn_state.as_ref().and_then(|s| s.1.clone()),
            uptime: unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } / 1000,
            ask_on: self.cfg().tab_on("ask"),
            vol_drag: self.vol_drag.map(|(_, f)| f),
            term: term_v,
            colors: self.colors.clone(),
            mic_muted: self.mic_muted,
            clips: self.clips.clone(),
            clip_sel: self.clip_pick,
            clip_on: self.cfg().clipboard || self.cfg().clip_sync,
            clip_setup: self.clip_setup,
            clip_sync: self.cfg().clip_sync,
            clip_code: self.cfg().clip_code,
            clip_peers: self.cfg().clip_peers,
            clip_status: self.clip_status.lock().unwrap().clone(),
            host: std::env::var("COMPUTERNAME").unwrap_or_default(),
            tiles: self.bg.tiles.lock().unwrap().clone(),
            meeting: self.bg.next.lock().unwrap().clone(),
            updating: self.updating,
            notes_on: self.cfg().notes,
            perms: self.perms.iter().map(|(id, project, tool, detail, until)| ui::PermView { id: id.clone(), project: project.clone(), tool: tool.clone(), detail: detail.clone(), left: until.saturating_duration_since(Instant::now()).as_secs() as i64 }).collect(),
        }
    }

    /// Показать «остров» на `secs` секунд.
    /// VPN или прокси включились/отключились — короткий остров (если не выключено).
    fn vpn_check(&mut self) {
        let cur = (net::vpn_name(&self.adapters), net::proxy());
        let prev = self.vpn_state.replace(cur.clone());
        let Some(prev) = prev else { return };
        if prev == cur || !self.cfg().vpn_alerts {
            return;
        }
        let (on, title, sub) = match (&cur, &prev) {
            ((Some(n), _), (None, _)) => (true, "VPN включён".to_string(), n.clone()),
            ((None, _), (Some(n), _)) => (false, "VPN отключён".to_string(), n.clone()),
            ((_, Some(p)), (_, None)) => (true, "Прокси включён".to_string(), p.clone()),
            ((_, None), (_, Some(_))) => (false, "Прокси отключён".to_string(), "прямое подключение".to_string()),
            _ => return,
        };
        let color = if on { 0x56d364 } else { 0x8b949e };
        self.notify(IslandView { icon: "\u{E705}".into(), color, title, sub, ..Default::default() }, 4.0, IslandAct::None);
    }

    /// Defender нашёл что-то новое — красный остров, щелчок открывает журнал защиты.
    fn av_check(&mut self) {
        let fresh: Vec<hw::Threat> = {
            let t = self.sys.t.lock().unwrap();
            let Some(av) = &t.av else { return };
            let newest = av.threats.iter().map(|x| x.at).max().unwrap_or(0);
            let seen = match self.av_seen {
                Some(s) => s,
                // Первая проверка после запуска: старое не показываем, только последние 15 минут.
                None => util::now() - 15 * 60,
            };
            if self.av_seen.is_some_and(|s| s >= newest) {
                return;
            }
            self.av_seen = Some(newest.max(seen));
            av.threats.iter().filter(|x| x.at > seen).cloned().collect()
        };
        if fresh.is_empty() || !self.cfg().av_alerts {
            return;
        }
        let t = &fresh[0];
        let title = if fresh.len() > 1 { format!("Антивирус: находок {}", fresh.len()) } else { "Антивирус нашёл угрозу".to_string() };
        let what = if t.name.is_empty() { t.file.clone() } else { t.name.clone() };
        let sub = if t.done { format!("{what} · обезврежено") } else { format!("{what} · нужно решение") };
        self.notify(IslandView { icon: "\u{EA18}".into(), color: 0xff7b72, title, sub, ..Default::default() }, 12.0, IslandAct::Url(DEFENDER_URL.into()));
    }

    fn notify(&mut self, v: IslandView, secs: f32, act: IslandAct) {
        if !self.cfg().island {
            return;
        }
        self.island = Some((v, Instant::now() + Duration::from_secs_f32(secs), act));
    }

    /// Иконки программ и файлов — в фоне, по мере готовности.
    fn want_icons(&mut self, list: Vec<(String, apps::AppEntry)>) {
        let need: Vec<(String, apps::AppEntry)> = list.into_iter().filter(|(k, _)| !self.icons.contains_key(k) && self.icons_asked.insert(k.clone())).collect();
        if need.is_empty() {
            return;
        }
        let rx = self.icons_rx.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            for (k, e) in need {
                if let Some(png) = apps::icon_png(&e, 64) {
                    rx.lock().unwrap().push((k, png));
                }
            }
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_ICONS, WPARAM(0), LPARAM(0));
            }
        });
    }

    fn shelf_icons(&mut self) {
        let list = self
            .bag
            .shelf
            .iter()
            .filter(|i| i.kind == pocket::Kind::File)
            .map(|i| (format!("file:{}", i.value), apps::AppEntry { exe: i.value.clone(), aumid: None, name: String::new(), key: i.value.to_lowercase() }))
            .collect();
        self.want_icons(list);
    }

    fn refresh_apps(&mut self) {
        let keep: std::collections::HashMap<String, bool> = self.apps_list.iter().map(|(a, on)| (a.key.clone(), *on)).collect();
        self.apps_list = self.recorder.pending().into_iter().map(|a| {
            let on = keep.get(&a.key).copied().unwrap_or(true);
            (a, on)
        }).collect();
        let list = self.apps_list.iter().map(|(a, _)| (format!("app:{}", a.key), a.clone())).collect();
        self.want_icons(list);
    }

    fn animating(&self) -> bool {
        self.x != self.target
            || self.vel != 0.0
            || self.pull != self.pull_target
            || self.pull_vel != 0.0
            || self.reach != self.reach_target
            || (self.mode == Mode::Ask && self.ask_scroll != self.ask_tgt)
            || self.pocket.as_ref().is_some_and(|p| p.stage == ui::DropStage::Hover)
            || self.isl_vel != 0.0
            || (self.isl_tgt - self.isl).abs() > 0.001
            || self.moving.is_some()
            || self.slide.is_some()
    }

    fn schedule(&mut self) {
        let active = self.sh.snap.lock().unwrap().runs.iter().any(|r| r.state.active());
        let playing = self.cfg().left == "media" && self.media.lock().unwrap().playing;
        // Анимация идёт по кадрам экрана (поток Frames); таймер в это время — только страховка.
        let anim = !self.hidden && self.animating();
        if anim != self.frames_on {
            self.frames_on = anim;
            self.frames.on.store(anim, Ordering::Release);
            if anim {
                self.frame_thread.unpark();
            }
        }
        let sending = self.pocket.as_ref().is_some_and(|p| p.stage == ui::DropStage::Sending);
        let ms = if self.hidden {
            1000
        } else if anim {
            250
        } else if self.hover_since.is_some() || self.leave_at.is_some() {
            30
        } else if active || sending || (self.mode == Mode::Ask && self.ask.st.lock().unwrap().running) {
            40
        } else if self.typing() && self.focus {
            250
        } else if self.drag.is_some() || (playing && self.target > 0.5 && self.mode == Mode::Media) {
            50
        } else if playing {
            // Свёрнута: в ушке пляшет эквалайзер, ему хватает 10 кадров в секунду.
            100
        } else if self.pocket_until.is_some() || self.island.is_some() {
            100
        } else if self.peek_until.is_some() {
            100
        } else {
            1000
        };
        if ms != self.timer_ms {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER, ms, None);
            }
            self.timer_ms = ms;
        }
        self.sync_esc();
    }

    fn collapse(&mut self) {
        if self.pinned {
            return;
        }
        self.target = 0.0;
        self.settings = false;
        self.end_capture();
        self.peek_auto = false;
        self.pull_target = 0.0;
        self.reach_target = 0.0;
        self.edit = None;
        self.clip_pick = None;
        if self.focus {
            self.set_focusable(false);
        }
        self.ask.st.lock().unwrap().list = false;
    }

    /// Окно обычно не берёт фокус (чтобы не мешать работе); для ввода вопроса — берёт.
    fn set_focusable(&mut self, on: bool) {
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let na = WS_EX_NOACTIVATE.0 as isize;
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, if on { ex & !na } else { ex | na });
            if on {
                let _ = SetForegroundWindow(self.hwnd);
                let _ = SetFocus(Some(self.hwnd));
            }
        }
        self.focus = on;
    }

    fn open_ask(&mut self) {
        if self.hidden {
            self.hidden = false;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.mode = Mode::Ask;
        self.settings = false;
        self.target = 1.0;
        self.peek_until = None;
        self.hover_since = None;
        self.set_focusable(true);
        self.fg_open = unsafe { GetForegroundWindow() }.0 as isize;
    }

    /// Вкладки с полем ввода, которое держит клавиатуру, пока панель открыта.
    fn typing(&self) -> bool {
        matches!(self.mode, Mode::Ask | Mode::Term) || (self.clip_pick.is_some() && self.mode == Mode::Pocket)
    }

    /// Терминал: панель раскрыта, клавиатура — в строку команды.
    fn open_term(&mut self) {
        if self.hidden {
            self.hidden = false;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.edit = None;
        self.mode = Mode::Term;
        self.settings = false;
        self.target = 1.0;
        self.peek_until = None;
        self.hover_since = None;
        self.set_focusable(true);
        self.fg_open = unsafe { GetForegroundWindow() }.0 as isize;
    }

    fn term_view(&mut self) -> ui::TermView {
        if self.mode != Mode::Term {
            return ui::TermView::default();
        }
        let s = self.term.st.lock().unwrap();
        let text = s.input.text();
        let key = format!("{text}\u{1}{}\u{1}{}", s.cwd.display(), s.history.len());
        if self.term_sugg.0 != key {
            let exes = s.exes.lock().unwrap();
            let (ghost, chips) = term::suggest(&text, &s.cwd, &s.history, &exes);
            self.term_sugg = (key, ghost, chips);
        }
        let n = s.lines.len();
        let end = n.saturating_sub(s.scroll);
        let start = end.saturating_sub(40);
        ui::TermView {
            lines: s.lines[start..end].to_vec(),
            total: n,
            scroll: s.scroll,
            cwd: term::short_cwd(&s.cwd),
            running: s.running.is_some(),
            secs: s.started.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0),
            input: s.input.clone(),
            ghost: self.term_sugg.1.clone(),
            chips: self.term_sugg.2.clone(),
            shell: term::shell_name(),
        }
    }

    fn term_scroll(&mut self, rows: i64) {
        let mut s = self.term.st.lock().unwrap();
        let max = s.lines.len().saturating_sub(5) as i64;
        s.scroll = (s.scroll as i64 + rows).clamp(0, max.max(0)) as usize;
    }

    /// Tab: дописать серую подсказку.
    fn term_complete(&mut self) {
        let text = self.term.st.lock().unwrap().input.text();
        let ghost = self.term_sugg.1.clone().or_else(|| term::suggest(&text, &self.term.st.lock().unwrap().cwd.clone(), &[], &[]).0);
        if let Some(gh) = ghost.filter(|g| g.to_lowercase().starts_with(&text.to_lowercase())) {
            let mut s = self.term.st.lock().unwrap();
            s.input.set(&gh);
            s.hist_pos = None;
        }
    }

    /// Горячая клавиша задач: «Карман» → «Задачи», курсор сразу в поле новой задачи.
    fn open_tasks(&mut self) {
        let fg = unsafe { GetForegroundWindow() }.0 as isize;
        if self.hidden {
            self.hidden = false;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.switch(Mode::Pocket);
        self.pocket_tab = 1;
        self.start_edit(EditTarget::Task);
        self.fg_open = fg;
    }

    /// Сочетание буфера: история открыта, стрелки выбирают, Enter вставляет туда, где были.
    fn open_clips(&mut self) {
        let fg = unsafe { GetForegroundWindow() }.0 as isize;
        if self.hidden {
            self.hidden = false;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.on_clipboard();
        self.switch(Mode::Pocket);
        self.pocket_tab = 3;
        self.clip_setup = false;
        self.clip_pick = Some(0);
        self.set_focusable(true);
        self.fg_open = fg;
    }

    /// Вставить выбранное в прежнее окно.
    fn clip_paste(&mut self, i: usize) {
        let Some(c) = self.clips.get(i).cloned() else { return };
        let fg = self.fg_open;
        self.clip_pick = None;
        clip::write(self.hwnd, &c.data);
        self.collapse();
        clip::paste_into(fg);
    }

    /// Горячие клавиши из настроек: спросить, задачи, микрофон, пипетка. Пустая строка — выключена.
    /// Возвращает те, что не удалось занять.
    fn register_keys(&mut self) -> Vec<String> {
        let c = self.cfg();
        let mut busy = Vec::new();
        for (id, hk) in [(HOTKEY_ASK, &c.hotkey), (HOTKEY_TODO, &c.todo_hotkey), (HOTKEY_MIC, &c.mic_hotkey), (HOTKEY_PICK, &c.picker_hotkey), (HOTKEY_TERM, &c.term_hotkey), (HOTKEY_CLIP, &c.clip_hotkey)] {
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
            // Без Claude сочетание «Спросить Claude» свободно для других программ.
            if hk.is_empty() || self.capture.is_some() || (id == HOTKEY_ASK && !c.claude) || (id == HOTKEY_TERM && !c.tab_on("term")) || (id == HOTKEY_CLIP && !c.clipboard) {
                continue;
            }
            match parse_hotkey(hk) {
                Some((mods, vk)) => unsafe {
                    if RegisterHotKey(Some(self.hwnd), id, mods, vk).is_err() {
                        conf::log_error(&format!("горячая клавиша {hk} занята другой программой"));
                        busy.push(hotkey_label(hk));
                    }
                },
                None => conf::log_error(&format!("не понял горячую клавишу «{hk}»")),
            }
        }
        busy
    }

    /// Ждём новое сочетание: свои клавиши на время отпускаем, окно берёт клавиатуру.
    fn begin_capture(&mut self, i: u8) {
        self.capture = Some(i);
        self.register_keys();
        if !self.focus {
            self.set_focusable(true);
        }
    }

    fn end_capture(&mut self) {
        if self.capture.take().is_some() {
            self.register_keys();
            if self.focus && !self.typing() {
                self.set_focusable(false);
            }
        }
    }

    /// Нажатие, пока ждём сочетание. Esc — отмена, Backspace/Delete — выключить, одни модификаторы — ждём дальше.
    fn capture_key(&mut self, vk: u16) {
        let Some(i) = self.capture else { return };
        let vk = VIRTUAL_KEY(vk);
        if matches!(vk, VK_CONTROL | VK_SHIFT | VK_MENU | VK_LWIN | VK_RWIN | VK_LCONTROL | VK_RCONTROL | VK_LSHIFT | VK_RSHIFT | VK_LMENU | VK_RMENU) {
            return;
        }
        let combo = match vk {
            VK_ESCAPE => return self.end_capture(),
            VK_BACK | VK_DELETE => Some(String::new()),
            _ => {
                let key = match vk.0 {
                    0x30..=0x39 | 0x41..=0x5A => Some(((vk.0 as u8) as char).to_ascii_lowercase().to_string()),
                    0x70..=0x7B => Some(format!("f{}", vk.0 - 0x6F)),
                    0x20 => Some("space".to_string()),
                    _ => None,
                };
                let mut mods = Vec::new();
                for (k, name) in [(VK_CONTROL, "ctrl"), (VK_SHIFT, "shift"), (VK_MENU, "alt")] {
                    if key_down(k) {
                        mods.push(name);
                    }
                }
                if key_down(VK_LWIN) || key_down(VK_RWIN) {
                    mods.push("win");
                }
                let fkey = (0x70..=0x7B).contains(&vk.0);
                match key {
                    Some(k) if !mods.is_empty() || fkey => Some(if mods.is_empty() { k } else { format!("{}+{k}", mods.join("+")) }),
                    _ => None,
                }
            }
        };
        let Some(combo) = combo else { return };
        self.edit(|c| match i {
            0 => c.hotkey = combo.clone(),
            1 => c.todo_hotkey = combo.clone(),
            2 => c.mic_hotkey = combo.clone(),
            3 => c.picker_hotkey = combo.clone(),
            4 => c.term_hotkey = combo.clone(),
            _ => c.clip_hotkey = combo.clone(),
        });
        self.end_capture();
        let busy = self.register_keys();
        if !busy.is_empty() {
            self.notify(IslandView { icon: "\u{E7BA}".into(), color: 0xd29922, title: format!("{} занято", busy.join(", ")), sub: "другая программа уже держит это сочетание".into(), ..Default::default() }, 4.0, IslandAct::None);
        }
    }

    /// Клавиши инструментов: микрофон вкл/выкл или пипетка.
    fn tool_key(&mut self, mic: bool) {
        if mic {
            self.mic_muted = tools::mic_toggle().or(tools::mic_muted());
            let key = hotkey_label(&self.cfg().mic_hotkey);
            let v = match self.mic_muted {
                Some(true) => IslandView { icon: "\u{E720}".into(), color: 0xf85149, title: "Микрофон выключен".into(), sub: format!("{key} — включить"), ..Default::default() },
                Some(false) => IslandView { icon: "\u{E720}".into(), color: 0x3fb950, title: "Микрофон включён".into(), sub: format!("{key} — выключить"), ..Default::default() },
                None => IslandView { icon: "\u{E720}".into(), color: 0x8b949e, title: "Микрофона нет".into(), sub: "Windows не видит устройство записи".into(), ..Default::default() },
            };
            self.notify(v, 2.2, IslandAct::None);
            return;
        }
        let Some((hex, (r, g, b))) = tools::pick_color() else { return };
        copy_text(self.hwnd, &hex);
        self.colors.retain(|c| *c != hex);
        self.colors.insert(0, hex.clone());
        self.colors.truncate(8);
        let col = (r as u32) << 16 | (g as u32) << 8 | b as u32;
        self.notify(IslandView { icon: "\u{E790}".into(), color: col, title: format!("{hex} скопирован"), sub: format!("rgb({r}, {g}, {b})"), ..Default::default() }, 2.5, IslandAct::Mode(Mode::Dev));
    }

    /// Внешний адрес — по нажатию, одним запросом к api.ipify.org.
    fn public_ip_fetch(&mut self) {
        if self.public_ip.as_deref() == Some("…") {
            return;
        }
        self.public_ip = Some("…".into());
        let (bg, hwnd) = (self.bg.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let ip = http::Http::new()
                .and_then(|h| h.get("https://api.ipify.org", &[]).ok())
                .filter(|r| r.status == 200)
                .map(|r| String::from_utf8_lossy(&r.body).trim().to_string())
                .filter(|s| !s.is_empty() && s.len() < 64 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '.' || c == ':'));
            bg.events.lock().unwrap().push(bg::Ev::PublicIp(ip));
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), bg::WM_APP_BG, WPARAM(0), LPARAM(0));
            }
        });
    }

    /// «Проверить обновления»; если новая версия уже известна — скачать, проверить и перезапуститься.
    fn check_update(&mut self) {
        if self.updating {
            return;
        }
        let (bg, hwnd) = (self.bg.clone(), self.hwnd.0 as isize);
        let wake = move || unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), bg::WM_APP_BG, WPARAM(0), LPARAM(0));
        };
        let Some(ver) = self.update.clone() else {
            self.updating = true;
            std::thread::spawn(move || {
                let latest = http::Http::new().and_then(|h| bg::latest_version(&h));
                let ev = match latest {
                    Some(v) if bg::newer(&v, env!("CARGO_PKG_VERSION")) => bg::Ev::Update(v),
                    Some(_) => bg::Ev::Info("Последняя версия".into(), format!("CiNotch {} — новее нет", env!("CARGO_PKG_VERSION")), 0x3fb950),
                    None => bg::Ev::Info("Не получилось проверить".into(), "нет связи с GitHub".into(), 0xd29922),
                };
                bg.events.lock().unwrap().push(ev);
                wake();
            });
            return;
        };
        if !install::is_installed_copy() {
            open_url(&format!("https://github.com/{}/releases/latest", bg::REPO));
            return;
        }
        self.updating = true;
        self.notify(IslandView { icon: "\u{E896}".into(), color: 0x58a6ff, title: format!("Скачиваю CiNotch {ver}"), sub: "сверю контрольную сумму и перезапущусь".into(), ..Default::default() }, 4.0, IslandAct::None);
        std::thread::spawn(move || {
            let ev = match update::download(&ver).and_then(|b| update::swap(&install::installed_exe(), &b)) {
                Ok(()) => bg::Ev::Restart,
                Err(e) => bg::Ev::Info("Обновление не удалось".into(), e, 0xf85149),
            };
            bg.events.lock().unwrap().push(ev);
            wake();
        });
    }

    /// Уведомления других программ: при включении Windows может спросить разрешение.
    fn toggle_notes(&mut self) {
        if self.cfg().notes {
            self.edit(|c| c.notes = false);
            return;
        }
        match notes::request() {
            Ok(true) => self.edit(|c| c.notes = true),
            Ok(false) => self.notify(IslandView { icon: "\u{EA8F}".into(), color: 0xd29922, title: "Windows не дал доступ".into(), sub: "Параметры → Конфиденциальность → Уведомления".into(), ..Default::default() }, 5.0, IslandAct::None),
            Err(e) => self.notify(IslandView { icon: "\u{EA8F}".into(), color: 0xf85149, title: "Уведомления недоступны".into(), sub: e, ..Default::default() }, 5.0, IslandAct::None),
        }
    }

    /// Фоновые события: уведомления, встреча скоро, новая версия.
    fn on_bg(&mut self) {
        let evs = std::mem::take(&mut *self.bg.events.lock().unwrap());
        for e in evs {
            match e {
                bg::Ev::Note(n) => {
                    if !self.cfg().notes {
                        continue;
                    }
                    let title = match (n.app.is_empty(), n.title.is_empty()) {
                        (false, false) => format!("{} · {}", n.app, n.title),
                        (true, _) => n.title.clone(),
                        (false, true) => n.app.clone(),
                    };
                    self.notify(IslandView { icon: "\u{EA8F}".into(), color: 0x58a6ff, title, sub: n.body, ..Default::default() }, 5.0, IslandAct::None);
                }
                bg::Ev::Soon(m) => {
                    let mins = ((m.start - util::now()) as f32 / 60.0).ceil().max(1.0) as i64;
                    let when = util::clock(m.start, util::now(), self.tz);
                    let (sub, act) = match m.link {
                        Some(u) => (format!("{when} · щёлкните — подключиться"), IslandAct::Url(u)),
                        None => (when, IslandAct::None),
                    };
                    self.notify(IslandView { icon: "\u{E787}".into(), color: 0x58a6ff, title: format!("Через {mins} мин: {}", m.title), sub, ..Default::default() }, 12.0, act);
                }
                bg::Ev::Update(v) => {
                    self.updating = false;
                    self.update = Some(v.clone());
                    self.notify(IslandView { icon: "\u{E777}".into(), color: 0x3fb950, title: format!("Вышла CiNotch {v}"), sub: "щёлкните — обновить".into(), ..Default::default() }, 8.0, IslandAct::Settings(5));
                }
                bg::Ev::Info(title, sub, color) => {
                    self.updating = false;
                    self.notify(IslandView { icon: "\u{E946}".into(), color, title, sub, ..Default::default() }, 5.0, IslandAct::None);
                }
                bg::Ev::PublicIp(ip) => {
                    if ip.is_none() {
                        self.notify(IslandView { icon: "\u{E7BA}".into(), color: 0xd29922, title: "Не получилось узнать внешний IP".into(), sub: "нет связи".into(), ..Default::default() }, 2.5, IslandAct::None);
                    }
                    self.public_ip = ip;
                }
                bg::Ev::Restart => {
                    let _ = std::process::Command::new(install::installed_exe()).arg("--updated").spawn();
                    unsafe {
                        let _ = DestroyWindow(self.hwnd);
                    }
                    return;
                }
            }
        }
        if self.target > 0.5 {
            self.render();
        }
    }

    /// Посылки `--perm` и строки состояния: запрос разрешения, «не дождались», стоимость сессии.
    /// true — посылка наша (не событие сессии).
    fn on_perm(&mut self, payload: &[u8]) -> bool {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(payload) else { return false };
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match v["event"].as_str() {
            Some("PermAsk") => {
                let wait = v["wait"].as_u64().unwrap_or(30);
                self.perms.push((s("id"), s("project"), s("tool"), s("detail"), Instant::now() + Duration::from_secs(wait)));
                // Показать сессии с кнопками; раскрылась сама — Esc не перехватываем.
                if self.cfg().tab_on("claude") {
                    let opened = self.target > 0.5;
                    self.switch(Mode::Claude);
                    self.peek_auto = !opened;
                } else {
                    let (title, sub) = (format!("{} просит: {}", s("project"), s("tool")), s("detail"));
                    self.notify(IslandView { icon: "\u{E7BA}".into(), color: 0xd29922, title, sub, ..Default::default() }, wait as f32, IslandAct::None);
                }
                true
            }
            Some("PermGone") => {
                let id = s("id");
                self.perms.retain(|p| p.0 != id);
                true
            }
            Some("SessStat") => {
                let num = |k: &str| v[k].as_f64().map(|x| x as f32);
                self.stats.insert(s("session_id"), (num("cost"), num("ctx")));
                true
            }
            _ => false,
        }
    }

    /// Буфер обмена изменился: текст — в историю (кроме помеченного как секретный) и своим компьютерам.
    fn on_clipboard(&mut self) {
        let c = self.cfg();
        if !c.clipboard && !c.clip_sync {
            return;
        }
        self.clip_seq = unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        let (data, mut src) = match clip::read(self.hwnd) {
            clip::ClipRead::Got(d, s) => (d, s),
            clip::ClipRead::Skip => {
                self.clip_tries = 0;
                return;
            }
            clip::ClipRead::Busy => {
                // RDP и виртуалки отдают текст с задержкой — пробуем ещё до 8 раз через 250 мс.
                if self.clip_tries < 8 {
                    self.clip_tries += 1;
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_CLIP, 250, None);
                    }
                } else {
                    self.clip_tries = 0;
                }
                return;
            }
        };
        self.clip_tries = 0;
        let text = match &data {
            clip::ClipData::Text(t) => Some(t.clone()),
            _ => None,
        };
        let echo = self.clip_echo.take();
        let from_peer = echo.as_ref().is_some_and(|(t, _)| Some(t) == text.as_ref());
        if let Some((_, who)) = echo.filter(|_| from_peer) {
            src = who;
        }
        if c.clipboard {
            // Повтор того же — наверх; источник не теряем.
            if let Some(i) = self.clips.iter().position(|x| x.data == data) {
                let old = self.clips.remove(i);
                if src.is_empty() {
                    src = old.src;
                }
            }
            self.clips.insert(0, clip::Clip { data, at: util::now(), src });
            // Картинки тяжёлые: держим пять последних.
            let mut imgs = 0;
            self.clips.retain(|x| {
                if matches!(x.data, clip::ClipData::Image { .. }) {
                    imgs += 1;
                    imgs <= 5
                } else {
                    true
                }
            });
            self.clips.truncate(30);
        }
        // Своим компьютерам — только текст, скопированный здесь (не пришедший от них же).
        let Some(text) = text else { return };
        if let Some(net) = &self.clip_net {
            if !from_peer && !c.clip_peers.is_empty() && text.len() <= 256 * 1024 {
                let status = self.clip_status.clone();
                clipsync::send(net.key, c.clip_peers.clone(), text, move |ok, n| {
                    let t = util::clock(util::now(), util::now(), util::tz_offset());
                    *status.lock().unwrap() = Some(if ok == n { format!("общий буфер: отправлено ({ok}) · {t}") } else { format!("общий буфер: дошло {ok} из {n} — другой компьютер выключен или CiNotch там не запущен · {t}") });
                });
            }
        }
    }

    /// Общий буфер: включить приём по настройкам (или выключить).
    fn clip_net_apply(&mut self) {
        let c = self.cfg();
        let key = if c.clip_sync { clipsync::derive(&c.clip_code) } else { None };
        if self.clip_net.as_ref().map(|n| n.key) == key {
            return;
        }
        self.clip_net = None;
        let Some(key) = key else {
            *self.clip_status.lock().unwrap() = (c.clip_sync).then(|| "общий буфер: задайте код (не короче 6 знаков)".to_string());
            return;
        };
        match clipsync::start(key, self.hwnd.0 as isize) {
            Ok(n) => {
                self.clip_net = Some(n);
                *self.clip_status.lock().unwrap() = Some(format!("общий буфер включён · порт {}", clipsync::PORT));
            }
            Err(e) => *self.clip_status.lock().unwrap() = Some(format!("общий буфер: {e}")),
        }
    }

    /// Пришло с другого своего компьютера — кладём в буфер и коротко показываем.
    fn on_clip_net(&mut self) {
        let got: Vec<(String, String)> = match &self.clip_net {
            Some(n) => std::mem::take(&mut *n.inbox.lock().unwrap()),
            None => return,
        };
        let Some((from, text)) = got.into_iter().last() else { return };
        let who = if from.is_empty() { "другой компьютер".to_string() } else { from };
        self.clip_echo = Some((text.clone(), who.clone()));
        copy_text(self.hwnd, &text);
        let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        self.notify(IslandView { icon: "\u{E8C8}".into(), color: 0x58a6ff, title: format!("Буфер с {who}"), sub: line, ..Default::default() }, 2.2, IslandAct::None);
    }

    /// Мастер первого запуска: держим панель открытой на первом шаге.
    fn start_setup(&mut self) {
        self.setup = Some(0);
        self.settings = false;
        self.pinned = true;
        self.x = self.x.max(0.0);
        self.target = 1.0;
    }

    /// Текущий режим выключен в настройках — первая включённая вкладка.
    fn first_tab(&mut self) {
        let c = self.cfg();
        if !ui::mode_on(&c, self.mode) {
            if let Some(t) = ui::TABS.iter().find(|t| c.tab_on(t.1) && t.0 != Mode::Ask && t.0 != Mode::Term) {
                self.mode = t.0;
            } else if c.tab_on("ask") {
                self.mode = Mode::Ask;
            }
        }
    }

    /// Стрелка при раскрытой панели: ↑↓ — вкладки слева, ←→ — страницы внутри вкладки.
    fn arrow(&mut self, k: usize) {
        let fwd = k == 1 || k == 3;
        if let Some(step) = self.setup {
            if k < 2 {
                self.setup = Some(if fwd { (step + 1).min(2) } else { step.saturating_sub(1) });
            }
            return;
        }
        if self.settings && k < 2 {
            let n = ui::SECTIONS.len();
            self.set_tab = if fwd { (self.set_tab + 1) % n } else { (self.set_tab + n - 1) % n };
            return;
        }
        self.settings = false;
        if k < 2 {
            match self.mode {
                Mode::Ci => {
                    self.page = if fwd { (self.page + 1) % PAGES } else { (self.page + PAGES - 1) % PAGES };
                    return;
                }
                Mode::Pocket => {
                    let n = if self.cfg().clipboard { 4 } else { 3 };
                    self.pocket_tab = if fwd { (self.pocket_tab + 1) % n } else { (self.pocket_tab + n - 1) % n };
                    if self.pocket_tab == 2 {
                        self.refresh_apps();
                    }
                    return;
                }
                Mode::Pulse if self.health_detail.is_some() => {
                    self.health_detail = None;
                    return;
                }
                Mode::Dev => {
                    let on = self.cfg().tools_on();
                    let k = on.iter().position(|&i| i == self.dev_tab).unwrap_or(0);
                    let n = on.len();
                    self.dev_tab = on[if fwd { (k + 1) % n } else { (k + n - 1) % n }];
                    self.dev_scroll = 0;
                    self.dev_setup = false;
                    return;
                }
                _ => {}
            }
        }
        // Вкладки по кругу; «Спросить Claude» пропускаем — там поле забрало бы стрелки (для него Ctrl+Shift+C).
        let c = self.cfg();
        let tabs: Vec<Mode> = ui::TABS.iter().filter(|t| c.tab_on(t.1)).map(|t| t.0).filter(|m| *m != Mode::Ask && *m != Mode::Term).collect();
        if tabs.is_empty() {
            return;
        }
        let i = tabs.iter().position(|m| *m == self.mode).unwrap_or(0);
        let n = tabs.len();
        let next = tabs[if fwd { (i + 1) % n } else { (i + n - 1) % n }];
        self.switch(next);
    }

    /// Esc ловим глобально, только пока панель раскрыта не сама (не по событию CI).
    fn sync_esc(&mut self) {
        let want = self.target > 0.5 && !self.peek_auto && !self.hidden && (!self.pinned || self.setup.is_some());
        if want != self.esc_on {
            unsafe {
                if want {
                    self.esc_on = RegisterHotKey(Some(self.hwnd), HOTKEY_ESC, MOD_NOREPEAT, VK_ESCAPE.0 as u32).is_ok();
                } else {
                    let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ESC);
                    self.esc_on = false;
                }
            }
        }
        // Стрелки — тоже, но не пока печатают: тогда они двигают курсор в поле.
        let arrows = want && self.x > 0.5 && self.edit.is_none() && self.capture.is_none() && (!self.typing() || self.settings || self.setup.is_some()) && self.moving.is_none();
        if arrows != self.arrows_on {
            unsafe {
                for (k, vk) in ARROWS.iter().enumerate() {
                    if arrows {
                        let _ = RegisterHotKey(Some(self.hwnd), HOTKEY_ARROW + k as i32, HOT_KEY_MODIFIERS(0), vk.0 as u32);
                    } else {
                        let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ARROW + k as i32);
                    }
                }
            }
            self.arrows_on = arrows;
        }
    }

    fn send_ask(&mut self) {
        let text = self.ask.st.lock().unwrap().input.text();
        let model = self.cfg().ask_model;
        self.ask.send(text, &model);
    }

    /// Поле, в котором сейчас печатают: поле панели (задача, адрес) или вопрос к Claude.
    fn with_field<R>(&mut self, f: impl FnOnce(&mut LineEdit) -> R) -> Option<R> {
        if let Some((_, e)) = self.edit.as_mut() {
            return Some(f(e));
        }
        if self.mode == Mode::Ask && self.focus {
            let mut a = self.ask.st.lock().unwrap();
            return Some(f(&mut a.input));
        }
        if self.mode == Mode::Term && self.focus {
            let mut t = self.term.st.lock().unwrap();
            return Some(f(&mut t.input));
        }
        None
    }

    fn start_edit(&mut self, t: EditTarget) {
        if self.edit.as_ref().map(|(x, _)| *x) != Some(t) {
            let mut e = LineEdit::default();
            if t == EditTarget::NetFilter {
                e.set(&self.net_filter);
            }
            if t == EditTarget::ClipCode {
                e.set(&self.cfg().clip_code);
            }
            if t == EditTarget::ClipPeers {
                e.set(&self.cfg().clip_peers.join(", "));
            }
            self.edit = Some((t, e));
        }
        self.set_focusable(true);
        self.fg_open = unsafe { GetForegroundWindow() }.0 as isize;
    }

    fn end_edit(&mut self) {
        match self.edit.as_ref().map(|(t, e)| (*t, e.text())) {
            Some((EditTarget::NetFilter, t)) => self.net_filter = t.trim().to_string(),
            Some((EditTarget::ClipCode, t)) => {
                let t = t.trim().to_string();
                if !t.is_empty() && t != self.cfg().clip_code {
                    self.edit(|c| c.clip_code = t.clone());
                    self.edit = None;
                    self.clip_net_apply();
                }
            }
            Some((EditTarget::ClipPeers, t)) => {
                let list: Vec<String> = t.split([',', ';', ' ']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).take(8).collect();
                if list != self.cfg().clip_peers {
                    self.edit(|c| c.clip_peers = list.clone());
                }
            }
            _ => {}
        }
        self.edit = None;
        if !self.typing() && self.focus {
            self.set_focusable(false);
        }
    }

    /// Enter: отправить вопрос, добавить задачу или адрес.
    fn submit(&mut self) {
        match self.edit.as_ref().map(|(t, e)| (*t, e.text())) {
            Some((EditTarget::Task, t)) => {
                self.bag.add_task(&t);
                self.bag.save();
                if let Some((_, e)) = self.edit.as_mut() {
                    e.clear();
                }
            }
            Some((EditTarget::Health, t)) => match health::normalize(&t) {
                Some(url) => {
                    let name = health::name_of(&url);
                    self.edit(|c| {
                        if c.health.len() < health::MAX && !c.health.iter().any(|(_, u)| *u == url) {
                            c.health.push((name, url));
                        }
                    });
                    let list = self.cfg().health;
                    self.health.set_targets(&list);
                    self.end_edit();
                }
                None => self.notify(IslandView { icon: "\u{E7BA}".into(), color: 0xd29922, title: "Не похоже на адрес".into(), sub: "например: example.com или http://10.0.0.5:8080/health".into(), ..Default::default() }, 3.0, IslandAct::None),
            },
            Some((EditTarget::NetFilter, _)) => {
                self.dev_scroll = 0;
                self.end_edit();
            }
            Some((EditTarget::ClipCode | EditTarget::ClipPeers, _)) => self.end_edit(),
            None if self.mode == Mode::Ask => self.send_ask(),
            None if self.mode == Mode::Term => {
                let line = {
                    let mut s = self.term.st.lock().unwrap();
                    let t = s.input.text();
                    s.input.clear();
                    t
                };
                self.term.run(line);
            }
            None => {}
        }
    }

    fn copy_answer(&mut self) {
        let text = self.ask.st.lock().unwrap().last_answer();
        if !text.is_empty() {
            copy_text(self.hwnd, &text);
            self.ask.st.lock().unwrap().copied = Some(Instant::now());
        }
    }

    fn scroll_ask(&mut self, d: f32) {
        let max = self.ask_max;
        let mut a = self.ask.st.lock().unwrap();
        let base = if a.follow { max } else { a.scroll };
        a.scroll = (base + d).clamp(0.0, max);
        a.follow = a.scroll >= max - 1.0;
    }

    /// Символ с клавиатуры (WM_CHAR): буквы, Enter, Ctrl+A/C/X/V, Backspace.
    fn type_char(&mut self, ch: u16) {
        if let Some(sel) = self.clip_pick.filter(|_| self.mode == Mode::Pocket && self.edit.is_none()) {
            match ch {
                0x0D => self.clip_paste(sel),
                0x31..=0x39 => self.clip_paste((ch - 0x31) as usize),
                _ => {}
            }
            return;
        }
        match ch {
            0x0D => {
                let multi = self.edit.is_none() && self.mode == Mode::Ask;
                if multi && key_down(VK_SHIFT) {
                    self.with_field(|e| e.insert("\n"));
                } else {
                    self.submit();
                }
            }
            0x01 => {
                self.with_field(|e| e.select_all());
            }
            0x09 if self.edit.is_none() && self.mode == Mode::Term => self.term_complete(),
            0x0C if self.edit.is_none() && self.mode == Mode::Term => self.term.clear(),
            0x03 => match self.with_field(|e| e.selected()).flatten() {
                Some(t) => copy_text(self.hwnd, &t),
                None if self.edit.is_none() && self.mode == Mode::Ask => self.copy_answer(),
                None if self.edit.is_none() && self.mode == Mode::Term => self.term.stop(),
                None => {}
            },
            0x18 => {
                if let Some(Some(t)) = self.with_field(|e| e.cut()) {
                    copy_text(self.hwnd, &t);
                }
            }
            0x16 => {
                if let Some(t) = paste_text(self.hwnd) {
                    self.with_field(|e| e.insert(&t));
                }
            }
            0x08 => {
                self.with_field(|e| e.backspace(false));
            }
            0x7F => {
                self.with_field(|e| e.backspace(true));
            }
            c if c < 0x20 => {}
            c if (0xD800..0xDC00).contains(&c) => self.high = Some(c),
            c => {
                let s = match self.high.take() {
                    Some(h) if (0xDC00..0xE000).contains(&c) => String::from_utf16_lossy(&[h, c]),
                    _ => String::from_utf16_lossy(&[c]),
                };
                self.with_field(|e| e.insert(&s));
            }
        }
    }

    /// Клавиши (WM_KEYDOWN): стрелки, Home/End, Delete — с Shift выделяют, с Ctrl — по словам.
    fn key(&mut self, vk: u16) -> bool {
        let (ctrl, shift) = (key_down(VK_CONTROL), key_down(VK_SHIFT));
        let vk = VIRTUAL_KEY(vk);
        // Выбор в истории буфера.
        if let Some(sel) = self.clip_pick.filter(|_| self.mode == Mode::Pocket && self.edit.is_none()) {
            let n = self.clips.len();
            match vk {
                VK_UP => self.clip_pick = Some(sel.saturating_sub(1)),
                VK_DOWN => self.clip_pick = Some((sel + 1).min(n.saturating_sub(1))),
                VK_HOME => self.clip_pick = Some(0),
                VK_END => self.clip_pick = Some(n.saturating_sub(1)),
                VK_DELETE => {
                    if sel < n {
                        self.clips.remove(sel);
                    }
                    self.clip_pick = Some(sel.min(self.clips.len().saturating_sub(1)));
                }
                VK_ESCAPE => self.collapse(),
                _ => return false,
            }
            return true;
        }
        // Терминал: ↑/↓ — прошлые команды, PgUp/PgDn — вывод.
        if self.edit.is_none() && self.mode == Mode::Term {
            match vk {
                VK_UP | VK_DOWN => {
                    self.term.history_step(vk == VK_UP);
                    return true;
                }
                VK_PRIOR | VK_NEXT => {
                    self.term_scroll(if vk == VK_PRIOR { 10 } else { -10 });
                    return true;
                }
                _ => {}
            }
        }
        // В однострочном вопросе ↑/↓ листают разговор.
        if matches!(vk, VK_UP | VK_DOWN) && self.edit.is_none() && self.mode == Mode::Ask && !self.ask.st.lock().unwrap().input.chars.contains(&'\n') {
            self.scroll_ask(if vk == VK_UP { -40.0 } else { 40.0 });
            return true;
        }
        let m = match vk {
            VK_LEFT => Some(Move::Left),
            VK_RIGHT => Some(Move::Right),
            VK_HOME => Some(Move::Home),
            VK_END => Some(Move::End),
            VK_UP => Some(Move::Up),
            VK_DOWN => Some(Move::Down),
            _ => None,
        };
        if let Some(m) = m {
            return self.with_field(|e| e.go(m, shift, ctrl)).is_some();
        }
        match vk {
            VK_DELETE => self.with_field(|e| e.delete(ctrl)).is_some(),
            VK_PRIOR | VK_NEXT if self.mode == Mode::Ask => {
                self.scroll_ask(if vk == VK_PRIOR { -160.0 } else { 160.0 });
                true
            }
            VK_ESCAPE => {
                self.escape();
                true
            }
            _ => false,
        }
    }

    /// Esc: сначала закрыть поле ввода или список чатов, потом панель.
    fn escape(&mut self) {
        if self.capture.is_some() {
            self.end_capture();
            return;
        }
        if self.setup.is_some() {
            return;
        }
        if self.edit.is_some() {
            self.end_edit();
            return;
        }
        if self.mode == Mode::Pulse && self.health_detail.is_some() {
            self.health_detail = None;
            return;
        }
        {
            let mut a = self.ask.st.lock().unwrap();
            if self.mode == Mode::Ask && a.list {
                a.list = false;
                return;
            }
        }
        self.collapse();
    }

    /// Щелчок в поле ввода: курсор в эту букву (с Shift — выделить), двойной — слово.
    fn field_click(&mut self, p: (f32, f32), double: bool) -> bool {
        let Some((r, dy)) = self.field_geo else { return false };
        if !r.grow(6.0).contains(Some(p)) {
            return false;
        }
        let text = self.with_field(|e| e.text()).unwrap_or_default();
        let i = self.g.field_hit(&text, r.w, p.0 - r.x, p.1 - r.y + dy);
        let shift = key_down(VK_SHIFT);
        self.with_field(|e| if double { e.select_word(i) } else { e.place(i, shift) });
        true
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;
        if !self.perms.is_empty() {
            self.perms.retain(|p| p.4 > now);
        }
        if self.mode == Mode::Dev && self.target > 0.5 {
            // Счётчики на вкладках нужны всегда, пока «Инструменты» открыты; выключенный раздел не опрашиваем.
            let on = self.cfg().tools_on();
            let has = |k: &str| on.iter().any(|&i| conf::ALL_TOOLS[i] == k);
            if has("ports") && self.ports_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)) {
                self.ports = tools::ports();
                self.ports_at = Some(now);
            }
            if has("conns") && self.conns_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)) {
                self.conns = net::connections();
                self.conns_at = Some(now);
            }
        }
        // Адаптеры — раз в 10 с: нужны «Сети», плитке VPN и острову о включении VPN.
        if self.adapters_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            self.adapters = net::adapters();
            self.adapters_at = Some(now);
            self.vpn_check();
        }
        self.av_check();
        // Если уведомление о буфере не пришло (бывает с RDP и виртуалками) — сверяем номер раз в секунду.
        if self.clip_seq_at.elapsed() >= Duration::from_secs(1) {
            self.clip_seq_at = now;
            let seq = unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
            if seq != self.clip_seq && self.clip_tries == 0 {
                self.on_clipboard();
                self.clip_seq = seq;
            }
        }

        if let Some(t) = self.hover_since {
            if self.inside && now - t >= Duration::from_millis(140) {
                self.target = 1.0;
                self.hover_since = None;
            }
        }
        if let Some(t) = self.leave_at {
            if now - t >= Duration::from_millis(350) {
                self.leave_at = None;
                if !self.inside && self.peek_until.is_none() && !self.typing() && self.mode != Mode::Drop {
                    self.collapse();
                }
            }
        }
        if let Some(t) = self.peek_until {
            if now >= t {
                self.peek_until = None;
                if !self.inside {
                    self.collapse();
                }
            }
        }

        let k = 240.0f32;
        let c = 2.0 * k.sqrt() * 0.78;
        let steps = 4;
        let h = dt / steps as f32;
        for _ in 0..steps {
            let a = k * (self.target - self.x) - c * self.vel;
            self.vel += a * h;
            self.x += self.vel * h;
        }
        if (self.target - self.x).abs() < 0.002 && self.vel.abs() < 0.02 {
            self.x = self.target;
            self.vel = 0.0;
        }
        if self.x == 0.0 && self.target == 0.0 {
            self.mode = Mode::Ci;
            self.first_tab();
            self.pocket = None;
            self.pocket_until = None;
        }
        // «Кармашек» тянется за курсором: вбок пружиной, вниз — мягким доездом.
        {
            let (k, c) = (170.0f32, 2.0 * 170.0f32.sqrt() * 0.72);
            for _ in 0..steps {
                let a = k * (self.pull_target - self.pull) - c * self.pull_vel;
                self.pull_vel += a * h;
                self.pull += self.pull_vel * h;
            }
            if (self.pull_target - self.pull).abs() < 0.2 && self.pull_vel.abs() < 0.5 {
                self.pull = self.pull_target;
                self.pull_vel = 0.0;
            }
            self.reach += (self.reach_target - self.reach) * (1.0 - (-dt * 12.0).exp());
            if (self.reach_target - self.reach).abs() < 0.2 {
                self.reach = self.reach_target;
            }
        }
        if let Some(t) = self.pocket_until {
            if now >= t {
                self.pocket_until = None;
                self.collapse();
            }
        }
        // Прокрутка ответа Claude плавно догоняет колесо и «низ», пока текст дописывается.
        let tgt = {
            let a = self.ask.st.lock().unwrap();
            if a.follow { self.ask_max } else { a.scroll.min(self.ask_max) }
        };
        self.ask_tgt = tgt;
        self.ask_scroll += (tgt - self.ask_scroll) * (1.0 - (-dt * 14.0).exp());
        if (tgt - self.ask_scroll).abs() < 0.3 {
            self.ask_scroll = tgt;
        }
        self.sys.want_gpu.store(self.target > 0.5 && self.mode == Mode::Sys, Ordering::Relaxed);
        self.sys.want_claude.store(self.cfg().claude, Ordering::Relaxed);
        {
            let c = self.cfg();
            let mut want = 0;
            for (k, bit) in [("disk", sys::WANT_DISKS), ("cores", sys::WANT_CORES), ("procs", sys::WANT_PROCS)] {
                if c.sys_on(k) {
                    want |= bit;
                }
            }
            if c.av_alerts || c.sys_on("av") {
                want |= sys::WANT_AV;
            }
            self.sys.want.store(want, Ordering::Relaxed);
        }

        if self.focus && self.target > 0.5 && !self.pinned {
            let fg = unsafe { GetForegroundWindow() }.0 as isize;
            if fg != self.hwnd.0 as isize && fg != self.fg_open {
                if self.typing() {
                    self.collapse();
                } else {
                    self.end_edit();
                }
            }
        }
        // «Остров»: пружина с лёгким перелётом, как у живого острова; истёк — убираем.
        if let Some((_, until, _)) = &self.island {
            if now >= *until {
                self.island = None;
            }
        }
        {
            let tgt = if self.island.is_some() && self.target < 0.5 && self.moving.is_none() { 1.0 } else { 0.0 };
            self.isl_tgt = tgt;
            let (k, c) = (300.0f32, 2.0 * 300.0f32.sqrt() * 0.62);
            for _ in 0..steps {
                let a = k * (tgt - self.isl) - c * self.isl_vel;
                self.isl_vel += a * h;
                self.isl += self.isl_vel * h;
            }
            if (tgt - self.isl).abs() < 0.002 && self.isl_vel.abs() < 0.02 {
                self.isl = tgt;
                self.isl_vel = 0.0;
            }
        }
        if let Some(end) = self.timer {
            if util::now() >= end {
                self.timer = None;
                unsafe {
                    let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONASTERISK);
                }
                self.notify(IslandView { icon: "\u{E916}".into(), color: 0xd29922, title: "Время вышло".into(), sub: "таймер".into(), ..Default::default() }, 10.0, IslandAct::None);
            }
        }
        if now - self.idle_at > Duration::from_secs(5) {
            self.idle_at = now;
            self.ask.idle_check();
        }
        if now - self.fs_check > Duration::from_secs(2) {
            self.fs_check = now;
            self.check_fullscreen();
        }
        self.render();
        self.schedule();
    }

    /// Полноэкранная игра, видео или презентация на нашем экране — прячемся; и снова поверх остальных.
    /// SHQueryUserNotificationState «занято» врёт при обычном развёрнутом окне, поэтому смотрим сами.
    fn fullscreen_app(&self) -> bool {
        unsafe {
            if let Ok(s) = SHQueryUserNotificationState() {
                if s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE {
                    return true;
                }
            }
            let h = GetForegroundWindow();
            if h.is_invalid() || h == self.hwnd || IsZoomed(h).as_bool() {
                return false;
            }
            // Окна «поверх всех» (выделение области скриншота, оверлеи) и программы скриншотов не считаем.
            if GetWindowLongPtrW(h, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize != 0 || CAPTURE_TOOLS.contains(&window_exe(h).as_str()) {
                return false;
            }
            let mut buf = [0u16; 64];
            let n = GetClassNameW(h, &mut buf) as usize;
            let class = String::from_utf16_lossy(&buf[..n]);
            if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                return false;
            }
            let mut r = RECT::default();
            if GetWindowRect(h, &mut r).is_err() {
                return false;
            }
            let m = self.mon.rect;
            r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
        }
    }

    fn check_fullscreen(&mut self) {
        // Прячемся, только если полноэкранное окно держится две проверки подряд (2–4 с): мелькание не в счёт.
        self.fs_hits = if self.cfg().hide_fullscreen && self.fullscreen_app() { self.fs_hits + 1 } else { 0 };
        let busy = self.fs_hits >= 2;
        unsafe {
            if busy != self.hidden {
                self.hidden = busy;
                let _ = ShowWindow(self.hwnd, if busy { SW_HIDE } else { SW_SHOWNOACTIVATE });
                if !busy {
                    self.render();
                }
            }
            if !self.hidden {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Expand => {
                self.target = 1.0;
                self.hover_since = None;
            }
            Act::Url(u) => open_url(&u),
            Act::Page(i) => self.page = i,
            Act::Settings => {
                self.end_capture();
                self.settings = !self.settings;
            }
            Act::Autostart => {
                let on = !self.cfg().autostart;
                self.edit(|c| c.autostart = on);
                conf::set_autostart(on);
            }
            Act::Peek => self.edit(|c| c.peek = !c.peek),
            Act::HideFs => self.edit(|c| c.hide_fullscreen = !c.hide_fullscreen),
            Act::Glow => self.edit(|c| c.glow = !c.glow),
            Act::Monitor => {
                let n = self.monitors.max(1) as u32;
                self.edit(|c| c.monitor = (c.monitor + 1) % n);
                self.place();
            }
            Act::Poll => {
                self.edit(|c| {
                    let i = POLLS.iter().position(|p| *p == c.poll_seconds).map(|i| (i + 1) % POLLS.len()).unwrap_or(1);
                    c.poll_seconds = POLLS[i];
                });
                self.refresh();
            }
            Act::Org => {
                let orgs = self.sh.snap.lock().unwrap().orgs.clone();
                if orgs.len() > 1 {
                    self.edit(|c| {
                        let i = orgs.iter().position(|o| o.eq_ignore_ascii_case(&c.org)).map(|i| (i + 1) % orgs.len()).unwrap_or(0);
                        c.org = orgs[i].clone();
                        c.repos.clear();
                    });
                    self.refresh();
                }
            }
            Act::Repo(name) => {
                let tracked = self.sh.snap.lock().unwrap().tracked.clone();
                self.edit(|c| {
                    if c.repos.is_empty() {
                        c.repos = tracked;
                    }
                    if let Some(i) = c.repos.iter().position(|r| *r == name) {
                        c.repos.remove(i);
                    } else {
                        c.repos.push(name);
                    }
                });
                self.refresh();
            }
            Act::Refresh => self.refresh(),
            Act::Quit => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Act::Info(_) | Act::Seek(_) | Act::Vol(_) => {}
            Act::Repeat => {
                let _ = self.media_tx.send(media::Cmd::Repeat);
            }
            Act::Shuffle => {
                let _ = self.media_tx.send(media::Cmd::Shuffle);
            }
            Act::Ear(mode) if !ui::mode_on(&self.cfg(), mode) => {
                self.target = 1.0;
                self.first_tab();
            }
            Act::Ear(mode) => {
                if self.target > 0.5 && self.mode == mode && !self.settings {
                    self.target = 0.0;
                } else {
                    if self.typing() {
                        self.set_focusable(false);
                    }
                    self.mode = mode;
                    self.settings = false;
                    self.target = 1.0;
                    self.hover_since = None;
                    self.peek_until = None;
                }
            }
            Act::Toggle => {
                let _ = self.media_tx.send(media::Cmd::Toggle);
            }
            Act::Next => {
                let _ = self.media_tx.send(media::Cmd::Next);
            }
            Act::Prev => {
                let _ = self.media_tx.send(media::Cmd::Prev);
            }
            Act::LeftMode => self.edit(|c| {
                let i = LEFTS.iter().position(|(k, _)| *k == c.left).map(|i| (i + 1) % LEFTS.len()).unwrap_or(0);
                c.left = LEFTS[i].0.to_string();
            }),
            Act::Ask | Act::AskFocus => self.open_ask(),
            Act::TermFocus => self.open_term(),
            Act::TermStop => self.term.stop(),
            Act::TermClear => self.term.clear(),
            Act::TermPick(i) => {
                if let Some((s, _)) = self.term_sugg.2.get(i).cloned() {
                    let mut st = self.term.st.lock().unwrap();
                    st.input.set(&s);
                    st.hist_pos = None;
                }
                self.open_term();
            }
            Act::AskSend => self.send_ask(),
            Act::AskStop => self.ask.stop(),
            Act::AskReset => self.ask.reset(),
            Act::AskCopy => self.copy_answer(),
            Act::Tab(mode) => self.switch(mode),
            Act::AskList => {
                let mut a = self.ask.st.lock().unwrap();
                a.list = !a.list;
            }
            Act::AskOpen(id) => {
                self.ask.open(id);
                self.ask_scroll = 0.0;
            }
            Act::AskDelete(id) => self.ask.delete(id),
            Act::AskFill(t) => {
                self.open_ask();
                self.ask.st.lock().unwrap().input.set(&t);
            }
            Act::PocketTab(i) => {
                self.pocket_tab = i;
                self.end_edit();
                if i == 2 {
                    self.refresh_apps();
                }
            }
            Act::TaskToggle(i) => {
                self.bag.toggle_task(i);
                self.bag.save();
            }
            Act::TaskDelete(i) => {
                if i < self.bag.tasks.len() {
                    self.bag.tasks.remove(i);
                    self.bag.save();
                }
            }
            Act::Edit(t) => self.start_edit(t),
            Act::HealthDelete(i) => {
                self.edit(|c| {
                    if i < c.health.len() {
                        c.health.remove(i);
                    }
                });
                let list = self.cfg().health;
                self.health.set_targets(&list);
            }
            Act::HealthOpen(i) => {
                if let Some((_, u)) = self.cfg().health.get(i) {
                    open_url(&health::origin(u));
                }
            }
            Act::HealthDetail(d) => self.health_detail = d,
            Act::ShelfOpen(i) => {
                if let Some(it) = self.bag.shelf.get(i).cloned() {
                    match it.kind {
                        pocket::Kind::File => unsafe {
                            ShellExecuteW(None, w!("open"), &HSTRING::from(it.value.as_str()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
                        },
                        pocket::Kind::Link => open_url(&it.value),
                        pocket::Kind::Text => {
                            copy_text(self.hwnd, &it.value);
                            self.notify(IslandView { icon: "\u{E8C8}".into(), color: 0x3fb950, title: "Скопировано".into(), sub: it.title(), ..Default::default() }, 1.6, IslandAct::None);
                        }
                    }
                }
            }
            Act::ShelfDelete(i) => {
                if i < self.bag.shelf.len() {
                    self.bag.shelf.remove(i);
                    self.bag.save();
                }
            }
            Act::AppToggle(i) => {
                if let Some(a) = self.apps_list.get_mut(i) {
                    a.1 = !a.1;
                }
            }
            Act::AppsLaunch => {
                let list: Vec<apps::AppEntry> = self.apps_list.iter().filter(|(_, on)| *on).map(|(a, _)| a.clone()).collect();
                let n = list.len();
                apps::launch_wave(list);
                self.notify(IslandView { icon: "\u{E7F4}".into(), color: 0x3fb950, title: format!("Открываю {n} {}", util::plural(n as i64, "программу", "программы", "программ")), sub: "прошлая сессия".into(), ..Default::default() }, 3.0, IslandAct::None);
                self.collapse();
            }
            Act::Session(i) => {
                if let Some(sess) = self.sessions.get(i).cloned() {
                    if hooks::focus(&sess) {
                        self.collapse();
                    }
                }
            }
            Act::Hooks => {
                if !self.hooks_ok {
                    let exe = if install::installed_exe().exists() { install::installed_exe() } else { std::env::current_exe().unwrap_or_default() };
                    match hooks::install_at(&hooks::settings_path(), &exe) {
                        Ok(()) => {
                            self.hooks_ok = true;
                            self.notify(IslandView { icon: "\u{E73E}".into(), color: 0x3fb950, title: "Claude Code подключён".into(), sub: "новые сессии появятся во вкладке «Сессии»".into(), ..Default::default() }, 4.0, IslandAct::None);
                        }
                        Err(e) => self.notify(IslandView { icon: "\u{E711}".into(), color: 0xf85149, title: "Не получилось подключить".into(), sub: e, ..Default::default() }, 5.0, IslandAct::None),
                    }
                }
            }
            Act::Island => self.edit(|c| c.island = !c.island),
            Act::Privacy => self.edit(|c| c.privacy = !c.privacy),
            Act::Anchor => {
                self.edit(|c| {
                    let docks = ui::DOCKS;
                    let i = docks.iter().position(|(k, _)| *k == c.anchor).map(|i| (i + 1) % docks.len()).unwrap_or(0);
                    c.anchor = docks[i].0.into()
                });
                let (x, y, _, _) = self.win;
                self.slide = Some((x, y, Instant::now()));
            }
            Act::IslandClick => {
                let act = self.island.take().map(|i| i.2).unwrap_or(IslandAct::None);
                match act {
                    IslandAct::Mode(m) => self.switch(m),
                    IslandAct::Session(id) => {
                        if let Some(sess) = self.sessions.iter().find(|x| x.id == id).cloned() {
                            hooks::focus(&sess);
                        }
                    }
                    IslandAct::Pocket(tab) => {
                        self.switch(Mode::Pocket);
                        self.pocket_tab = tab;
                        if tab == 2 {
                            self.refresh_apps();
                        }
                    }
                    IslandAct::None => self.target = 1.0,
                    IslandAct::Url(u) => open_url(&u),
                    IslandAct::Settings(i) => {
                        self.switch(self.mode);
                        self.settings = true;
                        self.set_tab = i;
                    }
                }
            }
            Act::Model(m) => self.edit(|c| c.ask_model = m),
            Act::SetTab(i) => {
                self.end_capture();
                self.set_tab = i;
            }
            Act::TabToggle(key) => {
                let was_ci = self.cfg().github();
                self.edit(|c| {
                    if c.tab_on(&key) {
                        // Последнюю вкладку не выключаем: чёлке нужно что-то показывать.
                        if c.tabs.len() > 1 {
                            c.tabs.retain(|t| *t != key);
                        }
                    } else {
                        c.tabs.push(key.clone());
                        c.tabs.sort_by_key(|t| conf::ALL_TABS.iter().position(|a| a == t));
                    }
                });
                if !was_ci && self.cfg().github() {
                    self.refresh();
                }
                if self.setup.is_none() {
                    self.first_tab();
                }
            }
            Act::Lang => self.edit(|c| c.lang = if c.en() { "ru".into() } else { "en".into() }),
            Act::HotkeyEdit(i) => {
                if self.capture == Some(i) {
                    self.end_capture();
                } else {
                    self.begin_capture(i);
                }
            }
            Act::Updates => self.edit(|c| c.updates = !c.updates),
            Act::Clipboard => {
                self.edit(|c| c.clipboard = !c.clipboard);
                if !self.cfg().clipboard {
                    self.clips.clear();
                    if self.pocket_tab == 3 {
                        self.pocket_tab = 0;
                    }
                }
            }
            Act::KeepAwake => {
                self.edit(|c| c.keep_awake = !c.keep_awake);
                tools::keep_awake(self.cfg().keep_awake);
            }
            Act::ModelCycle => self.edit(|c| {
                let i = ui::MODELS.iter().position(|(k, _)| *k == c.ask_model).map(|i| (i + 1) % ui::MODELS.len()).unwrap_or(0);
                c.ask_model = ui::MODELS[i].0.to_string();
            }),
            Act::PermToggle => {
                let path = hooks::settings_path();
                let res = if self.perm_ok {
                    hooks::perm_uninstall_at(&path)
                } else {
                    let exe = if install::installed_exe().exists() { install::installed_exe() } else { std::env::current_exe().unwrap_or_default() };
                    hooks::perm_install_at(&path, &exe, self.cfg().perm_wait)
                };
                self.perm_ok = hooks::perm_installed_at(&path);
                let v = match res {
                    Ok(()) if self.perm_ok => IslandView { icon: "\u{E73E}".into(), color: 0x3fb950, title: "Разрешения — в чёлке".into(), sub: "для новых сессий Claude Code".into(), ..Default::default() },
                    Ok(()) => IslandView { icon: "\u{E73E}".into(), color: 0x8b949e, title: "Разрешения — снова в терминале".into(), sub: "хук разрешений снят".into(), ..Default::default() },
                    Err(e) => IslandView { icon: "\u{E711}".into(), color: 0xf85149, title: "Не получилось".into(), sub: e, ..Default::default() },
                };
                self.notify(v, 4.0, IslandAct::None);
            }
            Act::PermAnswer(id, allow) => {
                let dir = hooks::perm_dir();
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join(&id), if allow { "allow" } else { "deny" });
                self.perms.retain(|p| p.0 != id);
                if self.perms.is_empty() && self.peek_auto {
                    self.collapse();
                }
            }
            Act::PermWait => {
                self.edit(|c| {
                    let steps = [0u32, 15, 30, 60, 120];
                    let i = steps.iter().position(|s| *s == c.perm_wait).map(|i| (i + 1) % steps.len()).unwrap_or(2);
                    c.perm_wait = steps[i];
                });
                // Хук стоит — обновить, сколько Claude Code его ждёт.
                if self.perm_ok {
                    let exe = if install::installed_exe().exists() { install::installed_exe() } else { std::env::current_exe().unwrap_or_default() };
                    let _ = hooks::perm_install_at(&hooks::settings_path(), &exe, self.cfg().perm_wait);
                }
            }
            Act::CheckUpdate => self.check_update(),
            Act::TileRun(i) => *self.bg.run_now.lock().unwrap() = Some(i),
            Act::Notes => self.toggle_notes(),
            Act::RerunSetup => self.start_setup(),
            Act::OpenConfig => unsafe {
                let arg = format!("/select,\"{}\"", conf::path().display());
                ShellExecuteW(None, w!("open"), w!("explorer.exe"), &HSTRING::from(arg), PCWSTR::null(), SW_SHOWNORMAL);
            },
            Act::Setup(n) => self.setup = Some(n.min(2)),
            Act::SetupPick(p) => {
                self.edit(|c| {
                    c.claude = p == 0;
                    if p == 0 {
                        c.tabs = conf::ALL_TABS.iter().map(|s| s.to_string()).collect();
                    } else {
                        c.tabs = ["pocket", "sys", "media", "dev"].iter().map(|s| s.to_string()).collect();
                        if c.right == "claude" {
                            c.right = "time".into();
                        }
                    }
                });
                if p == 0 {
                    self.refresh();
                }
                self.setup = Some(1);
            }
            Act::SetupDock(k) => {
                self.edit(|c| c.anchor = k);
                let (x, y, _, _) = self.win;
                self.slide = Some((x, y, Instant::now()));
            }
            Act::SetupLang(en) => self.edit(|c| c.lang = if en { "en".into() } else { "ru".into() }),
            Act::DevTab(i) => {
                if let Some(&k) = self.cfg().tools_on().get(i) {
                    self.dev_tab = k;
                }
                self.dev_setup = false;
                self.dev_scroll = 0;
                self.ports_at = None;
                self.conns_at = None;
            }
            Act::DevSetup => self.dev_setup = !self.dev_setup,
            Act::SysSetup => {
                self.sys_setup = !self.sys_setup;
                self.sys_scroll = 0;
            }
            Act::SysTile(i) => {
                let k = conf::ALL_SYS[i].to_string();
                self.edit(|c| {
                    if let Some(p) = c.sys_tiles.iter().position(|t| *t == k) {
                        c.sys_tiles.remove(p);
                    } else {
                        c.sys_tiles.push(k.clone());
                        c.sys_tiles.sort_by_key(|t| conf::ALL_SYS.iter().position(|a| a == t));
                    }
                });
            }
            Act::AvAlerts => self.edit(|c| c.av_alerts = !c.av_alerts),
            Act::VpnAlerts => self.edit(|c| c.vpn_alerts = !c.vpn_alerts),
            Act::Defender => open_url(DEFENDER_URL),
            Act::ClaudeToggle => {
                self.edit(|c| c.claude = !c.claude);
                self.register_keys();
                if !self.cfg().claude {
                    self.sessions.clear();
                    self.perms.clear();
                }
                if !ui::mode_on(&self.cfg(), self.mode) {
                    self.first_tab();
                }
            }
            Act::ToolToggle(i) => self.edit(|c| {
                let k = conf::ALL_TOOLS[i].to_string();
                if c.tools.contains(&k) {
                    if c.tools.len() > 1 {
                        c.tools.retain(|t| *t != k);
                    }
                } else {
                    c.tools.push(k);
                    c.tools.sort_by_key(|t| conf::ALL_TOOLS.iter().position(|x| x == t));
                }
            }),
            Act::Routine => {
                self.edit(|c| c.show_routine = !c.show_routine);
                self.dev_scroll = 0;
            }
            Act::FilterClear => {
                self.net_filter.clear();
                self.dev_scroll = 0;
                if matches!(self.edit, Some((EditTarget::NetFilter, _))) {
                    self.end_edit();
                    self.net_filter.clear();
                }
            }
            Act::Copy(t) => {
                copy_text(self.hwnd, &t);
                self.notify(IslandView { icon: "\u{E8C8}".into(), color: 0x3fb950, title: "Скопировано".into(), sub: t, ..Default::default() }, 1.6, IslandAct::None);
            }
            Act::PortLan(port) => {
                if let Some(ip) = net::lan_ip(&self.adapters) {
                    let url = format!("http://{ip}:{port}/");
                    copy_text(self.hwnd, &url);
                    self.notify(IslandView { icon: "\u{E8EA}".into(), color: 0x3fb950, title: "Ссылка скопирована".into(), sub: format!("{url} · откройте на телефоне в той же Wi-Fi"), ..Default::default() }, 3.0, IslandAct::None);
                }
            }
            Act::PublicIp => self.public_ip_fetch(),
            Act::PortOpen(p) => open_url(&format!("http://localhost:{p}/")),
            Act::PortStop(i) => {
                if let Some(p) = self.ports.get(i).cloned() {
                    if self.port_confirm.is_some_and(|(q, t)| q == p.port && t.elapsed() < Duration::from_secs(4)) {
                        self.port_confirm = None;
                        let ok = tools::stop(&p);
                        self.ports_at = None;
                        let v = if ok {
                            IslandView { icon: "\u{E71A}".into(), color: 0x3fb950, title: format!(":{} остановлен", p.port), sub: p.name.clone(), ..Default::default() }
                        } else {
                            IslandView { icon: "\u{E7BA}".into(), color: 0xd29922, title: format!(":{} не остановить", p.port), sub: "нет прав или программа уже закрылась".into(), ..Default::default() }
                        };
                        self.notify(v, 3.0, IslandAct::None);
                    } else {
                        self.port_confirm = Some((p.port, Instant::now()));
                    }
                }
            }
            Act::ColorCopy(i) => {
                if let Some(hex) = self.colors.get(i).cloned() {
                    copy_text(self.hwnd, &hex);
                    self.notify(IslandView { icon: "\u{E8C8}".into(), color: u32::from_str_radix(&hex[1..], 16).unwrap_or(0x3fb950), title: format!("{hex} скопирован"), ..Default::default() }, 1.6, IslandAct::None);
                }
            }
            Act::MicToggle => self.tool_key(true),
            Act::ClipCopy(i) if self.clip_pick.is_some() => self.clip_paste(i),
            Act::ClipCopy(i) => {
                if let Some(c) = self.clips.get(i).cloned() {
                    clip::write(self.hwnd, &c.data);
                    self.notify(IslandView { icon: "\u{E8C8}".into(), color: 0x3fb950, title: "Скопировано".into(), sub: c.line(), ..Default::default() }, 1.6, IslandAct::None);
                }
            }
            Act::ClipDelete(i) => {
                if i < self.clips.len() {
                    self.clips.remove(i);
                }
            }
            Act::ClipClear => self.clips.clear(),
            Act::ClipSetup => {
                self.clip_setup = !self.clip_setup;
                self.end_edit();
            }
            Act::ClipSync => {
                if self.cfg().clip_code.trim().is_empty() {
                    let code = clipsync::new_code();
                    self.edit(|c| c.clip_code = code.clone());
                }
                self.edit(|c| c.clip_sync = !c.clip_sync);
                self.clip_net_apply();
            }
            Act::ClipNewCode => {
                let code = clipsync::new_code();
                self.edit(|c| c.clip_code = code.clone());
                self.clip_net_apply();
            }
            Act::SetupDone => {
                self.edit(|c| c.setup_done = true);
                self.setup = None;
                self.pinned = false;
                self.first_tab();
                self.switch(self.mode);
            }
            Act::RightMode => self.edit(|c| {
                let mut i = RIGHTS.iter().position(|(k, _)| *k == c.right_ear()).map(|i| (i + 1) % RIGHTS.len()).unwrap_or(0);
                if !c.claude && RIGHTS[i].0 == "claude" {
                    i = (i + 1) % RIGHTS.len();
                }
                c.right = RIGHTS[i].0.to_string();
            }),
        }
        self.render();
        self.schedule();
    }

    /// Один жест — одна страница. `d` > 0 — назад, < 0 — вперёд.
    /// Инерция тачпада шлёт рывки ещё с полсекунды: пока они идут без паузы, листание стоит.
    fn wheel(&mut self, d: i32) {
        // «Инструменты»: колесо и тачпад прокручивают список, по строке за каждые 40 единиц.
        if self.target > 0.5 && !self.settings && self.mode == Mode::Dev && d != 0 {
            self.dev_wheel += d;
            let rows = self.dev_wheel / 40;
            if rows != 0 {
                self.dev_wheel -= rows * 40;
                let max = self.ports.len().max(self.conns.len()).max(self.adapters.len());
                self.dev_scroll = (self.dev_scroll as i64 - rows as i64).clamp(0, max as i64) as usize;
                self.render();
            }
            return;
        }
        // «Терминал»: колесо листает вывод по 3 строки.
        if self.target > 0.5 && !self.settings && self.mode == Mode::Term && d != 0 {
            self.term_scroll(3 * d.signum() as i64);
            self.render();
            return;
        }
        // «Музыка»: колесо — громкость программы, по 5%.
        if self.target > 0.5 && !self.settings && self.mode == Mode::Media && d != 0 {
            let cur = self.media.lock().unwrap().vol;
            if let Some(v) = cur {
                let nv = (v + 0.05 * d.signum() as f32).clamp(0.0, 1.0);
                let nv = (nv * 20.0).round() / 20.0;
                self.media.lock().unwrap().vol = Some(nv);
                let _ = self.media_tx.send(media::Cmd::Volume(nv));
                self.render();
            }
            return;
        }
        // «Система»: плиток больше, чем влезает, — колесо листает по ряду.
        if self.target > 0.5 && !self.settings && self.mode == Mode::Sys && d != 0 {
            self.sys_wheel += d;
            let rows = self.sys_wheel / 60;
            if rows != 0 {
                self.sys_wheel -= rows * 60;
                let c = self.cfg();
                let cols = if c.sys_on("claude") { 2 } else { 3 };
                let n = conf::ALL_SYS.iter().filter(|k| **k != "claude" && c.sys_on(k)).count() + usize::from(c.sys_on("procs"));
                let max = n.div_ceil(cols).saturating_sub(3);
                self.sys_scroll = (self.sys_scroll as i64 - rows as i64).clamp(0, max as i64) as usize;
                self.render();
            }
            return;
        }
        if self.target < 0.5 || self.settings || self.mode != Mode::Ci || d == 0 {
            return;
        }
        let now = Instant::now();
        let gap = now - self.wheel_last;
        self.wheel_last = now;
        if let Some(t) = self.wheel_quiet {
            if gap < Duration::from_millis(250) || now < t {
                self.wheel_quiet = Some(t.max(now));
                return;
            }
            self.wheel_quiet = None;
        }
        if gap > Duration::from_millis(400) || (self.wheel_acc > 0) != (d > 0) {
            self.wheel_acc = 0;
        }
        self.wheel_acc += d;
        if self.wheel_acc.abs() >= 120 {
            self.page = if self.wheel_acc < 0 { (self.page + 1) % PAGES } else { (self.page + PAGES - 1) % PAGES };
            self.wheel_acc = 0;
            self.wheel_quiet = Some(now + Duration::from_millis(300));
            self.render();
        }
    }

    /// Открыть вкладку (не сворачивая, если уже раскрыта).
    fn switch(&mut self, mode: Mode) {
        if !ui::mode_on(&self.cfg(), mode) {
            self.target = 1.0;
            return self.first_tab();
        }
        self.end_capture();
        if mode == Mode::Ask {
            return self.open_ask();
        }
        if mode == Mode::Term {
            return self.open_term();
        }
        self.clip_pick = None;
        self.edit = None;
        if self.focus {
            self.set_focusable(false);
        }
        self.mode = mode;
        self.settings = false;
        self.target = 1.0;
        self.hover_since = None;
        self.peek_until = None;
        if mode == Mode::Pocket {
            self.shelf_icons();
            if self.pocket_tab == 2 {
                self.refresh_apps();
            }
        }
    }

    /// Курсор с файлом: куда съехать «кармашку» и насколько вытянуться вниз.
    fn follow_cursor(&mut self) {
        let (px, py) = self.dnd.lock().unwrap().pt;
        let (wx, wy, wp, _) = self.win;
        let dx = (px - (wx + wp / 2)) as f32 / self.scale;
        let dy = (py - wy) as f32 / self.scale;
        self.cursor = (dx, dy);
        self.pull_target = (dx * 0.45).clamp(-ui::PULL, ui::PULL);
        self.reach_target = (dy - (ui::DH - 18.0)).clamp(0.0, 34.0);
        // Половина «кармашка» под курсором: слева — полка, справа — Telegram.
        self.drop_left = dx - self.pull < 0.0;
    }

    fn on_drag(&mut self, what: usize) {
        match what {
            drop::DRAG_ENTER => {
                let (files, text) = {
                    let d = self.dnd.lock().unwrap();
                    (d.files.clone(), d.text.clone())
                };
                self.drop_text = text.is_some();
                self.tg_ok = tg::available();
                if self.typing() {
                    self.set_focusable(false);
                }
                let names = match &text {
                    Some(t) => util::first_line(t).chars().take(60).collect(),
                    None => summary(&files),
                };
                self.pocket = Some(ui::DropView { names, stage: ui::DropStage::Hover, cx: 0.0, cy: 0.0 });
                self.pocket_until = None;
                self.mode = Mode::Drop;
                self.settings = false;
                self.target = 1.0;
                self.peek_until = None;
                self.hover_since = None;
                self.peek_auto = true;
                self.follow_cursor();
            }
            drop::DRAG_OVER => self.follow_cursor(),
            drop::DRAG_LEAVE => {
                if self.pocket.as_ref().is_some_and(|p| p.stage == ui::DropStage::Hover) {
                    self.collapse();
                }
            }
            drop::DRAG_DROP => {
                let (all, text) = {
                    let d = self.dnd.lock().unwrap();
                    (d.files.clone(), d.text.clone())
                };
                self.pull_target = 0.0;
                self.reach_target = 0.0;
                let to_shelf = text.is_some() || self.drop_left || !self.tg_ok;
                let stage = if let Some(t) = text {
                    self.bag.put(pocket::classify(&t), t);
                    self.bag.save();
                    ui::DropStage::Shelved
                } else if to_shelf {
                    // На полку — и файлы, и папки (как ссылки на место).
                    for f in all.iter().rev() {
                        self.bag.put(pocket::Kind::File, f.to_string_lossy().to_string());
                    }
                    self.bag.save();
                    self.shelf_icons();
                    ui::DropStage::Shelved
                } else {
                    let files: Vec<std::path::PathBuf> = all.iter().filter(|p| p.is_file()).cloned().collect();
                    if files.is_empty() {
                        ui::DropStage::Failed("Папки Telegram не принимает — только файлы".into())
                    } else {
                        tg::send(self.hwnd.0 as isize, files);
                        ui::DropStage::Sending
                    }
                };
                if let Some(p) = self.pocket.as_mut() {
                    if stage != ui::DropStage::Sending {
                        self.pocket_until = Some(Instant::now() + Duration::from_millis(if stage == ui::DropStage::Shelved { 1400 } else { 3000 }));
                    }
                    p.stage = stage;
                }
            }
            _ => {}
        }
        self.render();
        self.schedule();
    }

    fn hit_at(&self, p: Option<(f32, f32)>) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.r.contains(p))
    }

    /// Отпустили перенесённую чёлку: экран под курсором, место — левая, средняя или правая треть.
    fn finish_move(&mut self) {
        if self.moving.take().is_none() {
            return;
        }
        unsafe {
            let _ = ReleaseCapture();
        }
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let mons = monitors();
        let idx = mons.iter().position(|m| pt.x >= m.rect.left && pt.x < m.rect.right && pt.y >= m.rect.top && pt.y < m.rect.bottom).unwrap_or(0);
        if let Some(m) = mons.get(idx) {
            let third = (m.rect.right - m.rect.left) / 3;
            let near = (90.0 * m.dpi as f32 / 96.0) as i32;
            let low = pt.y > m.rect.top + near;
            let anchor = if low && pt.x < m.rect.left + near {
                "edge-left"
            } else if low && pt.x > m.rect.right - near {
                "edge-right"
            } else if pt.x < m.rect.left + third {
                "left"
            } else if pt.x > m.rect.right - third {
                "right"
            } else {
                "center"
            };
            let ey = ((pt.y - m.rect.top) as f32 / (m.rect.bottom - m.rect.top).max(1) as f32).clamp(0.08, 0.92);
            self.edit(|c| {
                c.monitor = idx as u32;
                c.anchor = anchor.into();
                if anchor.starts_with("edge") {
                    c.edge_y = ey;
                }
            });
        }
        let (x, y, _, _) = self.win;
        self.place();
        self.slide = Some((x, y, Instant::now()));
    }

    /// Громкость, яркость, наушники, зарядка — на «остров».
    fn on_osd(&mut self, e: osd::Osd) {
        let v = match e {
            osd::Osd::Volume { pct, muted } => IslandView {
                icon: if muted || pct == 0 { "\u{E74F}" } else { "\u{E767}" }.into(),
                color: 0x58a6ff,
                title: if muted { "Без звука".into() } else { "Громкость".into() },
                bar: Some(if muted { 0.0 } else { pct as f32 / 100.0 }),
                value: format!("{pct}"),
                ..Default::default()
            },
            osd::Osd::Brightness(pct) => IslandView { icon: "\u{E706}".into(), color: 0xf2cc60, title: "Яркость".into(), bar: Some(pct as f32 / 100.0), value: format!("{pct}"), ..Default::default() },
            osd::Osd::Device { name, battery } => IslandView {
                icon: "\u{E7F6}".into(),
                color: 0xa371f7,
                title: name,
                sub: "звук теперь здесь".into(),
                value: battery.map(|b| format!("{b}%")).unwrap_or_default(),
                ..Default::default()
            },
            osd::Osd::Power { charging, pct } => IslandView {
                icon: if charging { "\u{E945}" } else { "\u{E850}" }.into(),
                color: if charging { 0x3fb950 } else { 0x8b949e },
                title: if charging { "Заряжается".into() } else { "От батареи".into() },
                bar: Some(pct as f32 / 100.0),
                value: format!("{pct}%"),
                ..Default::default()
            },
            osd::Osd::BatteryLow(pct) => IslandView { icon: "\u{E850}".into(), color: 0xf85149, title: "Батарея садится".into(), sub: "подключите зарядку".into(), value: format!("{pct}%"), ..Default::default() },
        };
        let secs = if v.bar.is_some() && v.title != "Заряжается" && v.title != "От батареи" { 1.6 } else { 4.0 };
        self.notify(v, secs, IslandAct::None);
    }

    /// Камера и микрофон, свежие загрузки и скриншоты.
    fn on_watch(&mut self, what: usize) {
        if what == watch::EV_PRIVACY {
            let p = self.watch.privacy.lock().unwrap().clone();
            let (cam, mic) = (!p.camera.is_empty(), !p.mic.is_empty());
            if self.cfg().privacy {
                if cam && !self.camera {
                    self.notify(IslandView { icon: "\u{E714}".into(), color: 0x3fb950, title: "Камера включена".into(), sub: p.camera.join(", "), ..Default::default() }, 3.0, IslandAct::None);
                } else if mic && !self.mic {
                    self.notify(IslandView { icon: "\u{E720}".into(), color: 0xf0883e, title: "Микрофон включён".into(), sub: p.mic.join(", "), ..Default::default() }, 3.0, IslandAct::None);
                }
            }
            self.camera = cam;
            self.mic = mic;
            return;
        }
        let evs = std::mem::take(&mut *self.watch.events.lock().unwrap());
        for e in evs {
            match e {
                watch::Fresh::Downloading { name, bytes } => {
                    self.notify(IslandView { icon: "\u{E896}".into(), color: 0x58a6ff, title: "Скачивается".into(), sub: name, value: util::bytes(bytes), ..Default::default() }, 2.5, IslandAct::None);
                }
                watch::Fresh::Downloaded { path, bytes } => {
                    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    self.bag.put(pocket::Kind::File, path.to_string_lossy().to_string());
                    self.bag.save();
                    self.shelf_icons();
                    self.notify(IslandView { icon: "\u{E896}".into(), color: 0x3fb950, title: "Скачано — на полке".into(), sub: name, value: util::bytes(bytes), ..Default::default() }, 5.0, IslandAct::Pocket(0));
                }
                watch::Fresh::Screenshot { path } => {
                    self.bag.put(pocket::Kind::File, path.to_string_lossy().to_string());
                    self.bag.save();
                    self.shelf_icons();
                    self.notify(IslandView { icon: "\u{E722}".into(), color: 0xa371f7, title: "Скриншот — на полке".into(), sub: "потяните его из «Кармана» куда нужно".into(), ..Default::default() }, 4.0, IslandAct::Pocket(0));
                }
            }
        }
    }

    fn menu(&mut self) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let wide = |t: &str| util::wide_z(&i18n::tr(t));
            // Таймер: 5–60 минут; идёт — можно остановить.
            if let Ok(tm) = CreatePopupMenu() {
                for (id, m) in [(101usize, 5), (102, 10), (103, 15), (104, 25), (105, 45), (106, 60)] {
                    let t = wide(&format!("{m} мин"));
                    let _ = AppendMenuW(tm, MF_STRING, id, PCWSTR(t.as_ptr()));
                }
                if self.timer.is_some() {
                    let _ = AppendMenuW(tm, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(tm, MF_STRING, 110, PCWSTR(wide("Остановить").as_ptr()));
                }
                let _ = AppendMenuW(menu, MF_POPUP, tm.0 as usize, PCWSTR(wide("Таймер").as_ptr()));
            }
            // Где стоит чёлка: у верхнего края слева, по центру, справа; и на каком экране.
            if let Ok(pm) = CreatePopupMenu() {
                let a = self.cfg().anchor;
                for (id, key, label) in [(121usize, "left", "Слева"), (122, "center", "По центру"), (123, "right", "Справа")] {
                    let t = wide(label);
                    let _ = AppendMenuW(pm, if a == key { MF_STRING | MF_CHECKED } else { MF_STRING }, id, PCWSTR(t.as_ptr()));
                }
                let n = monitors().len();
                if n > 1 {
                    let _ = AppendMenuW(pm, MF_SEPARATOR, 0, PCWSTR::null());
                    let cur = self.cfg().monitor as usize;
                    for k in 0..n.min(6) {
                        let t = wide(&if k == 0 { "Основной экран".to_string() } else { format!("Экран {}", k + 1) });
                        let _ = AppendMenuW(pm, if k == cur { MF_STRING | MF_CHECKED } else { MF_STRING }, 130 + k, PCWSTR(t.as_ptr()));
                    }
                }
                let _ = AppendMenuW(menu, MF_POPUP, pm.0 as usize, PCWSTR(wide("Положение").as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(wide("Обновить сейчас").as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(wide("Настройки").as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(wide("Файл настроек").as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, 4, PCWSTR(wide("Выход").as_ptr()));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, self.hwnd, None).0 as usize;
            let _ = DestroyMenu(menu);
            match cmd {
                1 => self.act(Act::Refresh),
                2 => {
                    self.settings = true;
                    self.target = 1.0;
                    self.peek_until = Some(Instant::now() + Duration::from_secs(8));
                    self.schedule();
                }
                3 => {
                    let p = HSTRING::from(conf::path().as_os_str());
                    ShellExecuteW(None, w!("open"), w!("notepad.exe"), &p, PCWSTR::null(), SW_SHOWNORMAL);
                }
                4 => self.act(Act::Quit),
                101..=106 => {
                    let m = [5, 10, 15, 25, 45, 60][cmd - 101];
                    self.timer = Some(util::now() + m * 60);
                    self.notify(IslandView { icon: "\u{E916}".into(), color: 0xd29922, title: format!("Таймер на {m} мин"), sub: "остаток — в чёлке справа".into(), ..Default::default() }, 2.0, IslandAct::None);
                }
                110 => self.timer = None,
                121..=123 => {
                    let key = ["left", "center", "right"][cmd - 121];
                    self.edit(|c| c.anchor = key.into());
                    let (x, y, _, _) = self.win;
                    self.slide = Some((x, y, Instant::now()));
                }
                130..=135 => {
                    let k = (cmd - 130) as u32;
                    self.edit(|c| c.monitor = k);
                    let (x, y, _, _) = self.win;
                    self.place();
                    self.slide = Some((x, y, Instant::now()));
                }
                _ => {}
            }
            self.render();
            self.schedule();
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let app = &mut *ptr;
    match msg {
        WM_TIMER => {
            if wp.0 == TIMER_CLIP {
                let _ = KillTimer(Some(hwnd), TIMER_CLIP);
                app.on_clipboard();
                return LRESULT(0);
            }
            app.tick();
            LRESULT(0)
        }
        term::WM_APP_TERM => {
            if app.mode == Mode::Term && app.target > 0.5 {
                app.render();
            }
            LRESULT(0)
        }
        clipsync::WM_APP_CLIPSYNC => {
            app.on_clip_net();
            app.render();
            LRESULT(0)
        }
        WM_APP_FRAME => {
            app.frames.pending.store(false, Ordering::Release);
            app.tick();
            LRESULT(0)
        }
        drop::WM_APP_DRAG => {
            app.on_drag(wp.0);
            LRESULT(0)
        }
        tg::WM_APP_TG => {
            let (stage, secs) = match wp.0 {
                tg::TG_OPEN => (ui::DropStage::Pick, 2),
                tg::TG_NONE => (ui::DropStage::Failed("Telegram Desktop не найден".into()), 4),
                _ => (ui::DropStage::Failed("Telegram не запустился".into()), 4),
            };
            if let Some(p) = app.pocket.as_mut() {
                p.stage = stage;
            }
            app.pocket_until = Some(Instant::now() + Duration::from_secs(secs));
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_APP_DATA => {
            let ev = wp.0;
            if ev != 0 && app.cfg().peek && app.cfg().github() && !app.hidden && !app.inside && app.target < 0.5 && app.mode != Mode::Ask {
                app.page = if ev & (EV_RUN_DONE | EV_RUN_START) != 0 { ui::BUILD_PAGE } else { 1 };
                app.settings = false;
                app.mode = Mode::Ci;
                app.target = 1.0;
                let ms = if ev & EV_RUN_DONE != 0 { 6000 } else { 4000 };
                app.peek_until = Some(Instant::now() + Duration::from_millis(ms));
                app.peek_auto = true;
            }
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_APP_SHOW => {
            app.settings = false;
            app.mode = Mode::Ci;
            app.first_tab();
            app.target = 1.0;
            app.peek_until = Some(Instant::now() + Duration::from_secs(6));
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let s = app.scale;
            app.mouse = Some((lo(lp) as f32 / s, hi(lp) as f32 / s));
            if app.moving.is_some() {
                app.render();
                return LRESULT(0);
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let far = |x: i32, y: i32| (pt.x - x).abs() + (pt.y - y).abs() > 6;
            // Потянули свёрнутую чёлку — переносим окно за курсором.
            if let Some((x, y)) = app.press {
                if far(x, y) && key_down(VK_LBUTTON) {
                    app.press = None;
                    let (wx, wy, _, _) = app.win;
                    app.moving = Some((x - wx, y - wy));
                    app.target = 0.0;
                    app.hover_since = None;
                    SetCapture(hwnd);
                    app.render();
                    app.schedule();
                    return LRESULT(0);
                }
            }
            // Потянули файл с полки — вытаскиваем его в другое окно.
            if let Some((i, x, y)) = app.shelf_press {
                if far(x, y) && key_down(VK_LBUTTON) {
                    app.shelf_press = None;
                    if let Some(path) = app.bag.shelf.get(i).filter(|it| it.kind == pocket::Kind::File).map(|it| std::path::PathBuf::from(&it.value)) {
                        let dnd = app.dnd.clone();
                        drop::drag_out(&path, &dnd);
                    }
                    return LRESULT(0);
                }
            }
            if app.selecting {
                if let (Some((r, dy)), Some(p)) = (app.field_geo, app.mouse) {
                    let text = app.with_field(|e| e.text()).unwrap_or_default();
                    let i = app.g.field_hit(&text, r.w, p.0 - r.x, p.1 - r.y + dy);
                    app.with_field(|e| e.place(i, true));
                    app.render();
                }
                return LRESULT(0);
            }
            if let (Some((bar, _)), Some((mx, _))) = (app.vol_drag, app.mouse) {
                let f = ((mx - bar.x) / bar.w).clamp(0.0, 1.0);
                app.vol_drag = Some((bar, f));
                let _ = app.media_tx.send(media::Cmd::Volume(f));
                app.render();
                return LRESULT(0);
            }
            if let (Some(bar), Some((mx, _))) = (app.drag, app.mouse) {
                app.seek = Some(((mx - bar.x) / bar.w).clamp(0.0, 1.0));
                app.render();
                return LRESULT(0);
            }
            if !app.tracking {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                app.tracking = true;
            }
            app.inside = true;
            app.peek_auto = false;
            app.leave_at = None;
            let on_notch = app.hit_at(app.mouse).is_some_and(|h| h.act == Act::Expand);
            if app.target < 0.5 && app.hover_since.is_none() && on_notch && app.press.is_none() {
                app.hover_since = Some(Instant::now());
            } else if !on_notch && app.target < 0.5 {
                app.hover_since = None;
            }
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if app.drag.is_some() || app.moving.is_some() || app.selecting {
                return LRESULT(0);
            }
            app.inside = false;
            app.tracking = false;
            app.mouse = None;
            app.hover_since = None;
            app.leave_at = Some(Instant::now());
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let s = app.scale;
            let p = Some((lo(lp) as f32 / s, hi(lp) as f32 / s));
            let double = msg == WM_LBUTTONDBLCLK;
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            match app.hit_at(p).map(|h| h.act.clone()) {
                Some(Act::Vol(bar)) => {
                    let f = p.map(|(mx, _)| ((mx - bar.x) / bar.w).clamp(0.0, 1.0)).unwrap_or(0.0);
                    app.vol_drag = Some((bar, f));
                    let _ = app.media_tx.send(media::Cmd::Volume(f));
                    SetCapture(hwnd);
                }
                Some(Act::Seek(bar)) => {
                    app.drag = Some(bar);
                    app.seek = p.map(|(mx, _)| ((mx - bar.x) / bar.w).clamp(0.0, 1.0));
                    SetCapture(hwnd);
                }
                Some(Act::Expand) => app.press = Some((pt.x, pt.y)),
                Some(Act::TermFocus) => {
                    if !app.focus || app.mode != Mode::Term {
                        app.open_term();
                    }
                    app.render();
                    if app.field_click(p.unwrap_or_default(), double) {
                        app.selecting = !double;
                        SetCapture(hwnd);
                    }
                }
                Some(Act::AskFocus) => {
                    if !app.focus || app.mode != Mode::Ask {
                        app.open_ask();
                    }
                    app.render();
                    if app.field_click(p.unwrap_or_default(), double) {
                        app.selecting = !double;
                        SetCapture(hwnd);
                    }
                }
                Some(Act::Edit(t)) => {
                    app.start_edit(t);
                    app.render();
                    if app.field_click(p.unwrap_or_default(), double) {
                        app.selecting = !double;
                        SetCapture(hwnd);
                    }
                }
                Some(Act::ShelfOpen(i)) => app.shelf_press = Some((i, pt.x, pt.y)),
                _ => {}
            }
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if app.moving.is_some() {
                app.finish_move();
                app.render();
                app.schedule();
                return LRESULT(0);
            }
            if app.selecting {
                app.selecting = false;
                let _ = ReleaseCapture();
                return LRESULT(0);
            }
            if let Some((i, _, _)) = app.shelf_press.take() {
                app.act(Act::ShelfOpen(i));
                return LRESULT(0);
            }
            if app.press.take().is_some() {
                return LRESULT(0);
            }
            if let Some((_, f)) = app.vol_drag.take() {
                let _ = ReleaseCapture();
                app.media.lock().unwrap().vol = Some(f);
                app.render();
                app.schedule();
                return LRESULT(0);
            }
            if app.drag.take().is_some() {
                let _ = ReleaseCapture();
                if let Some(f) = app.seek.take() {
                    let d = app.media.lock().unwrap().dur;
                    let _ = app.media_tx.send(media::Cmd::Seek(f as f64 * d));
                }
                app.render();
                app.schedule();
                return LRESULT(0);
            }
            let s = app.scale;
            let p = Some((lo(lp) as f32 / s, hi(lp) as f32 / s));
            match app.hit_at(p).map(|h| h.act.clone()) {
                Some(Act::AskFocus | Act::TermFocus | Act::Edit(_)) | None => {}
                Some(a) => app.act(a),
            }
            LRESULT(0)
        }
        WM_APP_MEDIA_MSG => {
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            app.menu();
            LRESULT(0)
        }
        WM_MOUSEWHEEL if app.mode == Mode::Ask && app.target > 0.5 => {
            let d = ((wp.0 >> 16) & 0xffff) as u16 as i16 as f32;
            app.scroll_ask(-d / 120.0 * 56.0);
            app.tick();
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wp.0 as i32 == HOTKEY_ESC {
                app.escape();
            } else if (HOTKEY_ARROW..HOTKEY_ARROW + 4).contains(&(wp.0 as i32)) {
                app.arrow((wp.0 as i32 - HOTKEY_ARROW) as usize);
            } else if wp.0 as i32 == HOTKEY_MIC || wp.0 as i32 == HOTKEY_PICK {
                app.tool_key(wp.0 as i32 == HOTKEY_MIC);
            } else if wp.0 as i32 == HOTKEY_CLIP {
                if app.clip_pick.is_some() && app.target > 0.5 {
                    app.collapse();
                } else {
                    app.open_clips();
                }
            } else if wp.0 as i32 == HOTKEY_TERM {
                if app.mode == Mode::Term && app.target > 0.5 && app.focus {
                    app.collapse();
                } else {
                    app.open_term();
                }
            } else if wp.0 as i32 == HOTKEY_TODO {
                if app.mode == Mode::Pocket && app.pocket_tab == 1 && app.target > 0.5 && app.focus {
                    app.collapse();
                } else {
                    app.open_tasks();
                }
            } else if app.mode == Mode::Ask && app.target > 0.5 && app.focus {
                app.collapse();
            } else {
                app.open_ask();
            }
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if app.capture.is_some() => {
            app.capture_key((wp.0 & 0xffff) as u16);
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_CHAR | WM_SYSCHAR if app.capture.is_some() => LRESULT(0),
        WM_CHAR if app.focus => {
            app.type_char((wp.0 & 0xffff) as u16);
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_KEYDOWN if app.focus => {
            if app.key((wp.0 & 0xffff) as u16) {
                app.render();
                app.schedule();
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ACTIVATE => {
            // Клик мимо панели вопросов — прячемся (разговор не теряется); мимо поля в панели — поле закрывается.
            if (wp.0 & 0xffff) == 0 && app.target > 0.5 {
                if app.typing() {
                    app.collapse();
                } else if app.edit.is_some() {
                    app.end_edit();
                }
                app.render();
                app.schedule();
            }
            LRESULT(0)
        }
        WM_APP_ASK_MSG => {
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            app.wheel(((wp.0 >> 16) & 0xffff) as u16 as i16 as i32);
            LRESULT(0)
        }
        // Горизонтальный свайп двумя пальцами: вправо — следующая страница.
        WM_MOUSEHWHEEL => {
            app.wheel(-(((wp.0 >> 16) & 0xffff) as u16 as i16 as i32));
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hand = app.hit_at(app.mouse).is_some_and(|h| h.act.clickable());
            if let Ok(c) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                SetCursor(Some(c));
            }
            LRESULT(1)
        }
        WM_MOUSEACTIVATE => LRESULT(if app.typing() || app.focus { MA_ACTIVATE } else { MA_NOACTIVATE } as isize),
        WM_APP_ICONS => {
            let got = std::mem::take(&mut *app.icons_rx.lock().unwrap());
            for (k, png) in got {
                app.icons.insert(k, Arc::new(png));
            }
            app.render();
            LRESULT(0)
        }
        WM_COPYDATA => {
            let Some(payload) = hooks::copydata(lp) else { return DefWindowProcW(hwnd, msg, wp, lp) };
            let payload = payload.to_vec();
            if app.on_perm(&payload) {
                if app.target > 0.5 || app.x > 0.01 {
                    app.render();
                }
                app.schedule();
                return LRESULT(1);
            }
            if !app.cfg().claude {
                return LRESULT(1);
            }
            let ann = hooks::apply(&mut app.sessions, &payload, util::now());
            match ann {
                Some(hooks::Announce::Done(project)) => {
                    let id = app.sessions.first().map(|s| s.id.clone()).unwrap_or_default();
                    app.notify(IslandView { icon: "\u{E73E}".into(), color: 0x3fb950, title: "Claude закончил".into(), sub: project, ..Default::default() }, 6.0, IslandAct::Session(id));
                }
                Some(hooks::Announce::Waiting(project, message)) => {
                    let id = app.sessions.first().map(|s| s.id.clone()).unwrap_or_default();
                    let sub = if message.is_empty() { project } else { format!("{project} · {message}") };
                    app.notify(IslandView { icon: "\u{E7BA}".into(), color: 0xd29922, title: "Claude ждёт разрешения".into(), sub, ..Default::default() }, 12.0, IslandAct::Session(id));
                }
                None => {}
            }
            app.render();
            app.schedule();
            LRESULT(1)
        }
        WM_POWERBROADCAST => {
            if osd::on_power(&app.osd, hwnd.0 as isize, wp.0, lp.0) {
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CLIPBOARDUPDATE => {
            app.on_clipboard();
            if app.mode == Mode::Pocket && app.pocket_tab == 3 && app.target > 0.5 {
                app.render();
            }
            LRESULT(0)
        }
        osd::WM_APP_OSD => {
            let evs = std::mem::take(&mut *app.osd.queue.lock().unwrap());
            for e in evs {
                app.on_osd(e);
            }
            app.render();
            app.schedule();
            LRESULT(0)
        }
        bg::WM_APP_BG => {
            app.on_bg();
            app.schedule();
            LRESULT(0)
        }
        health::WM_APP_HEALTH => {
            let ch = std::mem::take(&mut *app.health.changes.lock().unwrap());
            for (name, up) in ch {
                let v = if up {
                    IslandView { icon: "\u{E95E}".into(), color: 0x3fb950, title: "Снова работает".into(), sub: name, ..Default::default() }
                } else {
                    IslandView { icon: "\u{E95E}".into(), color: 0xf85149, title: "Не отвечает".into(), sub: name, ..Default::default() }
                };
                app.notify(v, 8.0, IslandAct::Mode(Mode::Pulse));
            }
            app.render();
            app.schedule();
            LRESULT(0)
        }
        watch::WM_APP_WATCH => {
            app.on_watch(wp.0);
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_QUERYENDSESSION => {
            app.recorder.save_now();
            LRESULT(1)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE | WM_TIMECHANGE => {
            app.tz = util::tz_offset();
            app.place();
            app.render();
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = windows::Win32::System::Ole::RevokeDragDrop(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Закрыть уже работающую копию (перед установкой или удалением).
fn close_running() {
    unsafe {
        if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if FindWindowW(CLASS, PCWSTR::null()).is_err() {
                    break;
                }
            }
        }
    }
}

fn main() {
    i18n::set_en(conf::lang_en());
    if std::env::args().any(|a| a == "--statusline") {
        sys::statusline();
        return;
    }
    if std::env::args().any(|a| a == "--hook") {
        hooks::hook_cli();
        return;
    }
    if std::env::args().any(|a| a == "--perm") {
        hooks::perm_cli();
        return;
    }
    if std::env::args().any(|a| a == "--claude-hooks") {
        // Подключить сессии Claude Code (то же, что кнопка в чёлке): хуки в ~/.claude/settings.json, с копией файла.
        let exe = if install::installed_exe().exists() { install::installed_exe() } else { std::env::current_exe().unwrap_or_default() };
        if let Err(e) = hooks::install_at(&hooks::settings_path(), &exe) {
            conf::log_error(&format!("хуки Claude Code: {e}"));
        }
        return;
    }
    if std::env::args().any(|a| a == "--diag") {
        sys::diag();
        return;
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // Перетаскивание файлов на окно требует OLE.
        let _ = windows::Win32::System::Ole::OleInitialize(None);
    }
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--install") {
        close_running();
        match install::install() {
            Ok(dst) => {
                let _ = std::process::Command::new(dst).spawn();
            }
            Err(e) => {
                install::message(&format!("Не получилось установить: {e}"), false);
            }
        }
        return;
    }
    if args.iter().any(|a| a == "--uninstall") {
        close_running();
        install::uninstall();
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--snapshot") {
        let dir = args.get(i + 1).map(std::path::PathBuf::from).unwrap_or_else(|| "docs".into());
        // Снимки для README: язык задаётся флагом, а не настройками этого компьютера.
        i18n::set_en(args.windows(2).any(|w| w[0] == "--lang" && w[1] == "en"));
        if let Err(e) = snapshot::render_all(&dir) {
            log(&format!("snapshot: {e}"));
        }
        return;
    }
    // Скачали и запустили — предлагаем установиться («Нет» — работает как есть, без установки).
    if !args.iter().any(|a| a.starts_with("--")) && install::offer() {
        return;
    }
    // После обновления: дождаться, пока старая версия закроется, и убрать её файл.
    if args.iter().any(|a| a == "--updated") {
        close_running();
        for _ in 0..50 {
            let gone = unsafe { windows::Win32::System::Threading::OpenMutexW(windows::Win32::System::Threading::SYNCHRONIZATION_SYNCHRONIZE, false, w!("Local\\CiNotch.Single")) };
            match gone {
                Ok(h) => unsafe {
                    let _ = CloseHandle(h);
                    std::thread::sleep(Duration::from_millis(100));
                },
                Err(_) => break,
            }
        }
    }
    if install::is_installed_copy() {
        update::cleanup(&install::installed_exe());
    }
    unsafe {
        let _single = CreateMutexW(None, false, w!("Local\\CiNotch.Single"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
                let _ = PostMessageW(Some(h), WM_APP_SHOW, WPARAM(0), LPARAM(0));
            }
            return;
        }
    }
    let (cfg, _first) = conf::load();
    // Автозапуск ведёт только установленная копия; запущенная «как есть» реестр не трогает.
    if install::is_installed_copy() {
        conf::set_autostart(cfg.autostart);
    }

    log("start");
    let g = match Gfx::new() {
        Ok(g) => g,
        Err(e) => {
            log(&format!("gfx: {e}"));
            return;
        }
    };
    log("gfx ok");
    let sh = Arc::new(Shared { snap: Mutex::new(Snapshot::default()), cfg: Mutex::new(cfg) });

    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let hinst: HINSTANCE = module.into();
        let class = CLASS;
        let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
        RegisterClassW(&wc);
        let hwnd = match CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class, w!("CiNotch"), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst), None) {
            Ok(h) => h,
            Err(e) => {
                log(&format!("window: {e}"));
                return;
            }
        };
        log("window ok");

        let tx = gh::spawn(sh.clone(), hwnd.0 as isize);
        let (media_state, media_tx) = media::spawn(hwnd.0 as isize);
        let sys_shared = sys::spawn();
        let ask_shared = ask::new(hwnd.0 as isize);
        let sh_cfg = sh.cfg.lock().unwrap().clone();
        let (frames, frame_thread) = spawn_frames(hwnd.0 as isize);
        let dnd = Arc::new(Mutex::new(drop::DragState::default()));
        let target = drop::Target::new(hwnd.0 as isize, dnd.clone());
        if let Err(e) = windows::Win32::System::Ole::RegisterDragDrop(hwnd, &target) {
            log(&format!("drop: {e}"));
        }
        let now = Instant::now();
        let bg_shared = bg::spawn(hwnd.0 as isize, sh.clone());
        let mut app = Box::new(App {
            hwnd,
            g,
            sh,
            tx,
            x: 0.0,
            vel: 0.0,
            target: 0.0,
            last: now,
            start: now,
            page: 0,
            settings: false,
            mouse: None,
            inside: false,
            tracking: false,
            hover_since: None,
            leave_at: None,
            peek_until: None,
            hits: Vec::new(),
            hidden: false,
            fs_check: now,
            timer_ms: 0,
            mon: Mon { rect: RECT { left: 0, top: 0, right: 1920, bottom: 1080 }, dpi: 96 },
            monitors: 1,
            scale: 1.0,
            pinned: false,
            wheel_acc: 0,
            wheel_last: now,
            wheel_quiet: None,
            mode: Mode::Ci,
            media: media_state,
            media_tx,
            sys: sys_shared,
            drag: None,
            seek: None,
            tz: util::tz_offset(),
            ask: ask_shared,
            focus: false,
            high: None,
            ask_max: 0.0,
            idle_at: now,
            esc_on: false,
            arrows_on: false,
            fg_open: 0,
            fs_hits: 0,
            peek_auto: false,
            ask_scroll: 0.0,
            ask_tgt: 0.0,
            frames,
            frame_thread,
            frames_on: false,
            dnd,
            pocket: None,
            pocket_until: None,
            pull: 0.0,
            pull_vel: 0.0,
            pull_target: 0.0,
            reach: 0.0,
            reach_target: 0.0,
            cursor: (0.0, 0.0),
            island: None,
            isl: 0.0,
            isl_vel: 0.0,
            osd: osd::spawn(hwnd.0 as isize),
            health: health::spawn(hwnd.0 as isize, &sh_cfg.health),
            bag: pocket::Pocket::load(),
            pocket_tab: 0,
            health_detail: None,
            edit: None,
            field_geo: None,
            selecting: false,
            sessions: Vec::new(),
            hooks_ok: hooks::installed_at(&hooks::settings_path()),
            recorder: apps::spawn_recorder(),
            apps_list: Vec::new(),
            icons: std::collections::HashMap::new(),
            icons_rx: Arc::new(Mutex::new(Vec::new())),
            icons_asked: std::collections::HashSet::new(),
            timer: None,
            net: None,
            net_prev: None,
            net_hist: std::collections::VecDeque::new(),
            battery: None,
            isl_tgt: 0.0,
            tg_ok: false,
            drop_left: false,
            drop_text: false,
            press: None,
            moving: None,
            win: (0, 0, 0, 0),
            slide: None,
            shelf_press: None,
            watch: watch::spawn(hwnd.0 as isize),
            camera: false,
            mic: false,
            set_tab: 0,
            setup: None,
            capture: None,
            update: None,
            dev_tab: 0,
            ports: Vec::new(),
            ports_at: None,
            port_confirm: None,
            conns: Vec::new(),
            conns_at: None,
            adapters: Vec::new(),
            adapters_at: None,
            public_ip: None,
            vpn_state: None,
            av_seen: None,
            sys_setup: false,
            vol_drag: None,
            sys_scroll: 0,
            sys_wheel: 0,
            net_filter: String::new(),
            dev_scroll: 0,
            dev_wheel: 0,
            dev_setup: false,
            colors: Vec::new(),
            mic_muted: tools::mic_muted(),
            clips: Vec::new(),
            clip_pick: None,
            clip_seq: 0,
            clip_seq_at: Instant::now(),
            term: term::Term::new(hwnd.0 as isize),
            term_sugg: (String::from("\u{0}"), None, Vec::new()),
            clip_tries: 0,
            clip_echo: None,
            clip_net: None,
            clip_setup: false,
            clip_status: Arc::new(Mutex::new(None)),
            bg: bg_shared,
            updating: false,
            perms: Vec::new(),
            perm_ok: hooks::perm_installed_at(&hooks::settings_path()),
            stats: std::collections::HashMap::new(),
        });
        osd::register_power(hwnd.0 as isize);
        tools::keep_awake(app.cfg().keep_awake);
        let _ = windows::Win32::System::DataExchange::AddClipboardFormatListener(hwnd);
        app.clip_net_apply();
        // Прошлая сессия: если есть что открыть — предложим «островом».
        {
            let n = app.recorder.pending().len();
            if n > 0 {
                app.notify(
                    IslandView { icon: "\u{E7F4}".into(), color: 0x58a6ff, title: format!("Прошлая сессия: {n} {}", util::plural(n as i64, "программа", "программы", "программ")), sub: "щёлкните, чтобы выбрать и открыть".into(), ..Default::default() },
                    8.0,
                    IslandAct::Pocket(2),
                );
            }
        }
        // Горячие клавиши; занята другой программой — просто без неё.
        app.register_keys();
        // Мастер первого запуска: панель открыта, пока не нажмут «Готово».
        if !app.cfg().setup_done {
            app.start_setup();
        }
        app.first_tab();
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "--open") {
            app.pinned = true;
            app.x = 1.0;
            app.target = 1.0;
            app.settings = args.iter().any(|a| a == "--settings");
            if args.iter().any(|a| a == "--media") {
                app.mode = Mode::Media;
            }
            if args.iter().any(|a| a == "--sys") {
                app.mode = Mode::Sys;
            }
            app.page = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).and_then(|n| n.parse().ok()).unwrap_or(0) % PAGES;
        }
        let ptr = Box::into_raw(app);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        (*ptr).place();
        (*ptr).render();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        (*ptr).schedule();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let app = Box::from_raw(ptr);
        let _ = app.tx.send(Cmd::Quit);
    }
}
