//! CiNotch — чёлка под камерой: статусы GitHub Actions и коммиты организации.
#![windows_subsystem = "windows"]

mod conf;
mod drop;
mod gfx;
mod gh;
mod http;
mod ask;
mod install;
mod md;
mod media;
mod snapshot;
mod sys;
mod tg;
mod ui;
mod util;

use conf::Config;
use gfx::Gfx;
use gh::{Cmd, Shared, Snapshot, EV_RUN_DONE, EV_RUN_START, WM_APP_DATA};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicBool, Ordering};
use ui::{Act, Hit, Mode, View, LEFTS, PAGES, POLLS, RIGHTS};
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
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Повторный запуск (ярлык на рабочем столе) просит уже работающую копию раскрыться.
const WM_APP_SHOW: u32 = 0x8000 + 2;
const CLASS: PCWSTR = w!("CiNotchWindow");
const WM_APP_MEDIA_MSG: u32 = media::WM_APP_MEDIA;
const WM_APP_ASK_MSG: u32 = ask::WM_APP_ASK;
/// Кадр анимации: шлёт поток, который ждёт обновления экрана (DwmFlush) — движение в такт монитору.
const WM_APP_FRAME: u32 = 0x8000 + 8;
const HOTKEY_ASK: i32 = 1;
const HOTKEY_ESC: i32 = 2;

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

fn open_url(url: &str) {
    if url.starts_with("https://") {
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
        let (wd, hd) = ui::size(self.x.max(0.0), ui::has_sides(&cfg), ew, eh);
        // «Кармашку» нужен запас по бокам (он съезжает за курсором) и снизу (ореол, ловящий курсор).
        let margin = if drop_mode { ui::PULL } else { 0.0 };
        let (wd, hd) = (wd + 2.0 * margin, hd + if drop_mode { 44.0 } else { 0.0 });
        let s = self.scale;
        let (wp, hp) = ((wd * s).ceil() as i32 + 1, (hd * s).ceil() as i32 + 1);
        let dx = margin + self.pull;
        let pocket = self.pocket.clone().map(|mut p| {
            p.cx = wd / 2.0 + self.cursor.0 - dx;
            p.cy = self.cursor.1;
            p
        });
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
        if let Err(e) = self.g.end() {
            log(&format!("end: {e}"));
        }
        self.hits = hits;
        let r = self.mon.rect;
        let x = r.left + ((r.right - r.left) - wp) / 2;
        self.g.present(self.hwnd, x, r.top, wp, hp);
    }

    fn animating(&self) -> bool {
        self.x != self.target
            || self.vel != 0.0
            || self.pull != self.pull_target
            || self.pull_vel != 0.0
            || self.reach != self.reach_target
            || (self.mode == Mode::Ask && self.ask_scroll != self.ask_tgt)
            || self.pocket.as_ref().is_some_and(|p| p.stage == ui::DropStage::Hover)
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
        } else if self.mode == Mode::Ask && self.focus {
            250
        } else if self.drag.is_some() || (playing && self.target > 0.5 && self.mode == Mode::Media) {
            50
        } else if playing {
            // Свёрнута: в ушке пляшет эквалайзер, ему хватает 10 кадров в секунду.
            100
        } else if self.pocket_until.is_some() {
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
        self.peek_auto = false;
        self.pull_target = 0.0;
        self.reach_target = 0.0;
        if self.mode == Mode::Ask {
            self.set_focusable(false);
        }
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

    /// Esc ловим глобально, только пока панель раскрыта не сама (не по событию CI).
    fn sync_esc(&mut self) {
        let want = self.target > 0.5 && !self.peek_auto && !self.hidden && !self.pinned;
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
    }

    fn send_ask(&mut self) {
        let text: String = self.ask.st.lock().unwrap().input.iter().collect();
        let model = self.cfg().ask_model;
        self.ask.send(text, &model);
    }

    /// Ввод с клавиатуры в поле вопроса.
    fn ask_char(&mut self, ch: u16) {
        match ch {
            0x0D => return self.send_ask(),
            0x16 => {
                if let Some(t) = paste_text(self.hwnd) {
                    let mut a = self.ask.st.lock().unwrap();
                    let at = a.caret.min(a.input.len());
                    let clean: Vec<char> = t.chars().map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c }).collect();
                    let n = clean.len();
                    a.input.splice(at..at, clean);
                    a.caret = at + n;
                }
            }
            0x03 => {
                let a = self.ask.st.lock().unwrap();
                if !a.answer.is_empty() {
                    copy_text(self.hwnd, &md::for_copy(&a.answer));
                }
            }
            0x08 => {
                let mut a = self.ask.st.lock().unwrap();
                if a.caret > 0 && a.caret <= a.input.len() {
                    let at = a.caret - 1;
                    a.input.remove(at);
                    a.caret = at;
                }
            }
            0x7F => {
                // Ctrl+Backspace — стереть слово.
                let mut a = self.ask.st.lock().unwrap();
                let mut at = a.caret.min(a.input.len());
                while at > 0 && a.input[at - 1] == ' ' {
                    at -= 1;
                }
                while at > 0 && a.input[at - 1] != ' ' {
                    at -= 1;
                }
                let end = a.caret.min(a.input.len());
                a.input.drain(at..end);
                a.caret = at;
            }
            c if c < 0x20 => {}
            c if (0xD800..0xDC00).contains(&c) => self.high = Some(c),
            c => {
                let s = match self.high.take() {
                    Some(h) if (0xDC00..0xE000).contains(&c) => String::from_utf16_lossy(&[h, c]),
                    _ => String::from_utf16_lossy(&[c]),
                };
                let mut a = self.ask.st.lock().unwrap();
                for chr in s.chars() {
                    let at = a.caret.min(a.input.len());
                    a.input.insert(at, chr);
                    a.caret = at + 1;
                }
            }
        }
    }

    fn ask_key(&mut self, vk: u16) -> bool {
        let mut a = self.ask.st.lock().unwrap();
        match VIRTUAL_KEY(vk) {
            VK_LEFT => a.caret = a.caret.saturating_sub(1),
            VK_RIGHT => a.caret = (a.caret + 1).min(a.input.len()),
            VK_HOME => a.caret = 0,
            VK_END => a.caret = a.input.len(),
            VK_DELETE => {
                let at = a.caret;
                if at < a.input.len() {
                    a.input.remove(at);
                }
            }
            VK_UP | VK_PRIOR => {
                a.scroll = (if a.follow { self.ask_max } else { a.scroll }) - if vk == VK_PRIOR.0 { 120.0 } else { 40.0 };
                a.scroll = a.scroll.max(0.0);
                a.follow = false;
            }
            VK_DOWN | VK_NEXT => {
                a.scroll += if vk == VK_NEXT.0 { 120.0 } else { 40.0 };
                if a.scroll >= self.ask_max {
                    a.follow = true;
                }
            }
            VK_ESCAPE => {
                drop(a);
                self.collapse();
                return true;
            }
            _ => return false,
        }
        true
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;

        if let Some(t) = self.hover_since {
            if self.inside && now - t >= Duration::from_millis(140) {
                self.target = 1.0;
                self.hover_since = None;
            }
        }
        if let Some(t) = self.leave_at {
            if now - t >= Duration::from_millis(350) {
                self.leave_at = None;
                if !self.inside && self.peek_until.is_none() && self.mode != Mode::Ask && self.mode != Mode::Drop {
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

        if self.mode == Mode::Ask && self.target > 0.5 && !self.pinned {
            let fg = unsafe { GetForegroundWindow() }.0 as isize;
            if fg != self.hwnd.0 as isize && fg != self.fg_open {
                self.collapse();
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
            Act::Settings => self.settings = !self.settings,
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
            Act::Info(_) | Act::Seek(_) => {}
            Act::Ear(mode) => {
                if self.target > 0.5 && self.mode == mode && !self.settings {
                    self.target = 0.0;
                } else {
                    if self.mode == Mode::Ask {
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
            Act::AskSend => self.send_ask(),
            Act::AskStop => self.ask.stop(),
            Act::AskReset => self.ask.reset(),
            Act::AskCopy => {
                let text = md::for_copy(&self.ask.st.lock().unwrap().answer);
                copy_text(self.hwnd, &text);
            }
            Act::Model(m) => self.edit(|c| c.ask_model = m),
            Act::RightMode => self.edit(|c| {
                let i = RIGHTS.iter().position(|(k, _)| *k == c.right).map(|i| (i + 1) % RIGHTS.len()).unwrap_or(0);
                c.right = RIGHTS[i].0.to_string();
            }),
        }
        self.render();
        self.schedule();
    }

    /// Один жест — одна страница. `d` > 0 — назад, < 0 — вперёд.
    /// Инерция тачпада шлёт рывки ещё с полсекунды: пока они идут без паузы, листание стоит.
    fn wheel(&mut self, d: i32) {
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

    /// Курсор с файлом: куда съехать «кармашку» и насколько вытянуться вниз.
    fn follow_cursor(&mut self) {
        let (px, py) = self.dnd.lock().unwrap().pt;
        let center = self.mon.rect.left + (self.mon.rect.right - self.mon.rect.left) / 2;
        let dx = (px - center) as f32 / self.scale;
        let dy = (py - self.mon.rect.top) as f32 / self.scale;
        self.cursor = (dx, dy);
        self.pull_target = (dx * 0.45).clamp(-ui::PULL, ui::PULL);
        self.reach_target = (dy - (ui::DH - 18.0)).clamp(0.0, 34.0);
    }

    fn on_drag(&mut self, what: usize) {
        match what {
            drop::DRAG_ENTER => {
                let files = self.dnd.lock().unwrap().files.clone();
                if self.mode == Mode::Ask {
                    self.set_focusable(false);
                }
                self.pocket = Some(ui::DropView { names: summary(&files), stage: ui::DropStage::Hover, cx: 0.0, cy: 0.0 });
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
                let files: Vec<std::path::PathBuf> = self.dnd.lock().unwrap().files.iter().filter(|p| p.is_file()).cloned().collect();
                self.pull_target = 0.0;
                self.reach_target = 0.0;
                if let Some(p) = self.pocket.as_mut() {
                    if files.is_empty() {
                        p.stage = ui::DropStage::Failed("Папки Telegram не принимает — только файлы".into());
                        self.pocket_until = Some(Instant::now() + Duration::from_secs(3));
                    } else {
                        p.names = summary(&files);
                        p.stage = ui::DropStage::Sending;
                        tg::send(self.hwnd.0 as isize, files);
                    }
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

    fn menu(&mut self) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("Обновить сейчас"));
            let _ = AppendMenuW(menu, MF_STRING, 2, w!("Настройки"));
            let _ = AppendMenuW(menu, MF_STRING, 3, w!("Файл настроек"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, 4, w!("Выход"));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, self.hwnd, None).0;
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
                _ => {}
            }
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
            app.tick();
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
            if ev != 0 && app.cfg().peek && !app.hidden && !app.inside && app.target < 0.5 && app.mode != Mode::Ask {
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
            app.target = 1.0;
            app.peek_until = Some(Instant::now() + Duration::from_secs(6));
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let s = app.scale;
            app.mouse = Some((lo(lp) as f32 / s, hi(lp) as f32 / s));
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
            if app.target < 0.5 && app.hover_since.is_none() && on_notch {
                app.hover_since = Some(Instant::now());
            } else if !on_notch && app.target < 0.5 {
                app.hover_since = None;
            }
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if app.drag.is_some() {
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
        WM_LBUTTONDOWN => {
            let s = app.scale;
            let p = Some((lo(lp) as f32 / s, hi(lp) as f32 / s));
            if let Some(Act::Seek(bar)) = app.hit_at(p).map(|h| h.act.clone()) {
                app.drag = Some(bar);
                app.seek = p.map(|(mx, _)| ((mx - bar.x) / bar.w).clamp(0.0, 1.0));
                SetCapture(hwnd);
                app.render();
                app.schedule();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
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
            if let Some(a) = app.hit_at(p).map(|h| h.act.clone()) {
                app.act(a);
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
            let max = app.ask_max;
            {
                let mut a = app.ask.st.lock().unwrap();
                let base = if a.follow { max } else { a.scroll };
                a.scroll = (base - d / 120.0 * 56.0).clamp(0.0, max);
                a.follow = a.scroll >= max - 1.0;
            }
            app.tick();
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wp.0 as i32 == HOTKEY_ESC || (app.mode == Mode::Ask && app.target > 0.5 && app.focus) {
                app.collapse();
            } else {
                app.open_ask();
            }
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_CHAR if app.mode == Mode::Ask && app.focus => {
            app.ask_char((wp.0 & 0xffff) as u16);
            app.render();
            app.schedule();
            LRESULT(0)
        }
        WM_KEYDOWN if app.mode == Mode::Ask && app.focus => {
            if app.ask_key((wp.0 & 0xffff) as u16) {
                app.render();
                app.schedule();
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ACTIVATE => {
            // Клик мимо панели вопросов — прячемся (ответ не теряется: горячая клавиша откроет его снова).
            if (wp.0 & 0xffff) == 0 && app.mode == Mode::Ask && app.target > 0.5 {
                app.collapse();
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
        WM_MOUSEACTIVATE => LRESULT(if app.mode == Mode::Ask { MA_ACTIVATE } else { MA_NOACTIVATE } as isize),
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
    if std::env::args().any(|a| a == "--statusline") {
        sys::statusline();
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
        if let Err(e) = snapshot::render_all(&dir) {
            log(&format!("snapshot: {e}"));
        }
        return;
    }
    // Скачали и запустили — предлагаем установиться («Нет» — работает как есть, без установки).
    if !args.iter().any(|a| a.starts_with("--")) && install::offer() {
        return;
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
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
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
        let (frames, frame_thread) = spawn_frames(hwnd.0 as isize);
        let dnd = Arc::new(Mutex::new(drop::DragState::default()));
        let target = drop::Target::new(hwnd.0 as isize, dnd.clone());
        if let Err(e) = windows::Win32::System::Ole::RegisterDragDrop(hwnd, &target) {
            log(&format!("drop: {e}"));
        }
        let now = Instant::now();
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
        });
        // Горячая клавиша «Спросить Claude»; занята другой программой — просто без неё.
        let hk = app.cfg().hotkey;
        match parse_hotkey(&hk) {
            Some((mods, vk)) => {
                if RegisterHotKey(Some(hwnd), HOTKEY_ASK, mods, vk).is_err() {
                    conf::log_error(&format!("горячая клавиша {hk} занята другой программой"));
                }
            }
            None => conf::log_error(&format!("не понял горячую клавишу «{hk}»")),
        }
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
