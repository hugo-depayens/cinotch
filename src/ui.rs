//! Что и где нарисовано: свёрнутая чёлка, панель со страницами, настройки.
use crate::conf::Config;
use crate::gfx::{rgb, Col, Font, Gfx, Rect};
use crate::gh::{headline, overall, typical_key, Run, RunState, Snapshot};
use crate::ask::Ask;
use crate::media::Media;
use std::cell::Cell;
use crate::sys::{Claude, Telemetry};
use crate::util::*;

mod dev;
mod settings;
pub use settings::{DOCKS, SECTIONS};

pub const CW: f32 = 300.0;
pub const CH: f32 = 30.0;
pub const EW: f32 = 640.0;
pub const EH: f32 = 256.0;
/// Полоса вкладок слева в раскрытой панели.
pub const RAIL: f32 = 46.0;
/// «Живой остров»: свёрнутая чёлка вытягивается до этого размера.
pub const IW: f32 = 400.0;
pub const IH: f32 = 42.0;
const P: f32 = 22.0;
pub const PAGES: usize = 6;
/// Страница «Сборка» с полосой прогресса.
pub const BUILD_PAGE: usize = 3;
pub const POLLS: [u32; 4] = [15, 30, 60, 120];
pub const LEFTS: [(&str, &str); 2] = [("media", "музыка и видео"), ("off", "выкл")];
pub const RIGHTS: [(&str, &str); 5] = [("claude", "лимит Claude"), ("cpu", "температура CPU"), ("load", "загрузка CPU"), ("time", "время"), ("off", "выкл")];

// Ушки по бокам чёлки.
const EAR_LW: f32 = 64.0;
const EAR_RW: f32 = 46.0;
const EAR_H: f32 = 30.0;
const GAP: f32 = 10.0;
const EAR_E: f32 = 6.0;
/// Сколько места занимают ушки с каждой стороны (окно симметрично, чтобы чёлка оставалась по центру).
pub const SIDE: f32 = GAP + EAR_LW + EAR_E;

/// Что показывает раскрытая панель.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Ci,
    Media,
    Sys,
    Ask,
    /// Над чёлкой несут файл: «кармашек» — на полку или в Telegram.
    Drop,
    /// Сессии Claude Code.
    Claude,
    /// «Пульс»: проверки адресов.
    Pulse,
    /// «Карман»: полка, задачи, прошлая сессия.
    Pocket,
    /// «Инструменты»: порты, пипетка, свои плитки.
    Dev,
}

/// Вкладки слева: режим, значок, подпись.
pub const TABS: [(Mode, &str, &str, &str); 8] = [
    (Mode::Ci, "ci", "\u{E943}", "CI/CD"),
    (Mode::Claude, "claude", "\u{E99A}", "Сессии Claude"),
    (Mode::Ask, "ask", "\u{E8F2}", "Спросить Claude"),
    (Mode::Pulse, "pulse", "\u{E95E}", "Пульс"),
    (Mode::Pocket, "pocket", "\u{E7B8}", "Карман"),
    (Mode::Sys, "sys", "\u{E7F4}", "Система"),
    (Mode::Media, "media", "\u{E8D6}", "Музыка"),
    (Mode::Dev, "dev", "\u{E74C}", "Инструменты"),
];

/// Ключ вкладки режима (для настройки «какие вкладки показывать»).
pub fn tab_key(m: Mode) -> &'static str {
    TABS.iter().find(|t| t.0 == m).map(|t| t.1).unwrap_or("")
}

/// Включена ли вкладка режима; «кармашек» для файлов — всегда.
pub fn mode_on(c: &Config, m: Mode) -> bool {
    m == Mode::Drop || c.tab_on(tab_key(m))
}

/// Что сейчас вводят в поле (кроме вопроса к Claude).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditTarget {
    Task,
    Health,
}

/// Содержимое «острова».
#[derive(Clone, Debug, Default)]
pub struct IslandView {
    pub icon: String,
    pub color: u32,
    pub title: String,
    pub sub: String,
    /// Полоса (громкость, яркость, загрузка): доля 0..1.
    pub bar: Option<f32>,
    /// Значение справа («45», «76%»).
    pub value: String,
}

#[derive(Clone, Debug)]
pub struct SessView {
    /// Стоимость сессии ($) и заполненность контекста (%) — из строки состояния Claude Code.
    pub cost: Option<f32>,
    pub ctx: Option<f32>,
    pub project: String,
    /// 0 — работает, 1 — ждёт разрешения, 2 — готово, 3 — закрыта.
    pub state: u8,
    pub message: String,
    pub since: i64,
}

#[derive(Clone, Debug)]
pub struct AppView {
    pub key: String,
    pub name: String,
    pub on: bool,
    pub running: bool,
}

/// Данные для новых панелей; собирает окно, рисование только читает.
#[derive(Default)]
pub struct Extra {
    pub island: Option<IslandView>,
    /// 0..1 — насколько вытянут «остров».
    pub isl: f32,
    pub sessions: Vec<SessView>,
    pub hooks_ok: bool,
    pub health: Vec<crate::health::Check>,
    /// Открыта подробная страница статуса (номер адреса).
    pub health_detail: Option<usize>,
    pub pocket: crate::pocket::Pocket,
    pub pocket_tab: usize,
    pub apps: Vec<AppView>,
    pub icons: std::collections::HashMap<String, std::sync::Arc<Vec<u8>>>,
    pub camera: bool,
    pub mic: bool,
    /// Таймер: когда закончится (Unix).
    pub timer: Option<i64>,
    pub net: Option<(f64, f64)>,
    /// Скорость скачивания последних минут, доли 0..100 для графика.
    pub net_hist: Vec<f32>,
    pub battery: Option<(u8, bool)>,
    pub edit: Option<(EditTarget, crate::edit::LineEdit)>,
    pub tg_ok: bool,
    /// Над «кармашком» курсор слева (полка) или справа (Telegram).
    pub drop_left: bool,
    /// Несут текст, а не файл.
    pub drop_text: bool,
    /// Настоящая программа (не снимок для README): проверять, что файлы полки на месте.
    pub live: bool,
    /// Раздел настроек.
    pub set_tab: usize,
    /// Мастер первого запуска: шаг.
    pub setup: Option<usize>,
    /// Ждём новое сочетание клавиш для строки (номер).
    pub capture: Option<u8>,
    /// Подписи сочетаний: спросить, задачи, микрофон, пипетка.
    pub keys: Vec<String>,
    /// Хук разрешений подключён.
    pub perm_on: bool,
    /// Вышла новая версия.
    pub update: Option<String>,
    /// «Инструменты»: вкладка, порты, порт ждёт подтверждения «Стоп», пипетка, микрофон (None — нет).
    pub dev_tab: usize,
    pub ports: Vec<crate::tools::Port>,
    pub port_confirm: Option<u16>,
    pub colors: Vec<String>,
    pub mic_muted: Option<bool>,
    /// История буфера: текст и когда скопирован; вкладка показана, если история включена.
    pub clips: Vec<(String, i64)>,
    pub clip_on: bool,
    /// Свои плитки (вывод команд), ближайшая встреча, идёт обновление, уведомления программ включены.
    pub tiles: Vec<crate::bg::Tile>,
    pub meeting: Option<crate::bg::Meeting>,
    pub updating: bool,
    pub notes_on: bool,
    /// Claude Code просит разрешения: ждут ответа в чёлке.
    pub perms: Vec<PermView>,
}

/// Запрос разрешения: номер, проект, инструмент, что именно, сколько секунд осталось.
#[derive(Clone, Debug)]
pub struct PermView {
    pub id: String,
    pub project: String,
    pub tool: String,
    pub detail: String,
    pub left: i64,
}

/// Панель вопросов к Claude выше остальных — ответам нужно место.
pub const AH: f32 = 360.0;

/// «Кармашек» для файлов: ширина и высота.
pub const DW: f32 = 380.0;
pub const DH: f32 = 128.0;
/// Насколько «кармашек» может съехать вбок за курсором.
pub const PULL: f32 = 110.0;

pub fn panel_h(mode: Mode) -> f32 {
    match mode {
        Mode::Ask => AH,
        Mode::Drop => DH,
        _ => EH,
    }
}

pub fn panel_w(mode: Mode) -> f32 {
    if mode == Mode::Drop {
        DW
    } else {
        EW
    }
}

/// Что сейчас с файлом над «кармашком».
#[derive(Clone, Debug, PartialEq)]
pub enum DropStage {
    Hover,
    /// Открываем Telegram.
    Sending,
    /// Окно «Переслать» в Telegram открыто — выбор за человеком.
    Pick,
    /// Положили на полку.
    Shelved,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct DropView {
    pub names: String,
    pub stage: DropStage,
    /// Курсор в координатах чёлки (DIP).
    pub cx: f32,
    pub cy: f32,
}

pub const MODELS: [(&str, &str); 2] = [("sonnet", "Sonnet"), ("haiku", "Haiku")];

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Expand,
    Url(String),
    Page(usize),
    Settings,
    Autostart,
    Peek,
    HideFs,
    Glow,
    Monitor,
    Poll,
    Org,
    Repo(String),
    Refresh,
    Quit,
    /// Не кликается: подсказка по клетке активности.
    Info(String),
    Ear(Mode),
    Toggle,
    Next,
    Prev,
    /// Полоса перемотки; доля считается по её прямоугольнику.
    Seek(Rect),
    LeftMode,
    RightMode,
    /// Открыть «Спросить Claude».
    Ask,
    AskFocus,
    AskSend,
    AskStop,
    AskReset,
    AskCopy,
    Model(String),
    /// Вкладка слева: переключить режим (не сворачивая).
    Tab(Mode),
    AskList,
    AskOpen(u64),
    AskDelete(u64),
    AskFill(String),
    PocketTab(usize),
    TaskToggle(usize),
    TaskDelete(usize),
    Edit(EditTarget),
    HealthDelete(usize),
    HealthOpen(usize),
    /// Подробности страницы статуса; None — назад к списку.
    HealthDetail(Option<usize>),
    ShelfOpen(usize),
    ShelfDelete(usize),
    AppToggle(usize),
    AppsLaunch,
    Session(usize),
    Hooks,
    Island,
    Privacy,
    Anchor,
    IslandClick,
    /// Раздел настроек.
    SetTab(usize),
    /// Вкл/выкл вкладку по ключу.
    TabToggle(String),
    Lang,
    /// Поменять сочетание: 0 — спросить, 1 — задачи, 2 — микрофон, 3 — пипетка.
    HotkeyEdit(u8),
    Updates,
    Clipboard,
    KeepAwake,
    ModelCycle,
    PermToggle,
    PermWait,
    CheckUpdate,
    RerunSetup,
    OpenConfig,
    /// Мастер: перейти на шаг.
    Setup(usize),
    /// Мастер: 0 — для кода, 1 — для всех.
    SetupPick(u8),
    SetupDock(String),
    /// Мастер: язык (true — English).
    SetupLang(bool),
    SetupDone,
    DevTab(usize),
    PortOpen(u16),
    PortStop(usize),
    ColorCopy(usize),
    MicToggle,
    ClipCopy(usize),
    ClipDelete(usize),
    ClipClear,
    TileRun(usize),
    Notes,
    /// Ответ на запрос разрешения: номер, разрешить.
    PermAnswer(String, bool),
}

impl Act {
    pub fn clickable(&self) -> bool {
        !matches!(self, Act::Info(_) | Act::Expand)
    }
}

pub struct Hit {
    pub r: Rect,
    pub act: Act,
}

pub struct View {
    pub x: f32,
    pub page: usize,
    pub settings: bool,
    pub mouse: Option<(f32, f32)>,
    pub t: f32,
    pub now: i64,
    pub autostart: bool,
    pub monitors: usize,
    pub mode: Mode,
    /// Куда тянут бегунок перемотки (0..1), пока кнопка мыши зажата.
    pub seek: Option<f32>,
    pub tz: i64,
    /// Высота раскрытой панели (у вопросов к Claude она больше).
    pub eh: f32,
    /// Поле ввода в фокусе — мигает курсор.
    pub focus: bool,
    pub hotkey: String,
    /// Сюда рисование сообщает, насколько можно прокрутить ответ.
    pub ask_max: Cell<f32>,
    /// Прокрутка ответа с плавным доездом.
    pub ask_scroll: f32,
    /// Ширина раскрытой панели (у «кармашка» она меньше).
    pub ew: f32,
    /// Сдвиг всей чёлки вбок (запас под «кармашек» + куда он съехал за курсором).
    pub dx: f32,
    pub drop: Option<DropView>,
    pub ex: Extra,
    /// Где нарисовано поле ввода и его прокрутка — для щелчков мышью в тексте.
    pub field: Cell<Option<(Rect, f32)>>,
}

const WHITE: u32 = 0xf0f3f6;
/// Фирменный голубой Telegram.
const TG: u32 = 0x2aabee;
const GRAY: u32 = 0x8b949e;
const DIM: u32 = 0x6e7681;

pub fn ear(x: f32) -> f32 {
    lerp(8.0, 12.0, x)
}

pub fn has_sides(c: &Config) -> bool {
    c.left != "off" || c.right != "off"
}

/// Сбоку экрана свёрнутая чёлка — вертикальная «таблетка».
pub const EDGE_W: f32 = 30.0;
pub const EDGE_H: f32 = 104.0;

/// Размер у края экрана (DIP): таблетка → остров → панель.
pub fn size_edge(x: f32, ew: f32, eh: f32, isl: f32) -> (f32, f32) {
    (lerp(lerp(EDGE_W, IW, isl), ew, x), lerp(lerp(EDGE_H, IH, isl), eh, x))
}

/// Размер всей чёлки вместе с ушками (DIP).
pub fn size(x: f32, sides: bool, ew: f32, eh: f32, isl: f32) -> (f32, f32) {
    let side = if sides { 2.0 * SIDE } else { 0.0 };
    (lerp(lerp(CW, IW, isl), ew, x) + 2.0 * ear(x) + side, lerp(lerp(CH, IH, isl), eh, x).max(EAR_H))
}

fn level_color(pct: f32) -> Col {
    if pct < 50.0 {
        rgb(0x3fb950, 1.0)
    } else if pct < 80.0 {
        rgb(0xd29922, 1.0)
    } else {
        rgb(0xf85149, 1.0)
    }
}

fn temp_color(t: f32) -> Col {
    if t < 70.0 {
        rgb(WHITE, 1.0)
    } else if t < 85.0 {
        rgb(0xd29922, 1.0)
    } else {
        rgb(0xf85149, 1.0)
    }
}

/// Кольцо-статус: дорожка и дуга по часовой от «двенадцати».
fn ring(g: &Gfx, cx: f32, cy: f32, r: f32, w: f32, frac: Option<f32>, col: Col) {
    g.ring(cx, cy, r, rgb(0xffffff, 0.12), w);
    if let Some(f) = frac {
        let f = f.clamp(0.0, 1.0);
        if f >= 0.999 {
            g.ring(cx, cy, r, col, w);
        } else if f > 0.005 {
            let a0 = -std::f32::consts::FRAC_PI_2;
            g.arc(cx, cy, r, a0, a0 + f * std::f32::consts::TAU, col, w);
        }
    }
}

fn claude_pct(t: &Telemetry, now: i64) -> Option<f32> {
    let c = t.claude.as_ref()?;
    Claude::pct(c.five, now).or(Claude::pct(c.week, now))
}

pub fn state_color(s: RunState) -> Col {
    match s {
        RunState::Success => rgb(0x3fb950, 1.0),
        RunState::Failure => rgb(0xf85149, 1.0),
        RunState::Running => rgb(0xd29922, 1.0),
        RunState::Queued => rgb(0xd29922, 1.0),
        RunState::Cancelled | RunState::Skipped | RunState::Unknown => rgb(GRAY, 1.0),
    }
}

fn state_text(r: &Run, now: i64) -> String {
    match r.state {
        RunState::Running => format!("идёт {}", dur(now - r.started)),
        RunState::Queued => "в очереди".into(),
        RunState::Success => "успешно".into(),
        RunState::Failure => "упал".into(),
        RunState::Cancelled => "отменён".into(),
        RunState::Skipped => "пропущен".into(),
        RunState::Unknown => "—".into(),
    }
}

/// Цвет подсветки: по вкладке, «острову», состоянию CI или музыке.
#[allow(clippy::too_many_arguments)]
fn tint(v: &View, s: &Snapshot, c: &Config, m: &Media, t: &Telemetry, art_col: Option<Col>, x: f32, isl: f32) -> Col {
    let state = overall(&s.runs);
    let calm_col = art_col.filter(|_| m.playing).unwrap_or(rgb(0x58a6ff, 1.0));
    match v.mode {
        _ if x > 0.2 && (v.settings || v.ex.setup.is_some()) => rgb(0x58a6ff, 1.0),
        Mode::Dev if x > 0.2 => rgb(0xa371f7, 1.0),
        Mode::Media if x > 0.2 => art_col.unwrap_or(rgb(0x8957e5, 1.0)),
        Mode::Sys if x > 0.2 => claude_pct(t, v.now).map(level_color).unwrap_or(rgb(0x58a6ff, 1.0)),
        Mode::Ask if x > 0.2 => rgb(0xd97757, 1.0),
        Mode::Drop if x > 0.2 => if v.ex.drop_left || !v.ex.tg_ok || v.ex.drop_text { rgb(0xd29922, 1.0) } else { rgb(TG, 1.0) },
        Mode::Claude if x > 0.2 => rgb(0xd97757, 1.0),
        Mode::Pulse if x > 0.2 => if v.ex.health.iter().any(|c| c.up == Some(false)) { rgb(0xf85149, 1.0) } else { rgb(0x3fb950, 1.0) },
        Mode::Pocket if x > 0.2 => rgb(0xd29922, 1.0),
        _ if isl > 0.3 && x < 0.2 => v.ex.island.as_ref().map(|i| rgb(i.color, 1.0)).unwrap_or(state_color(state)),
        _ if !c.github() => calm_col,
        _ => state_color(state),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw(g: &mut Gfx, v: &View, s: &Snapshot, c: &Config, m: &Media, t: &Telemetry, a: &Ask) -> Vec<Hit> {
    if c.edge() {
        return draw_edge(g, v, s, c, m, t, a);
    }
    let mut hits = Vec::new();
    let x = v.x;
    let e = ear(x);
    let base = if has_sides(c) { SIDE } else { 0.0 };
    let isl = v.ex.isl;
    let (w, h) = (lerp(lerp(CW, IW, isl), v.ew, x), lerp(lerp(CH, IH, isl), v.eh, x));
    let rb = lerp(15.0, 26.0, x.clamp(0.0, 1.0));
    let state = overall(&s.runs);
    let art_key = format!("media:{}", m.art_rev);
    let art_col = if m.present { g.art_avg(&art_key, m.art.as_ref()) } else { None };
    let col = tint(v, s, c, m, t, art_col, x, isl);

    g.fade = 1.0;
    g.translate(v.dx, 0.0);
    // Пока несут файл — почти невидимый ореол вокруг: окно «ловит» курсор и рядом с чёлкой, не только над ней.
    if v.mode == Mode::Drop && v.drop.as_ref().is_some_and(|d| d.stage == DropStage::Hover) {
        g.rrect(Rect::new(base - 40.0, -20.0, w + 2.0 * e + 80.0, h + 60.0), 36.0, rgb(0x000000, 0.006));
    }
    let Ok(geo) = g.notch(base, e, w, h, rb) else {
        g.untranslate();
        return hits;
    };
    // Чёлка, ушки и мостики между ними — одна фигура: одна заливка, одна подсветка, одна обводка.
    // Между ушком и чёлкой вырезаем ровную прорезь с полукругом сверху — края сходятся дугой, без углов.
    let ox0 = base + e;
    let mut ear_geos: [Option<windows::Win32::Graphics::Direct2D::ID2D1Geometry>; 2] = [None, None];
    let shape: windows::Win32::Graphics::Direct2D::ID2D1Geometry = {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct2D::*;
        let mut all: ID2D1Geometry = geo.cast().expect("geometry");
        if base > 0.0 {
            let sides = [
                (c.left == "media" && m.present, ox0 - GAP - EAR_LW, EAR_LW, (ox0 - GAP, ox0)),
                (c.right != "off", ox0 + w + GAP, EAR_RW, (ox0 + w, ox0 + w + GAP)),
            ];
            for (k, (on, xb, ew, (sa, sb))) in sides.into_iter().enumerate() {
                if !on {
                    continue;
                }
                let (Ok(ear), Some(slot)) = (g.notch(xb - EAR_E, EAR_E, ew, EAR_H, 12.0), g.slot(sa, sb, EAR_H * 0.42)) else { continue };
                let Ok(ear) = ear.cast::<ID2D1Geometry>() else { continue };
                // Мостик: полоса над прорезью от ушка до чёлки.
                // Только до центра полукруга: ниже стенки прорези — это бока ушка и чёлки, без волосков.
                let Ok(bridge) = g.d2d_rect(Rect::new(sa - 1.0, 0.0, sb - sa + 2.0, EAR_H * 0.42 + (sb - sa) / 2.0)) else { continue };
                let Some(ear) = g.combine(&ear, &bridge, D2D1_COMBINE_MODE_UNION) else { continue };
                if let Some(joined) = g.combine(&all, &ear, D2D1_COMBINE_MODE_UNION).and_then(|u| g.combine(&u, &slot, D2D1_COMBINE_MODE_EXCLUDE)) {
                    all = joined;
                }
                ear_geos[k] = g.notch(xb - EAR_E, EAR_E, ew, EAR_H, 12.0).ok().and_then(|x| x.cast::<ID2D1Geometry>().ok()).and_then(|x| g.combine(&x, &slot, D2D1_COMBINE_MODE_EXCLUDE));
            }
        }
        all
    };
    g.fill_any(&shape, rgb(0x0b0b0d, 1.0));
    // Плеер: размытая обложка во всю панель, сверху затемнение, чтобы читался текст.
    if v.mode == Mode::Media && m.present && x > 0.05 {
        let k = smooth(0.0, 1.0, x);
        if g.art_blur(&art_key, m.art.as_ref(), &geo, Rect::new(base + e, 0.0, w, h), 0.75 * k) {
            g.grad_geo(&geo, 0.0, rgb(0x0b0b0d, 0.25 * k), h, rgb(0x0b0b0d, 0.82 * k));
        }
    }
    if c.glow && (s.loaded || v.mode != Mode::Ci || !c.github()) {
        let pulse = if state == RunState::Running && v.mode == Mode::Ci { 0.7 + 0.3 * (v.t * 3.0).sin() } else { 1.0 };
        let a = lerp(0.28, 0.5, x.clamp(0.0, 1.0)) * pulse;
        g.glow_any(&shape, col.a(a), h * lerp(0.05, 0.55, x.clamp(0.0, 1.0)), h);
    }
    g.stroke_any(&shape, rgb(0xffffff, 0.06), 1.0);

    let ox = base + e;
    let ca = 1.0 - smooth(0.0, 0.35, x);
    if ca > 0.01 {
        // Свёрнутая строка и «остров» плавно сменяют друг друга.
        let (cf, ifade) = (1.0 - smooth(0.0, 0.5, isl), smooth(0.5, 1.0, isl));
        if cf > 0.01 {
            g.fade = ca * cf;
            if c.github() {
                collapsed(g, v, s, ox, w, h);
            } else {
                calm(g, v, m, ox, w, h);
            }
        }
        if ifade > 0.01 {
            if let Some(i) = &v.ex.island {
                g.fade = ca * ifade;
                island_view(g, v, i, ox, w, h);
            }
        }
        g.fade = ca;
        // Камера и микрофон заняты — точки прямо под камерой.
        let mut px = ox + w / 2.0 - if v.ex.camera && v.ex.mic { 5.0 } else { 0.0 };
        for (on, col) in [(v.ex.camera, 0x3fb950), (v.ex.mic, 0xf0883e)] {
            if on {
                g.circle(px, h - 4.5, 2.6, rgb(col, 1.0));
                px += 10.0;
            }
        }
        if x < 0.3 {
            let act = if isl > 0.5 { Act::IslandClick } else { Act::Expand };
            hits.push(Hit { r: Rect::new(ox, 0.0, w, h), act });
        }
    }
    let ea = smooth(0.45, 1.0, x);
    if ea > 0.01 {
        g.fade = ea;
        g.clip(Rect::new(ox, 0.0, w, h));
        // Содержимое мягко выезжает сверху вслед за раскрытием.
        g.translate(v.dx, (1.0 - ea) * -10.0);
        let mut eh = Vec::new();
        expanded(g, v, s, c, m, t, a, ox, w, h, &mut eh);
        g.translate(v.dx, 0.0);
        g.unclip();
        if ea > 0.6 {
            hits.extend(eh);
        }
    }
    g.fade = 1.0;
    if base > 0.0 {
        ears(g, v, c, m, t, ox, w, &art_key, &ear_geos, &mut hits);
    }
    g.untranslate();
    if v.dx != 0.0 {
        for h in hits.iter_mut() {
            h.r.x += v.dx;
        }
    }
    hits
}

/// Чёлка у левого или правого края экрана: плоская сторона прижата к краю, ушек нет.
#[allow(clippy::too_many_arguments)]
fn draw_edge(g: &mut Gfx, v: &View, s: &Snapshot, c: &Config, m: &Media, t: &Telemetry, a: &Ask) -> Vec<Hit> {
    let mut hits = Vec::new();
    let (x, isl) = (v.x, v.ex.isl);
    let left = c.anchor == "edge-left";
    let (w, h) = size_edge(x, v.ew, v.eh, isl);
    let rad = lerp(lerp(15.0, 18.0, isl), 22.0, x.clamp(0.0, 1.0));
    // Скругляем только внутреннюю сторону: внешние углы уходят за край окна.
    let outer = if left { Rect::new(-rad, 0.0, w + rad, h) } else { Rect::new(0.0, 0.0, w + rad, h) };
    let Ok(shape) = g.rrect_geo(outer, rad) else { return hits };
    let art_key = format!("media:{}", m.art_rev);
    let art_col = if m.present { g.art_avg(&art_key, m.art.as_ref()) } else { None };
    let col = tint(v, s, c, m, t, art_col, x, isl);
    let state = overall(&s.runs);
    g.fill_any(&shape, rgb(0x0b0b0d, 1.0));
    if c.glow && (s.loaded || !c.github() || v.mode != Mode::Ci) {
        let pulse = if state == RunState::Running && v.mode == Mode::Ci && c.github() { 0.7 + 0.3 * (v.t * 3.0).sin() } else { 1.0 };
        let k = lerp(0.28, 0.5, x.clamp(0.0, 1.0)) * pulse;
        g.glow_any(&shape, col.a(k), h * lerp(0.35, 0.55, x.clamp(0.0, 1.0)), h);
    }
    g.stroke_any(&shape, rgb(0xffffff, 0.06), 1.0);

    let ca = 1.0 - smooth(0.0, 0.35, x);
    if ca > 0.01 {
        let (cf, ifade) = (1.0 - smooth(0.0, 0.5, isl), smooth(0.5, 1.0, isl));
        if cf > 0.01 {
            g.fade = ca * cf;
            edge_pill(g, v, s, c, m, w, h);
        }
        if ifade > 0.01 {
            if let Some(i) = &v.ex.island {
                g.fade = ca * ifade;
                island_view(g, v, i, 0.0, w, h);
            }
        }
        if x < 0.3 {
            hits.push(Hit { r: Rect::new(0.0, 0.0, w, h), act: if isl > 0.5 { Act::IslandClick } else { Act::Expand } });
        }
    }
    let ea = smooth(0.45, 1.0, x);
    if ea > 0.01 {
        g.fade = ea;
        g.clip(Rect::new(0.0, 0.0, w, h));
        // Содержимое выезжает от края вслед за раскрытием.
        let dx = (1.0 - ea) * if left { -12.0 } else { 12.0 };
        g.translate(dx, 0.0);
        let mut eh = Vec::new();
        expanded(g, v, s, c, m, t, a, 0.0, w, h, &mut eh);
        g.untranslate();
        g.unclip();
        if ea > 0.6 {
            hits.extend(eh);
        }
    }
    g.fade = 1.0;
    hits
}

/// Свёрнутая чёлка у края: точка состояния, часы столбиком, музыка, камера и микрофон.
fn edge_pill(g: &mut Gfx, v: &View, s: &Snapshot, c: &Config, m: &Media, w: f32, h: f32) {
    let cx = w / 2.0;
    let run = headline(&s.runs).filter(|_| c.github());
    let dot = match run {
        Some(r) => state_color(r.state),
        None if m.playing => rgb(0x30d158, 1.0),
        None => rgb(0x58a6ff, 1.0),
    };
    if run.is_some_and(|r| r.state.active()) {
        let ph = (v.t % 1.4) / 1.4;
        g.circle(cx, 16.0, 4.0 + 6.0 * ph, dot.a(0.45 * (1.0 - ph)));
    }
    g.circle(cx, 16.0, 4.0, dot);
    let n = v.now + v.tz;
    let (hh, mm) = (n.rem_euclid(86400) / 3600, n.rem_euclid(86400) % 3600 / 60);
    g.text(&format!("{hh:02}"), Font::BoldC, Rect::new(0.0, 30.0, w, 20.0), rgb(WHITE, 1.0));
    g.text(&format!("{mm:02}"), Font::BoldC, Rect::new(0.0, 48.0, w, 20.0), rgb(WHITE, 0.75));
    if let Some(end) = v.ex.timer {
        let left = (end - v.now).max(0);
        g.text(&format!("{}′", (left + 59) / 60), Font::Micro, Rect::new(0.0, 70.0, w, 14.0), rgb(0xd29922, 1.0));
    } else if m.present {
        eq_bars(g, cx - 7.0, 84.0, 9.0, m.playing, v.t, rgb(0x30d158, if m.playing { 1.0 } else { 0.5 }));
    }
    let mut py = h - 7.0;
    for (on, col) in [(v.ex.mic, 0xf0883e), (v.ex.camera, 0x3fb950)] {
        if on {
            g.circle(cx, py, 2.6, rgb(col, 1.0));
            py -= 9.0;
        }
    }
}

/// Ушки: слева — что играет, справа — лимит Claude, температура, загрузка или время.
#[allow(clippy::too_many_arguments)]
fn ears(g: &mut Gfx, v: &View, c: &Config, m: &Media, t: &Telemetry, ox: f32, w: f32, art_key: &str, geos: &[Option<windows::Win32::Graphics::Direct2D::ID2D1Geometry>; 2], hits: &mut Vec<Hit>) {
    // Сами ушки уже нарисованы вместе с чёлкой одной фигурой; здесь — подсветка наведения и содержимое.
    let shell = |g: &Gfx, xb: f32, ew: f32, active: bool, k: usize| -> Rect {
        let r = Rect::new(xb, 0.0, ew, EAR_H);
        if let Some(geo) = &geos[k] {
            if active || r.contains(v.mouse) {
                g.fill_any(geo, rgb(0xffffff, if active { 0.10 } else { 0.06 }));
            }
        }
        r
    };
    let open = v.x > 0.5;

    if c.left == "media" && m.present {
        let xb = ox - GAP - EAR_LW;
        let r = shell(g, xb, EAR_LW, open && v.mode == Mode::Media, 0);
        let art = Rect::new(xb + 9.0, 5.0, 20.0, 20.0);
        let tint = match g.art(art_key, m.art.as_ref(), art, 5.0) {
            Some(col) => col,
            None => {
                g.rrect(art, 5.0, rgb(0xffffff, 0.10));
                g.text("\u{E8D6}", Font::Icon, art, rgb(WHITE, 0.8));
                rgb(WHITE, 1.0)
            }
        };
        // Эквалайзер: пляшет, пока играет.
        for k in 0..3 {
            let bh = if m.playing { 4.0 + 9.0 * ((v.t * (5.0 + k as f32 * 1.7) + k as f32 * 1.3).sin().abs()) } else { 3.0 };
            let bx = xb + 37.0 + k as f32 * 6.0;
            g.rrect(Rect::new(bx, 21.0 - bh, 3.5, bh), 1.5, tint.a(0.95));
        }
        hits.push(Hit { r, act: Act::Ear(Mode::Media) });
    }

    if c.right != "off" {
        let xb = ox + w + GAP;
        let r = shell(g, xb, EAR_RW, open && v.mode == Mode::Sys, 1);
        let (cx, cy) = (xb + EAR_RW / 2.0, EAR_H / 2.0);
        let txt = Rect::new(cx - 12.0, cy - 9.0, 24.0, 18.0);
        match c.right.as_str() {
            "cpu" => {
                let tv = t.cpu_temp;
                ring(g, cx, cy, 10.0, 2.4, tv.map(|x| x / 100.0), tv.map(temp_color).unwrap_or(rgb(GRAY, 1.0)));
                g.text(&tv.map(|x| format!("{}", x.round())).unwrap_or("—".into()), Font::Micro, txt, rgb(WHITE, 1.0));
            }
            "load" => {
                ring(g, cx, cy, 10.0, 2.4, Some(t.cpu_load / 100.0), level_color(t.cpu_load));
                g.text(&format!("{}", t.cpu_load.round()), Font::Micro, txt, rgb(WHITE, 1.0));
            }
            "time" => {
                let n = v.now + v.tz;
                g.text(&format!("{:02}:{:02}", n.rem_euclid(86400) / 3600, n.rem_euclid(86400) % 3600 / 60), Font::BoldC, Rect::new(xb, 0.0, EAR_RW, EAR_H), rgb(WHITE, 1.0));
            }
            _ => {
                let pct = claude_pct(t, v.now);
                ring(g, cx, cy, 10.0, 2.4, pct.map(|p| p / 100.0), pct.map(level_color).unwrap_or(rgb(GRAY, 1.0)));
                g.text(&pct.map(|p| format!("{}", p.round())).unwrap_or("—".into()), Font::Micro, txt, rgb(WHITE, if pct.is_some() { 1.0 } else { 0.5 }));
            }
        }
        hits.push(Hit { r, act: Act::Ear(Mode::Sys) });
    }
}

fn collapsed(g: &mut Gfx, v: &View, s: &Snapshot, ox: f32, w: f32, h: f32) {
    let cy = h / 2.0;
    let dx = ox + 18.0;
    let (dot, label) = match headline(&s.runs) {
        Some(r) => (state_color(r.state), format!("{} · {}", r.workflow, state_text(r, v.now))),
        None if !s.loaded => (rgb(GRAY, 1.0), s.error.clone().unwrap_or_else(|| "GitHub…".into())),
        None => (rgb(GRAY, 1.0), if s.org.is_empty() { "Нет прогонов".into() } else { s.org.clone() }),
    };
    if headline(&s.runs).is_some_and(|r| r.state.active()) {
        let ph = (v.t % 1.4) / 1.4;
        g.circle(dx, cy, 4.0 + 6.0 * ph, dot.a(0.45 * (1.0 - ph)));
    }
    g.circle(dx, cy, 4.0, dot);
    if let Some(r) = headline(&s.runs).filter(|r| r.state == RunState::Running) {
        let (x0, x1, y) = (ox + 18.0, ox + w - 18.0, h - 3.0);
        g.line(x0, y, x1, y, rgb(0xffffff, 0.10), 2.0);
        match progress(r, s, v.now).frac {
            Some(f) => g.line(x0, y, x0 + (x1 - x0) * f.max(0.02), y, dot, 2.0),
            None => {
                let seg = (x1 - x0) * 0.25;
                let p = (v.t % 1.4) / 1.4;
                let a = (x0 - seg + p * (x1 - x0 + seg)).max(x0);
                let b = (x0 + p * (x1 - x0 + seg)).min(x1);
                if b > a {
                    g.line(a, y, b, y, dot, 2.0);
                }
            }
        }
    }
    g.text(&label, Font::Bold, Rect::new(dx + 12.0, 0.0, w * 0.6, h), rgb(WHITE, 1.0));

    if let Some(end) = v.ex.timer {
        // Таймер вместо последнего коммита: значок и сколько осталось.
        let left = (end - v.now).max(0);
        let txt = format!("{}:{:02}", left / 60, left % 60);
        let tw = g.measure(&txt, Font::BoldR) + 4.0;
        let x1 = ox + w - 14.0;
        g.text(&txt, Font::BoldR, Rect::new(x1 - tw, 0.0, tw, h), rgb(0xd29922, 1.0));
        g.text("\u{E916}", Font::Icon, Rect::new(x1 - tw - 20.0, 0.0, 18.0, h), rgb(0xd29922, 1.0));
        return;
    }
    if let Some(cm) = s.commits.first() {
        let ar = 8.0;
        let ax = ox + w - 15.0 - ar;
        g.avatar(&cm.avatar, s.avatars.get(&cm.avatar), ax, cy, ar, &cm.author);
        let left = ox + w * 0.62;
        g.text(&ago(v.now - cm.date), Font::SmallR, Rect::new(left, 0.0, ax - ar - 6.0 - left, h), rgb(GRAY, 1.0));
    }
}

/// Свёрнутая чёлка без GitHub: что играет, иначе часы и дата.
fn calm(g: &mut Gfx, v: &View, m: &Media, ox: f32, w: f32, h: f32) {
    let cy = h / 2.0;
    if m.present && !m.title.is_empty() {
        eq_bars(g, ox + 14.0, cy + 5.0, 10.0, m.playing, v.t, rgb(0x30d158, 1.0));
        let label = if m.artist.is_empty() { m.title.clone() } else { format!("{} · {}", m.title, m.artist) };
        g.text(&label, Font::Bold, Rect::new(ox + 34.0, 0.0, w - 48.0, h), rgb(WHITE, if m.playing { 1.0 } else { 0.7 }));
        return;
    }
    let n = v.now + v.tz;
    let hm = format!("{:02}:{:02}", n.rem_euclid(86400) / 3600, n.rem_euclid(86400) % 3600 / 60);
    let (_, mo, d) = civil_from_days(n.div_euclid(86400));
    let wd = (n.div_euclid(86400) + 3).rem_euclid(7) as usize;
    let months = ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];
    let days = ["пн", "вт", "ср", "чт", "пт", "сб", "вс"];
    let month = months[(mo as usize + 11) % 12];
    let mut date = if crate::i18n::en() { format!("{}, {} {d}", crate::i18n::tr(days[wd]), crate::i18n::tr(month)) } else { format!("{}, {d} {month}", days[wd]) };
    // Скоро встреча — вместо даты.
    if let Some(mt) = v.ex.meeting.as_ref().filter(|mt| mt.start - v.now <= 3600) {
        date = if mt.start <= v.now { format!("сейчас · {}", mt.title) } else { format!("{} · {}", clock(mt.start, v.now, v.tz), mt.title) };
    }
    g.text(&hm, Font::Bold, Rect::new(ox + 18.0, 0.0, 60.0, h), rgb(WHITE, 1.0));
    g.text(&date, Font::SmallR, Rect::new(ox + w * 0.4, 0.0, w * 0.6 - 16.0, h), rgb(GRAY, 1.0));
}

#[allow(clippy::too_many_arguments)]
fn expanded(g: &mut Gfx, v: &View, s: &Snapshot, c: &Config, m: &Media, t: &Telemetry, a: &Ask, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) {
    if v.mode == Mode::Drop {
        return drop_view(g, v, ox, w, h);
    }
    if let Some(step) = v.ex.setup {
        return settings::setup_view(g, v, c, ox, w, h, step, hits);
    }
    rail(g, v, c, ox, h, hits);
    let (ox, w) = (ox + RAIL, w - RAIL);
    if v.settings {
        let info = settings::settings_view(g, v, s, c, ox, w, h, hits);
        return footer(g, v, s, ox, w, h, info, hits);
    }
    if v.mode == Mode::Dev {
        let info = dev::dev_view(g, v, c, ox, w, h, hits);
        return footer(g, v, s, ox, w, h, info, hits);
    }
    if !v.settings {
        match v.mode {
            Mode::Claude => {
                let info = sessions_view(g, v, ox, w, h, hits);
                return footer(g, v, s, ox, w, h, info, hits);
            }
            Mode::Pulse => {
                let info = pulse_view(g, v, ox, w, h, hits);
                return footer(g, v, s, ox, w, h, info, hits);
            }
            Mode::Pocket => {
                let info = pocket_view(g, v, ox, w, h, hits);
                return footer(g, v, s, ox, w, h, info, hits);
            }
            _ => {}
        }
    }
    if !v.settings && v.mode == Mode::Ask {
        return ask_view(g, v, c, a, ox, w, h, hits);
    }
    if !v.settings && v.mode == Mode::Media {
        media_view(g, v, m, ox, w, h, hits);
        return footer(g, v, s, ox, w, h, None, hits);
    }
    if !v.settings && v.mode == Mode::Sys {
        let info = sys_view(g, v, t, ox, w, h);
        return footer(g, v, s, ox, w, h, info, hits);
    }
    let top = 12.0;
    let right = ox + w - P;
    // Страницы «Профиль» и «Мои репозитории» — про вас, остальные — про организацию.
    let personal = !v.settings && v.page >= 4;
    let me = s.me.clone().unwrap_or_default();
    let (org, org_avatar) = if personal {
        (if me.login.is_empty() { "GitHub".to_string() } else { me.login.clone() }, me.avatar.clone())
    } else {
        (if s.org.is_empty() { "GitHub".to_string() } else { s.org.clone() }, s.org_avatar.clone())
    };
    let org = org.as_str();
    g.avatar(&org_avatar, s.avatars.get(&org_avatar), ox + P + 11.0, top + 14.0, 11.0, org);
    let tx = ox + P + 30.0;
    let tw = g.measure(org, Font::Title) + 2.0;
    g.text(org, Font::Title, Rect::new(tx, top, tw, 28.0), rgb(WHITE, 1.0));

    let year: u64 = s.weeks.iter().rev().take(52).map(|(_, d)| d.iter().map(|&n| n as u64).sum::<u64>()).sum();
    let cap = if v.settings {
        "Настройки".to_string()
    } else {
        match v.page {
            0 => "CI/CD".to_string(),
            1 => "Коммиты".to_string(),
            2 => format!("{} {} за год", group(year), plural(year as i64, "коммит", "коммита", "коммитов")),
            4 => "Профиль".to_string(),
            5 => "Мои репозитории".to_string(),
            _ if s.runs.iter().any(|r| r.state.active()) => "Идёт сборка".to_string(),
            _ => "Последняя сборка".to_string(),
        }
    };
    let capw = g.measure(&cap, Font::SmallR) + 2.0;
    g.text(&cap, Font::SmallR, Rect::new(right - capw, top, capw, 28.0), rgb(GRAY, 1.0));
    let sub = if personal { me.name.clone() } else { s.tracked.join(", ") };
    let sx = tx + tw + 8.0;
    g.text(&sub, Font::Small, Rect::new(sx, top + 1.0, right - capw - 12.0 - sx, 28.0), rgb(DIM, 1.0));

    let body = Rect::new(ox + P, 48.0, w - 2.0 * P, h - 48.0 - 40.0);
    let mut info: Option<String> = None;
    match v.page {
        0 => runs_page(g, v, s, body, hits),
        1 => commits_page(g, v, s, body, hits),
        2 => info = activity_page(g, v, s, body, hits),
        4 => info = profile_page(g, v, s, body, hits),
        5 => repos_page(g, v, s, body, hits),
        _ => build_page(g, v, s, body, hits),
    }
    footer(g, v, s, ox, w, h, info, hits);
}

fn row_bg(g: &Gfx, v: &View, r: Rect) -> bool {
    let hov = r.contains(v.mouse);
    if hov {
        g.rrect(r, 10.0, rgb(0xffffff, 0.06));
    }
    hov
}

fn empty(g: &Gfx, body: Rect, text: &str) {
    g.text(text, Font::SmallC, body, rgb(GRAY, 1.0));
}

fn run_icon(g: &Gfx, st: RunState, cx: f32, cy: f32, r: f32, t: f32) {
    let col = state_color(st);
    let ink = rgb(0x0b0b0d, 1.0);
    match st {
        RunState::Success => {
            g.circle(cx, cy, r, col);
            g.polyline(&[(cx - r * 0.42, cy + r * 0.02), (cx - r * 0.12, cy + r * 0.32), (cx + r * 0.42, cy - r * 0.28)], ink, 1.7);
        }
        RunState::Failure => {
            g.circle(cx, cy, r, col);
            let k = r * 0.32;
            g.line(cx - k, cy - k, cx + k, cy + k, ink, 1.7);
            g.line(cx - k, cy + k, cx + k, cy - k, ink, 1.7);
        }
        RunState::Running => {
            g.ring(cx, cy, r - 1.0, col.a(0.25), 2.0);
            let a = t * 5.0;
            g.arc(cx, cy, r - 1.0, a, a + 1.9, col, 2.0);
        }
        RunState::Queued => {
            g.ring(cx, cy, r - 1.0, col, 1.6);
            g.circle(cx, cy, 2.0, col);
        }
        _ => {
            g.ring(cx, cy, r - 1.0, col, 1.6);
            g.line(cx - r * 0.35, cy, cx + r * 0.35, cy, col, 1.6);
        }
    }
}

fn runs_page(g: &Gfx, v: &View, s: &Snapshot, body: Rect, hits: &mut Vec<Hit>) {
    if s.runs.is_empty() {
        return empty(g, body, if s.loaded { "Прогонов пока нет" } else { "Загрузка…" });
    }
    let rh = 36.0;
    let multi = s.tracked.len() > 1;
    for (i, r) in s.runs.iter().take((body.h / rh) as usize).enumerate() {
        let y = body.y + i as f32 * rh;
        let row = Rect::new(body.x - 8.0, y, body.w + 16.0, rh - 2.0);
        row_bg(g, v, row);
        hits.push(Hit { r: row, act: Act::Url(r.url.clone()) });
        run_icon(g, r.state, body.x + 9.0, y + 17.0, 8.0, v.t);

        let tx = body.x + 28.0;
        let colw = 130.0;
        let tw = body.x + body.w - colw - 12.0 - tx;
        let name_w = (g.measure(&r.workflow, Font::Bold) + 2.0).min(tw);
        g.text(&r.workflow, Font::Bold, Rect::new(tx, y + 2.0, name_w, 17.0), rgb(WHITE, 1.0));
        g.text(&format!("#{}", r.number), Font::Small, Rect::new(tx + name_w + 5.0, y + 2.0, (tw - name_w - 5.0).max(0.0), 17.0), rgb(DIM, 1.0));
        g.text(&r.title, Font::Small, Rect::new(tx, y + 18.0, tw, 15.0), rgb(GRAY, 1.0));

        let rx = body.x + body.w - colw;
        g.text(&state_text(r, v.now), Font::BoldR, Rect::new(rx, y + 2.0, colw, 17.0), state_color(r.state));
        let when = if r.state.active() { ago(v.now - r.started) } else { format!("{} · {}", dur(r.updated - r.started), ago(v.now - r.updated)) };
        let place = if multi { r.repo.as_str() } else { r.branch.as_str() };
        g.text(&format!("{place} · {when}"), Font::SmallR, Rect::new(rx - 40.0, y + 18.0, colw + 40.0, 15.0), rgb(DIM, 1.0));
    }
}

fn commits_page(g: &mut Gfx, v: &View, s: &Snapshot, body: Rect, hits: &mut Vec<Hit>) {
    if s.commits.is_empty() {
        return empty(g, body, if s.loaded { "Коммитов нет" } else { "Загрузка…" });
    }
    let rh = 36.0;
    let multi = s.tracked.len() > 1;
    for (i, cm) in s.commits.iter().take((body.h / rh) as usize).enumerate() {
        let y = body.y + i as f32 * rh;
        let row = Rect::new(body.x - 8.0, y, body.w + 16.0, rh - 2.0);
        row_bg(g, v, row);
        hits.push(Hit { r: row, act: Act::Url(cm.url.clone()) });
        g.avatar(&cm.avatar, s.avatars.get(&cm.avatar), body.x + 10.0, y + 17.0, 10.0, &cm.author);
        let tx = body.x + 28.0;
        let tw = body.w - 28.0 - 70.0;
        g.text(&cm.message, Font::Body, Rect::new(tx, y + 2.0, tw, 17.0), rgb(WHITE, 1.0));
        let sha: String = cm.sha.chars().take(7).collect();
        let meta = if multi { format!("{} · {} · {}", cm.author, sha, cm.repo) } else { format!("{} · {}", cm.author, sha) };
        g.text(&meta, Font::Small, Rect::new(tx, y + 18.0, tw, 15.0), rgb(GRAY, 1.0));
        g.text(&ago(v.now - cm.date), Font::SmallR, Rect::new(body.x + body.w - 70.0, y + 2.0, 70.0, 17.0), rgb(GRAY, 1.0));
    }
}

/// Сетка за 52 недели в `area`: месяцы сверху, клетки по дням. Возвращает подсказку, недели и максимум.
fn grid(g: &Gfx, v: &View, src: &[(i64, [u32; 7])], area: Rect, words: [&str; 3], hits: &mut Vec<Hit>) -> (Option<String>, Vec<(i64, [u32; 7])>, f32, f32) {
    let today = v.now.div_euclid(86400);
    // Неделя начинается в воскресенье (как у GitHub): 1970-01-01 — четверг.
    let this_week = today - (today + 4).rem_euclid(7);
    let counts: std::collections::HashMap<i64, [u32; 7]> = src.iter().map(|(w, d)| (w.div_euclid(86400), *d)).collect();
    let weeks: Vec<(i64, [u32; 7])> = (0..52).rev().map(|k| {
        let wd = this_week - k * 7;
        (wd, counts.get(&wd).copied().unwrap_or_default())
    }).collect();
    let max = weeks.iter().flat_map(|(_, d)| d.iter()).copied().max().unwrap_or(0).max(1) as f32;
    let step = (area.w / 52.0).min((area.h - 16.0) / 7.0);
    let cell = step - 2.2;
    let x0 = area.x + (area.w - step * 52.0) / 2.0;
    let gy = area.y + 16.0;
    let mut tip = None;
    let mut last_month = -1;
    for (i, (wd, days)) in weeks.iter().enumerate() {
        let gx = x0 + i as f32 * step;
        let (_, m, d) = civil_from_days(*wd);
        if m != last_month && d <= 7 && i < 50 {
            g.text(MONTHS[(m - 1) as usize], Font::Tiny, Rect::new(gx, area.y, 40.0, 13.0), rgb(GRAY, 1.0));
        }
        last_month = m;
        for (j, n) in days.iter().enumerate() {
            let day = wd + j as i64;
            if day > today {
                continue;
            }
            let r = Rect::new(gx, gy + j as f32 * step, cell, cell);
            g.rrect(r, 2.0, heat(*n, max));
            if r.grow(1.0).contains(v.mouse) {
                let (_, mm, dd) = civil_from_days(day);
                tip = Some(format!("{} {} · {} {}", dd, MONTHS[(mm - 1) as usize], n, plural(*n as i64, words[0], words[1], words[2])));
                g.rrect(r.grow(1.0), 2.5, rgb(0xffffff, 0.35));
                g.rrect(r, 2.0, heat(*n, max));
            }
        }
    }
    if let Some(t) = &tip {
        hits.push(Hit { r: Rect::new(x0, gy, step * 52.0, 7.0 * step), act: Act::Info(t.clone()) });
    }
    (tip, weeks, max, gy + 7.0 * step)
}

fn heat(n: u32, max: f32) -> Col {
    if n == 0 {
        return rgb(0xffffff, 0.07);
    }
    let f = n as f32 / max;
    rgb(if f <= 0.25 { 0x0e4429 } else if f <= 0.5 { 0x006d32 } else if f <= 0.75 { 0x26a641 } else { 0x39d353 }, 1.0)
}

/// Подряд дни с активностью: сейчас и самая длинная серия.
fn streaks(weeks: &[(i64, [u32; 7])], today: i64) -> (usize, usize) {
    let mut daily: Vec<u32> = weeks.iter().flat_map(|(wd, d)| d.iter().enumerate().filter(move |(j, _)| wd + *j as i64 <= today).map(|(_, n)| *n)).collect();
    let (mut best, mut cur) = (0, 0);
    for n in &daily {
        cur = if *n > 0 { cur + 1 } else { 0 };
        best = best.max(cur);
    }
    if daily.last() == Some(&0) {
        daily.pop();
    }
    (daily.iter().rev().take_while(|n| **n > 0).count(), best)
}

/// Сетка коммитов организации за год; возвращает подсказку по клетке под мышью.
fn activity_page(g: &Gfx, v: &View, s: &Snapshot, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    if s.weeks.is_empty() {
        empty(g, body, if s.loaded { "GitHub считает активность…" } else { "Загрузка…" });
        return None;
    }
    let area = Rect::new(body.x, body.y, body.w, 16.0 + 7.0 * (body.w / 52.0));
    let (tip, weeks, max, bottom) = grid(g, v, &s.weeks, area, ["коммит", "коммита", "коммитов"], hits);
    let (now_streak, best) = streaks(&weeks, v.now.div_euclid(86400));
    let sy = bottom + 6.0;
    let line = format!(
        "Серия сейчас {} {} · самая длинная {} {}",
        now_streak,
        plural(now_streak as i64, "день", "дня", "дней"),
        best,
        plural(best as i64, "день", "дня", "дней")
    );
    g.text(&line, Font::Small, Rect::new(body.x, sy, body.w - 130.0, 16.0), rgb(GRAY, 1.0));
    let lx = body.x + body.w - 4.0 * 11.0 - 36.0;
    g.text("меньше", Font::Tiny, Rect::new(lx - 40.0, sy, 38.0, 16.0), rgb(DIM, 1.0));
    for (k, n) in [0u32, (max * 0.25) as u32 + 1, (max * 0.6) as u32 + 1, max as u32].iter().enumerate() {
        g.rrect(Rect::new(lx + k as f32 * 11.0, sy + 3.5, 9.0, 9.0), 2.0, heat(*n, max));
    }
    g.text("больше", Font::Tiny, Rect::new(lx + 4.0 * 11.0 + 2.0, sy, 40.0, 16.0), rgb(DIM, 1.0));
    tip
}

/// «Профиль»: вы на GitHub — имя, цифры и календарь вкладов за год (как на github.com).
fn profile_page(g: &mut Gfx, v: &View, s: &Snapshot, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let Some(p) = &s.me else {
        empty(g, body, "Загрузка профиля…");
        return None;
    };
    let top = Rect::new(body.x - 8.0, body.y - 4.0, body.w + 16.0, 50.0);
    row_bg(g, v, top);
    hits.push(Hit { r: top, act: Act::Url(p.url.clone()) });
    g.avatar(&p.avatar, s.avatars.get(&p.avatar), body.x + 21.0, body.y + 21.0, 21.0, &p.login);
    let tx = body.x + 54.0;
    let name = if p.name.is_empty() { p.login.as_str() } else { p.name.as_str() };
    let (y0, _, _) = civil_from_days(p.created.div_euclid(86400));
    g.text(name, Font::Title, Rect::new(tx, body.y - 1.0, 230.0, 22.0), rgb(WHITE, 1.0));
    let line = if p.created > 0 { format!("@{} · на GitHub с {} года", p.login, y0) } else { format!("@{}", p.login) };
    g.text(&line, Font::Small, Rect::new(tx, body.y + 20.0, 230.0, 16.0), rgb(GRAY, 1.0));
    if !p.bio.is_empty() {
        g.text(&p.bio, Font::Tiny, Rect::new(tx, body.y + 34.0, 230.0, 13.0), rgb(DIM, 1.0));
    }
    // Цифры справа: репозитории, подписчики, вклад за год.
    let stats = [(p.repos, "репозитории"), (p.followers, "подписчики"), (p.year, "вклад за год")];
    let colw = 82.0;
    for (i, (n, label)) in stats.iter().rev().enumerate() {
        let x = body.x + body.w - (i as f32 + 1.0) * colw;
        g.text(&group(*n), Font::BoldC, Rect::new(x, body.y + 2.0, colw, 20.0), rgb(WHITE, 1.0));
        g.text(label, Font::SmallC, Rect::new(x, body.y + 21.0, colw, 15.0), rgb(DIM, 1.0));
    }
    if s.contrib.is_empty() {
        g.text("Календарь вкладов загружается…", Font::Small, Rect::new(body.x, body.y + 64.0, body.w, 16.0), rgb(DIM, 1.0));
        return None;
    }
    let area = Rect::new(body.x, body.y + 52.0, body.w, body.h - 52.0);
    let (tip, weeks, _, _) = grid(g, v, &s.contrib, area, ["вклад", "вклада", "вкладов"], hits);
    let (now_streak, best) = streaks(&weeks, v.now.div_euclid(86400));
    tip.or_else(|| Some(format!("Серия {} {} · рекорд {} {}", now_streak, plural(now_streak as i64, "день", "дня", "дней"), best, plural(best as i64, "день", "дня", "дней"))))
}

fn lang_color(lang: &str) -> u32 {
    match lang {
        "Rust" => 0xdea584,
        "TypeScript" => 0x3178c6,
        "JavaScript" => 0xf1e05a,
        "Python" => 0x3572a5,
        "Go" => 0x00add8,
        "C#" => 0x178600,
        "C++" => 0xf34b7d,
        "C" => 0x555555,
        "HTML" => 0xe34c26,
        "CSS" | "SCSS" => 0x563d7c,
        "Kotlin" => 0xa97bff,
        "Swift" => 0xf05138,
        "Java" => 0xb07219,
        "Shell" | "PowerShell" => 0x89e051,
        "Dart" => 0x00b4ab,
        "Vue" => 0x41b883,
        "PHP" => 0x4f5d95,
        _ => 0x8b949e,
    }
}

/// «Мои репозитории»: карточки свежих репозиториев, где вы владелец (вместе с личными приватными).
fn repos_page(g: &Gfx, v: &View, s: &Snapshot, body: Rect, hits: &mut Vec<Hit>) {
    if s.my_repos.is_empty() {
        return empty(g, body, if s.me.is_some() { "Своих репозиториев нет" } else { "Загрузка…" });
    }
    let gap = 8.0;
    let cw = (body.w - gap) / 2.0;
    let ch = 44.0;
    for (i, r) in s.my_repos.iter().take(6).enumerate() {
        let (col, row) = ((i % 2) as f32, (i / 2) as f32);
        let card = Rect::new(body.x + col * (cw + gap), body.y + row * (ch + 6.0), cw, ch);
        let hov = card.contains(v.mouse);
        g.rrect(card, 10.0, rgb(0xffffff, if hov { 0.10 } else { 0.045 }));
        hits.push(Hit { r: card, act: Act::Url(r.url.clone()) });
        let cx = card.x + 16.0;
        match r.ci {
            Some(st) => run_icon(g, st, cx, card.y + 15.0, 6.0, v.t),
            None => g.circle(cx, card.y + 15.0, 4.5, rgb(lang_color(&r.lang), 1.0)),
        }
        let tx = card.x + 30.0;
        let tw = card.w - 38.0;
        let nw = (g.measure(&r.name, Font::Bold) + 2.0).min(tw - 20.0);
        g.text(&r.name, Font::Bold, Rect::new(tx, card.y + 6.0, nw, 18.0), rgb(WHITE, 1.0));
        if r.private {
            g.text("\u{E72E}", Font::Icon, Rect::new(tx + nw + 2.0, card.y + 6.0, 16.0, 18.0), rgb(GRAY, 0.9));
        }
        let mut meta = Vec::new();
        if !r.lang.is_empty() {
            meta.push(r.lang.clone());
        }
        if r.stars > 0 {
            meta.push(format!("★ {}", r.stars));
        }
        if r.fork {
            meta.push("форк".into());
        }
        meta.push(ago(v.now - r.pushed));
        g.text(&meta.join(" · "), Font::Small, Rect::new(tx, card.y + 24.0, tw, 15.0), rgb(DIM, 1.0));
    }
}

/// «Кармашек»: углубление в чёлке, куда бросают файл; подсветка тянется за курсором.
/// Файл — две половины: «На полку» и «В Telegram»; текст и ссылки — только на полку.
fn drop_view(g: &mut Gfx, v: &View, ox: f32, w: f32, h: f32) {
    let Some(d) = &v.drop else { return };
    let pocket = Rect::new(ox + 12.0, 8.0, w - 24.0, h - 20.0);
    let hot = d.stage == DropStage::Hover;
    let split = hot && v.ex.tg_ok && !v.ex.drop_text;
    let accent = if !split || v.ex.drop_left { 0xd29922 } else { TG };
    g.grad_rrect(pocket, 18.0, rgb(0x000000, 0.95), rgb(if accent == TG { 0x0c1820 } else { 0x1d160a }, 1.0));
    if hot {
        g.clip(pocket);
        g.spot(d.cx.clamp(pocket.x, pocket.x + pocket.w), d.cy.clamp(pocket.y, pocket.y + pocket.h), 110.0, rgb(accent, 0.30));
        g.unclip();
    }
    g.inset_shadow(pocket, 18.0, 13.0, 0.9);
    if split {
        let half = pocket.w / 2.0;
        for (k, (glyph, title, col)) in [("\u{E7B8}", "На полку", 0xd29922u32), ("\u{E724}", "В Telegram", TG)].into_iter().enumerate() {
            let r = Rect::new(pocket.x + k as f32 * half + 6.0, pocket.y + 6.0, half - 12.0, pocket.h - 12.0);
            let on = (k == 0) == v.ex.drop_left;
            g.rrect_stroke(r, 14.0, rgb(col, if on { 0.75 } else { 0.18 }), 1.2, on);
            let cy = r.y + r.h / 2.0 - 10.0;
            let rad = if on { 16.0 + 1.2 * (v.t * 4.0).sin() } else { 14.0 };
            g.circle(r.x + r.w / 2.0, cy, rad, rgb(col, if on { 0.95 } else { 0.3 }));
            g.text(glyph, Font::IconL, Rect::new(r.x + r.w / 2.0 - 16.0, cy - 16.0, 32.0, 32.0), rgb(0xffffff, if on { 1.0 } else { 0.6 }));
            g.text(title, Font::BoldC, Rect::new(r.x, cy + 18.0, r.w, 20.0), rgb(WHITE, if on { 1.0 } else { 0.5 }));
        }
        return;
    }
    g.rrect_stroke(pocket.grow(-1.5), 16.5, rgb(accent, if hot { 0.6 } else { 0.22 }), 1.2, hot);
    let cy = pocket.y + pocket.h / 2.0;
    let ix = pocket.x + 36.0;
    let (ring, glyph, title, sub) = match &d.stage {
        DropStage::Hover => (rgb(accent, 0.95), "\u{E7B8}", "Отпустите — положу на полку".to_string(), d.names.clone()),
        DropStage::Sending => (rgb(TG, 0.35), "", "Открываю Telegram…".to_string(), d.names.clone()),
        DropStage::Pick => (rgb(0x3fb950, 0.95), "\u{E73E}", "Выберите чат, кому скинуть".to_string(), d.names.clone()),
        DropStage::Shelved => (rgb(0x3fb950, 0.95), "\u{E73E}", "На полке".to_string(), d.names.clone()),
        DropStage::Failed(e) => (rgb(0xff7b72, 0.95), "\u{E711}", "Не получилось".to_string(), e.clone()),
    };
    if d.stage == DropStage::Sending {
        g.ring(ix, cy, 16.0, rgb(TG, 0.25), 2.4);
        let a0 = v.t * 5.0;
        g.arc(ix, cy, 16.0, a0, a0 + 1.9, rgb(TG, 1.0), 2.4);
    } else {
        let r = if hot { 17.0 + 1.2 * (v.t * 4.0).sin() } else { 17.0 };
        g.circle(ix, cy, r, ring);
        g.text(glyph, Font::IconL, Rect::new(ix - 17.0, cy - 17.0, 34.0, 34.0), rgb(0xffffff, 1.0));
    }
    let tx = ix + 30.0;
    let tw = pocket.x + pocket.w - 14.0 - tx;
    g.text(&title, Font::Bold, Rect::new(tx, cy - 19.0, tw, 20.0), rgb(WHITE, 1.0));
    g.text(&sub, Font::Small, Rect::new(tx, cy + 1.0, tw, 17.0), rgb(GRAY, 1.0));
}

pub struct Prog {
    /// Доля 0..1; None — сколько ещё, неизвестно (бегущий отрезок).
    pub frac: Option<f32>,
    pub left: String,
    pub right: String,
}

fn span(secs: i64) -> String {
    if secs < 60 {
        format!("{secs} с")
    } else {
        format!("{} мин", (secs + 30) / 60)
    }
}

/// Прогресс прогона: по времени относительно обычных успешных прогонов и по шагам job'ов.
pub fn progress(r: &Run, s: &Snapshot, now: i64) -> Prog {
    let jobs = s.jobs.get(&r.id);
    let (done, total) = jobs.map(|js| js.iter().fold((0, 0), |(d, t), j| (d + j.done, t + j.total))).unwrap_or((0, 0));
    let typical = s.typical.get(&typical_key(r)).copied().filter(|t| *t > 0);
    let elapsed = now - r.started;
    let steps = if total > 0 { format!("шаг {} из {}", (done + 1).min(total), total) } else { String::new() };
    let join = |a: String, b: String| [a, b].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    match r.state {
        RunState::Running => {
            let by_steps = if total > 0 { done as f32 / total as f32 } else { 0.0 };
            let frac = match typical {
                // Шаги неравные (тесты идут дольше всего), поэтому при известной длительности — по времени.
                Some(t) => Some((elapsed as f32 / t as f32).min(0.97)),
                None if total > 0 => Some(by_steps.min(0.97)),
                None => None,
            };
            let left = jobs
                .and_then(|js| js.iter().find(|j| j.state == RunState::Running))
                .map(|j| if j.step.is_empty() { j.name.clone() } else { format!("{} › {}", j.name, j.step) })
                .unwrap_or_else(|| "запускается…".into());
            let eta = match typical {
                Some(t) if t - elapsed > 30 => format!("осталось ~{}", span(t - elapsed)),
                Some(t) if t - elapsed > -30 => "почти готово".into(),
                Some(t) => format!("дольше обычного на {}", span(elapsed - t)),
                None => String::new(),
            };
            Prog { frac, left, right: join(steps, eta) }
        }
        RunState::Queued => Prog { frac: Some(0.0), left: "ждёт свободного раннера".into(), right: format!("в очереди {}", dur(now - r.created)) },
        RunState::Failure => {
            let left = jobs
                .and_then(|js| js.iter().find(|j| j.state == RunState::Failure))
                .map(|j| if j.failed_step.is_empty() { format!("упал: {}", j.name) } else { format!("упал: {} › {}", j.name, j.failed_step) })
                .unwrap_or_else(|| "упал".into());
            let ok: u32 = jobs.map(|js| js.iter().map(|j| j.ok).sum()).unwrap_or(0);
            Prog { frac: Some(1.0), left, right: if total > 0 { format!("успешно {ok} из {total} шагов") } else { String::new() } }
        }
        RunState::Success => Prog { frac: Some(1.0), left: "все шаги пройдены".into(), right: typical.map(|t| format!("обычно ~{}", dur(t))).unwrap_or_default() },
        _ => Prog { frac: Some(1.0), left: state_text(r, now), right: String::new() },
    }
}

/// Полоса: заполнение с бегущим бликом; без оценки — бегущий отрезок.
fn bar(g: &Gfx, r: Rect, frac: Option<f32>, col: Col, t: f32, moving: bool) {
    let rad = r.h / 2.0;
    g.rrect(r, rad, rgb(0xffffff, 0.08));
    match frac {
        Some(f) if f > 0.0 => {
            let fr = Rect::new(r.x, r.y, (r.w * f.min(1.0)).max(r.h), r.h);
            g.rrect(fr, rad, col);
            if moving {
                let band = 56.0;
                let p = (t % 1.8) / 1.8;
                g.clip(fr);
                g.rrect(Rect::new(fr.x - band + p * (fr.w + band), r.y, band, r.h), rad, rgb(0xffffff, 0.22));
                g.unclip();
            }
        }
        Some(_) => {}
        None => {
            let seg = r.w * 0.28;
            let p = (t % 1.4) / 1.4;
            g.clip(r);
            g.rrect(Rect::new(r.x - seg + p * (r.w + seg), r.y, seg, r.h), rad, col);
            g.unclip();
        }
    }
}

fn run_block(g: &Gfx, v: &View, s: &Snapshot, r: &Run, body: Rect, y: f32, hits: &mut Vec<Hit>) -> f32 {
    let (x, w) = (body.x, body.w);
    let col = state_color(r.state);
    let row = Rect::new(x - 8.0, y - 3.0, w + 16.0, 58.0);
    row_bg(g, v, row);
    hits.push(Hit { r: row, act: Act::Url(r.url.clone()) });

    run_icon(g, r.state, x + 8.0, y + 9.0, 7.5, v.t);
    let name = format!("{} #{}", r.workflow, r.number);
    let nw = g.measure(&name, Font::Bold) + 2.0;
    g.text(&name, Font::Bold, Rect::new(x + 22.0, y, nw, 18.0), rgb(WHITE, 1.0));
    let rightw = 90.0;
    let time = if r.state.active() { dur(v.now - r.started) } else { dur(r.updated - r.started) };
    g.text(&time, Font::BoldR, Rect::new(x + w - rightw, y, rightw, 18.0), if r.state.active() { col } else { rgb(GRAY, 1.0) });
    let sx = x + 22.0 + nw + 6.0;
    g.text(&format!("{} · {}", r.branch, r.title), Font::Small, Rect::new(sx, y, x + w - rightw - 8.0 - sx, 18.0), rgb(DIM, 1.0));

    let p = progress(r, s, v.now);
    bar(g, Rect::new(x, y + 24.0, w, 8.0), p.frac, col, v.t, r.state == RunState::Running);
    let rw = g.measure(&p.right, Font::SmallR) + 4.0;
    g.text(&p.right, Font::SmallR, Rect::new(x + w - rw, y + 36.0, rw, 16.0), rgb(GRAY, 1.0));
    let lc = if r.state == RunState::Failure { rgb(0xff7b72, 1.0) } else { rgb(WHITE, 0.85) };
    g.text(&p.left, Font::Small, Rect::new(x, y + 36.0, w - rw - 10.0, 16.0), lc);
    56.0
}

/// «Сборка»: идущие прогоны с полосой (до двух); если ничего не идёт — последний, с job'ами.
fn build_page(g: &Gfx, v: &View, s: &Snapshot, body: Rect, hits: &mut Vec<Hit>) {
    let active: Vec<&Run> = s.runs.iter().filter(|r| r.state.active()).take(2).collect();
    let list: Vec<&Run> = if active.is_empty() { headline(&s.runs).into_iter().collect() } else { active };
    if list.is_empty() {
        return empty(g, body, if s.loaded { "Сборок пока не было" } else { "Загрузка…" });
    }
    let mut y = body.y + 3.0;
    for r in &list {
        y += run_block(g, v, s, r, body, y, hits) + 10.0;
    }
    if list.len() > 1 {
        return;
    }
    let r = list[0];
    let Some(jobs) = s.jobs.get(&r.id) else { return };
    let rh = 19.0;
    let fit = ((body.y + body.h - y) / rh).max(0.0) as usize;
    for (i, j) in jobs.iter().take(fit).enumerate() {
        let jy = y + i as f32 * rh;
        // Если прогон закончился, а job в старых данных «идёт» — не тикаем и не крутимся.
        let stale = !r.state.active() && j.state.active();
        run_icon(g, if stale { RunState::Unknown } else { j.state }, body.x + 8.0, jy + rh / 2.0, 5.5, v.t);
        g.text(&j.name, Font::Small, Rect::new(body.x + 20.0, jy, body.w - 150.0, rh), rgb(WHITE, 0.85));
        let took = match (j.started, j.completed) {
            _ if stale => "—".into(),
            (a, b) if a > 0 && b >= a => dur(b - a),
            (a, _) if a > 0 => dur(v.now - a),
            _ => "ждёт".into(),
        };
        let info = if j.state == RunState::Running && j.total > 0 { format!("{}/{} · {}", j.done, j.total, took) } else { took };
        g.text(&info, Font::SmallR, Rect::new(body.x + body.w - 140.0, jy, 140.0, rh), rgb(GRAY, 1.0));
    }
}

fn switch(g: &Gfx, x: f32, cy: f32, on: bool) {
    let r = Rect::new(x, cy - 8.0, 30.0, 16.0);
    g.rrect(r, 8.0, if on { rgb(0x30d158, 1.0) } else { rgb(0xffffff, 0.18) });
    g.circle(if on { x + 22.0 } else { x + 8.0 }, cy, 6.0, rgb(0xffffff, 1.0));
}

fn chip(g: &Gfx, v: &View, r: Rect, label: &str, on: bool) -> bool {
    let hov = r.contains(v.mouse);
    g.rrect(r, r.h / 2.0, if on { rgb(0xd97757, if hov { 0.6 } else { 0.45 }) } else { rgb(0xffffff, if hov { 0.14 } else { 0.07 }) });
    g.text(label, Font::SmallC, r, if on { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
    hov
}

/// «Спросить Claude»: разговор пузырями, список чатов, поле ввода внизу как в мессенджере.
#[allow(clippy::too_many_arguments)]
fn ask_view(g: &mut Gfx, v: &View, c: &Config, a: &Ask, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) {
    let top = 12.0;
    let right = ox + w - P;
    // Шапка: список чатов, заголовок, модель, «Новый чат».
    let lb = Rect::new(ox + P - 6.0, top + 1.0, 28.0, 26.0);
    let hov = lb.contains(v.mouse);
    if hov || a.list {
        g.rrect(lb, 8.0, rgb(0xffffff, if a.list { 0.16 } else { 0.08 }));
    }
    g.text("\u{E8FD}", Font::Icon, lb, rgb(WHITE, if hov || a.list { 1.0 } else { 0.75 }));
    hits.push(Hit { r: lb, act: Act::AskList });
    let title = if a.list { "Чаты" } else { "Claude" };
    g.text(title, Font::Title, Rect::new(ox + P + 28.0, top, 90.0, 28.0), rgb(WHITE, 1.0));

    let nl = "Новый чат";
    let nw = g.measure(nl, Font::Small) + 34.0;
    let nb = Rect::new(right - nw, top + 3.0, nw, 22.0);
    let hov = nb.contains(v.mouse);
    g.rrect(nb, 11.0, rgb(0xd97757, if hov { 0.55 } else { 0.32 }));
    g.text("\u{E710}", Font::Icon, Rect::new(nb.x + 6.0, nb.y, 16.0, 22.0), rgb(WHITE, 1.0));
    g.text(nl, Font::Small, Rect::new(nb.x + 24.0, nb.y + 1.0, nw - 26.0, 20.0), rgb(WHITE, 1.0));
    hits.push(Hit { r: nb, act: Act::AskReset });
    let mut x = nb.x - 10.0;
    for (key, label) in MODELS.iter().rev() {
        let cw = g.measure(label, Font::Small) + 22.0;
        x -= cw;
        let r = Rect::new(x, top + 3.0, cw, 22.0);
        chip(g, v, r, label, c.ask_model == *key);
        hits.push(Hit { r, act: Act::Model(key.to_string()) });
        x -= 6.0;
    }

    // Поле ввода внизу: растёт до четырёх строк.
    let text = a.input.text();
    let fw = w - 2.0 * P - 28.0 - 44.0;
    let th = g.field_height(&text, fw).min(76.0);
    let ih = th + 16.0;
    let fy = h - 20.0;
    let ib = Rect::new(ox + P, fy - 16.0 - ih, w - 2.0 * P, ih);
    let focus = v.focus && !a.list;
    g.rrect(ib, 14.0, rgb(0xffffff, if focus { 0.09 } else { 0.06 }));
    if focus {
        g.rrect_stroke(ib.grow(-0.5), 13.5, rgb(0xd97757, 0.55), 1.0, false);
    }
    hits.push(Hit { r: ib, act: Act::AskFocus });
    let tr = Rect::new(ib.x + 14.0, ib.y + 8.0, fw, th);
    if text.is_empty() {
        let hint = if a.running { "Claude отвечает…" } else { "Спросите Claude… Enter — отправить, Shift+Enter — новая строка" };
        g.text(hint, Font::Body, Rect::new(tr.x, tr.y, tr.w, 19.0), rgb(DIM, 1.0));
    }
    let full_h = g.field_height(&text, fw);
    let dy = if full_h > th { (g.field_caret_y(&text, fw, a.input.caret) - (th - 19.0)).clamp(0.0, full_h - th) } else { 0.0 };
    let blink = focus && (v.t * 2.0) as i64 % 2 == 0;
    g.field(&text, tr, dy, a.input.caret, a.input.selection(), blink, rgb(WHITE, 1.0));
    v.field.set(Some((tr, dy)));
    // Отправить / остановить.
    let btn = Rect::new(ib.x + ib.w - 34.0, ib.y + ib.h - 32.0, 26.0, 26.0);
    let (bx, by) = (btn.x + 13.0, btn.y + 13.0);
    let hov = btn.contains(v.mouse);
    if a.running {
        g.circle(bx, by, 13.0, rgb(0xffffff, if hov { 0.25 } else { 0.15 }));
        g.rrect(Rect::new(bx - 4.5, by - 4.5, 9.0, 9.0), 2.0, rgb(WHITE, 1.0));
        hits.push(Hit { r: btn, act: Act::AskStop });
    } else {
        let on = !text.trim().is_empty();
        g.circle(bx, by, if hov && on { 14.0 } else { 13.0 }, if on { rgb(0xd97757, if hov { 1.0 } else { 0.9 }) } else { rgb(0xffffff, 0.08) });
        g.polyline(&[(bx - 4.5, by + 0.5), (bx, by - 4.0), (bx + 4.5, by + 0.5)], rgb(WHITE, if on { 1.0 } else { 0.4 }), 1.7);
        g.line(bx, by - 3.5, bx, by + 5.0, rgb(WHITE, if on { 1.0 } else { 0.4 }), 1.7);
        if on {
            hits.push(Hit { r: btn, act: Act::AskSend });
        }
    }

    let area = Rect::new(ox + P, 46.0, w - 2.0 * P - 8.0, ib.y - 8.0 - 46.0);
    if a.list {
        chats_list(g, v, a, area, hits);
    } else if a.turns.is_empty() {
        // Пусто: приветствие и подсказки — щелчок вписывает пример в поле.
        let cy = area.y + area.h / 2.0 - 30.0;
        g.circle(ox + w / 2.0, cy, 18.0, rgb(0xd97757, 0.25));
        g.text("\u{E8F2}", Font::IconL, Rect::new(ox + w / 2.0 - 18.0, cy - 18.0, 36.0, 36.0), rgb(0xd97757, 1.0));
        g.text("Спросите что угодно — или попросите сделать файл", Font::SmallC, Rect::new(ox, cy + 22.0, w, 18.0), rgb(GRAY, 1.0));
        let tips = ["Создай на рабочем столе папку «Скрипты»", "Объясни, что такое ETag", "Напиши PowerShell, который чистит Temp"];
        let mut tx = ox + P;
        let ty = cy + 48.0;
        let total: f32 = tips.iter().map(|t| g.measure(t, Font::Small) + 22.0).sum::<f32>() + 16.0;
        tx += ((w - 2.0 * P) - total).max(0.0) / 2.0;
        for t in tips {
            let tw = g.measure(t, Font::Small) + 22.0;
            let r = Rect::new(tx, ty, tw, 24.0);
            let hov = r.contains(v.mouse);
            g.rrect(r, 12.0, rgb(0xffffff, if hov { 0.13 } else { 0.06 }));
            g.text(t, Font::SmallC, r, rgb(WHITE, if hov { 1.0 } else { 0.75 }));
            hits.push(Hit { r, act: Act::AskFill(t.to_string()) });
            tx += tw + 8.0;
        }
    } else {
        // Разговор целиком: вопросы пузырями справа, ответы с разметкой. Раскладка кэшируется.
        let doc = a.doc();
        let full = g.md_layout(&doc, area.w);
        let waiting = a.running && a.turns.last().is_some_and(|t| t.a.is_empty());
        let tail = if waiting { 34.0 } else { 6.0 };
        let max = (full + tail - area.h).max(0.0);
        v.ask_max.set(max);
        let scroll = v.ask_scroll.clamp(0.0, max);
        let fresh = a.sent_at.map(|t| t.elapsed().as_secs_f32() / 0.28).unwrap_or(1.0);
        g.md_draw(area, scroll, fresh);
        if waiting {
            // Claude «печатает»: три прыгающие точки и сколько думает.
            let y = area.y + full - scroll + 14.0;
            if y < area.y + area.h {
                for k in 0..3 {
                    let ph = v.t * 6.0 - k as f32 * 0.7;
                    let jump = (ph.sin().max(0.0)) * 4.0;
                    g.circle(area.x + 8.0 + k as f32 * 11.0, y - jump, 3.4, rgb(0xd97757, 0.55 + 0.45 * ph.sin().max(0.0)));
                }
                let el = a.started.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                g.text(&format!("думает {} с", dec1(el as f64)), Font::Small, Rect::new(area.x + 44.0, y - 9.0, 200.0, 18.0), rgb(DIM, 1.0));
            }
        }
        if max > 0.0 {
            if scroll > 1.0 {
                g.grad_rrect(Rect::new(area.x, area.y, area.w, 14.0), 0.0, rgb(0x0b0b0d, 0.9), rgb(0x0b0b0d, 0.0));
            }
            let th = (area.h * area.h / (full + tail)).max(18.0);
            let ty = area.y + (area.h - th) * (scroll / max);
            g.rrect(Rect::new(area.x + area.w + 4.0, ty, 3.0, th), 1.5, rgb(0xffffff, 0.25));
        }
    }

    // Низ: «Копировать» с анимацией и статус.
    let mut bxp = ox + P - 6.0;
    let has_answer = a.turns.iter().any(|t| !t.a.is_empty());
    if has_answer && !a.running && !a.list {
        let k = a.copied.map(|t| t.elapsed().as_secs_f32()).filter(|e| *e < 1.6);
        let (label, glyph) = if k.is_some() { ("Скопировано", "\u{E73E}") } else { ("Копировать ответ", "\u{E8C8}") };
        let bw = g.measure(label, Font::Small) + 34.0;
        let pop = k.map(|e| if e < 0.3 { (e / 0.3 * std::f32::consts::PI).sin() * 2.5 } else { 0.0 }).unwrap_or(0.0);
        let r = Rect::new(bxp, fy - 11.0, bw, 22.0).grow(pop);
        let hov = r.contains(v.mouse);
        let bg = if k.is_some() { rgb(0x3fb950, 0.35) } else { rgb(0xffffff, if hov { 0.12 } else { 0.05 }) };
        g.rrect(r, r.h / 2.0, bg);
        g.text(glyph, Font::Icon, Rect::new(r.x + 6.0, r.y, 18.0, r.h), if k.is_some() { rgb(0x56d364, 1.0) } else { rgb(GRAY, 1.0) });
        g.text(label, Font::Small, Rect::new(r.x + 25.0, r.y + 1.0, bw - 28.0, r.h - 2.0), if hov || k.is_some() { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
        hits.push(Hit { r, act: Act::AskCopy });
        bxp += bw + 8.0;
    }
    let _ = bxp;
    let model = MODELS.iter().find(|(k, _)| *k == c.ask_model).map(|(_, l)| *l).unwrap_or("Claude");
    let took = a.turns.last().and_then(|t| t.took);
    let status = match (a.running, took) {
        (true, _) => format!("{model} пишет…"),
        (false, Some(t)) => format!("{model} · ответ за {} с · {}", dec1(t as f64), v.hotkey),
        _ => format!("{} — открыть и закрыть", v.hotkey),
    };
    let sw = g.measure(&status, Font::SmallR) + 4.0;
    g.text(&status, Font::SmallR, Rect::new(right - sw, fy - 9.0, sw, 18.0), rgb(DIM, 1.0));
}

/// Список прошлых чатов: щелчок — открыть, крестик — удалить.
fn chats_list(g: &Gfx, v: &View, a: &Ask, area: Rect, hits: &mut Vec<Hit>) {
    if a.chats.is_empty() {
        return empty(g, area, "Здесь будут ваши прошлые чаты");
    }
    let rh = 38.0;
    for (i, ch) in a.chats.iter().take((area.h / rh) as usize).enumerate() {
        let y = area.y + i as f32 * rh;
        let row = Rect::new(area.x - 6.0, y, area.w + 12.0, rh - 4.0);
        let hov = row.contains(v.mouse);
        g.rrect(row, 10.0, rgb(0xffffff, if ch.id == a.chat { 0.10 } else if hov { 0.07 } else { 0.03 }));
        g.text("\u{E8BD}", Font::Icon, Rect::new(row.x + 6.0, y, 22.0, rh - 4.0), rgb(0xd97757, 0.9));
        g.text(if ch.title.is_empty() { "Без названия" } else { &ch.title }, Font::Bold, Rect::new(row.x + 32.0, y + 2.0, row.w - 80.0, 17.0), rgb(WHITE, 1.0));
        let meta = format!("{} {} · {}", ch.n, plural(ch.n as i64, "вопрос", "вопроса", "вопросов"), ago(v.now - ch.at));
        g.text(&meta, Font::Small, Rect::new(row.x + 32.0, y + 18.0, row.w - 80.0, 14.0), rgb(DIM, 1.0));
        hits.push(Hit { r: row, act: Act::AskOpen(ch.id) });
        if hov {
            let x = Rect::new(row.x + row.w - 30.0, y + 5.0, 24.0, 24.0);
            let xh = x.contains(v.mouse);
            g.circle(x.x + 12.0, x.y + 12.0, 11.0, rgb(0xffffff, if xh { 0.16 } else { 0.0 }));
            g.text("\u{E711}", Font::Icon, x, rgb(if xh { 0xff7b72 } else { GRAY }, 1.0));
            hits.push(Hit { r: x, act: Act::AskDelete(ch.id) });
        }
    }
}

/// Живой эквалайзер: четыре столбика, пока играет.
fn eq_bars(g: &Gfx, x: f32, base: f32, hmax: f32, playing: bool, t: f32, c: Col) {
    for k in 0..4 {
        let ph = k as f32 * 1.7;
        let f = if playing { 0.35 + 0.65 * (0.5 + 0.5 * (t * (5.0 + k as f32) + ph).sin()) } else { 0.25 };
        let bh = (hmax * f).max(2.0);
        g.rrect(Rect::new(x + k as f32 * 4.0, base - bh, 2.6, bh), 1.3, c);
    }
}

/// «Что играет»: большая обложка с тенью, размытый фон из неё же, название, перемотка и кнопки.
fn media_view(g: &mut Gfx, v: &View, m: &Media, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) {
    if !m.present {
        empty(g, Rect::new(ox, 30.0, w, h - 80.0), "Сейчас ничего не играет");
        g.text("Включите музыку или видео — здесь появятся название, кнопки и перемотка", Font::SmallC, Rect::new(ox, 60.0, w, h - 80.0), rgb(DIM, 1.0));
        return;
    }
    let key = format!("media:{}", m.art_rev);
    let art = Rect::new(ox + P, 18.0, 140.0, 140.0);
    // Мягкая тень под обложкой.
    for i in 0..7 {
        let k = i as f32;
        g.rrect(Rect::new(art.x - k, art.y + 4.0 - k * 0.4, art.w + 2.0 * k, art.h + 2.0 * k), 16.0 + k, rgb(0x000000, 0.06));
    }
    let accent = match g.art(&key, m.art.as_ref(), art, 14.0) {
        Some(c) => c,
        None => {
            g.grad_rrect(art, 14.0, rgb(0x8957e5, 0.55), rgb(0x2aabee, 0.35));
            g.text("\u{E8D6}", Font::IconXL, art, rgb(WHITE, 0.85));
            rgb(0x8957e5, 1.0)
        }
    };
    g.rrect_stroke(art, 14.0, rgb(0xffffff, 0.08), 1.0, false);

    let tx = art.x + art.w + 24.0;
    let tw = ox + w - P - tx;
    // Источник и живой эквалайзер.
    eq_bars(g, tx, 33.0, 10.0, m.playing, v.t, accent.a(0.95));
    let src = if m.playing { m.app.clone() } else { format!("{} · пауза", m.app) };
    g.text(&src, Font::Small, Rect::new(tx + 20.0, 22.0, tw - 20.0, 16.0), rgb(WHITE, 0.6));
    g.text(if m.title.is_empty() { "Без названия" } else { &m.title }, Font::Head, Rect::new(tx, 42.0, tw, 26.0), rgb(WHITE, 1.0));
    g.text(&m.artist, Font::Body, Rect::new(tx, 68.0, tw, 18.0), rgb(WHITE, 0.62));

    // Перемотка: полоса толще под мышью, бегунок появляется при наведении.
    let pos = m.position();
    let frac = v.seek.unwrap_or(if m.dur > 0.0 { (pos / m.dur) as f32 } else { 0.0 }).clamp(0.0, 1.0);
    let zone = Rect::new(tx - 6.0, 96.0, tw + 12.0, 22.0);
    let hov = m.can_seek && (zone.contains(v.mouse) || v.seek.is_some());
    let bh = if hov { 6.0 } else { 4.0 };
    let bar = Rect::new(tx, 107.0 - bh / 2.0, tw, bh);
    g.rrect(bar, bh / 2.0, rgb(0xffffff, 0.16));
    if m.dur > 0.0 {
        g.rrect(Rect::new(bar.x, bar.y, (bar.w * frac).max(bh), bh), bh / 2.0, rgb(WHITE, 0.95));
        if hov {
            g.circle(bar.x + bar.w * frac, bar.y + bh / 2.0, 7.0, rgb(WHITE, 1.0));
        }
        let shown = if v.seek.is_some() { frac as f64 * m.dur } else { pos };
        g.text(&dur(shown as i64), Font::Tiny, Rect::new(tx, 116.0, 80.0, 14.0), rgb(WHITE, 0.55));
        g.text(&format!("−{}", dur((m.dur - shown).max(0.0) as i64)), Font::SmallR, Rect::new(tx + tw - 80.0, 116.0, 80.0, 14.0), rgb(WHITE, 0.55));
    } else {
        g.text("прямой эфир или без длительности", Font::Tiny, Rect::new(tx, 116.0, tw, 14.0), rgb(WHITE, 0.45));
    }
    if m.can_seek {
        hits.push(Hit { r: zone, act: Act::Seek(Rect::new(tx, 105.0, tw, 4.0)) });
    }

    // Кнопки: назад, пауза/играть (крупная, с ореолом цвета обложки), дальше.
    let cy = 152.0;
    let mid = tx + tw / 2.0;
    let btns: [(f32, f32, &str, Act, bool); 3] = [
        (mid - 62.0, 17.0, "\u{E892}", Act::Prev, m.can_prev),
        (mid, 22.0, if m.playing { "\u{E769}" } else { "\u{E768}" }, Act::Toggle, true),
        (mid + 62.0, 17.0, "\u{E893}", Act::Next, m.can_next),
    ];
    for (bx, r, glyph, act, on) in btns {
        let rect = Rect::new(bx - r, cy - r, 2.0 * r, 2.0 * r);
        let hov = on && rect.contains(v.mouse);
        if act == Act::Toggle {
            g.spot(bx, cy, 40.0, accent.a(if hov { 0.45 } else { 0.3 }));
            g.circle(bx, cy, if hov { r + 1.0 } else { r }, rgb(WHITE, 1.0));
            g.text(glyph, Font::IconXL, rect, rgb(0x0b0b0d, 1.0));
        } else {
            if hov {
                g.circle(bx, cy, r, rgb(0xffffff, 0.12));
            }
            g.text(glyph, Font::IconL, rect, rgb(WHITE, if on { 0.92 } else { 0.3 }));
        }
        if on {
            hits.push(Hit { r: rect, act });
        }
    }
}

/// «Система»: лимиты Claude Code кольцами и плитки железа. Возвращает строку для подвала.
fn sys_view(g: &Gfx, v: &View, t: &Telemetry, ox: f32, w: f32, h: f32) -> Option<String> {
    let top = 12.0;
    g.text("Система", Font::Title, Rect::new(ox + P, top, 90.0, 28.0), rgb(WHITE, 1.0));
    let gname = t.gpu.as_ref().map(|g| g.name.clone()).unwrap_or_default();
    let sub = [t.cpu_name.clone(), gname].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    g.text(&sub, Font::Small, Rect::new(ox + P + 76.0, top + 1.0, w - 2.0 * P - 76.0, 28.0), rgb(DIM, 1.0));

    // Слева — Claude Code: 5 часов и неделя.
    let bx = ox + P;
    g.text("Claude Code", Font::Small, Rect::new(bx, 46.0, 200.0, 16.0), rgb(GRAY, 1.0));
    let c = t.claude.as_ref();
    // На некоторых тарифах 5-часового лимита нет — тогда одно кольцо по центру.
    let mut wins: Vec<(&str, Option<crate::sys::Window>)> = Vec::new();
    if let Some(f) = c.and_then(|c| c.five) {
        wins.push(("5 часов", Some(f)));
    }
    if c.and_then(|c| c.week).is_some() || wins.is_empty() {
        wins.push(("неделя", c.and_then(|c| c.week)));
    }
    let single = wins.len() == 1;
    for (k, (label, win)) in wins.into_iter().enumerate() {
        let cx = if single { bx + 92.0 } else { bx + 42.0 + k as f32 * 100.0 };
        let cy = 102.0;
        let pct = Claude::pct(win, v.now);
        ring(g, cx, cy, 30.0, 6.0, pct.map(|p| p / 100.0), pct.map(level_color).unwrap_or(rgb(GRAY, 1.0)));
        g.text(&pct.map(|p| format!("{}%", p.round())).unwrap_or("—".into()), Font::BoldC, Rect::new(cx - 30.0, cy - 10.0, 60.0, 20.0), rgb(WHITE, 1.0));
        g.text(label, Font::SmallC, Rect::new(cx - 46.0, cy + 36.0, 92.0, 15.0), rgb(WHITE, 0.85));
        let reset = match win {
            Some(wn) if wn.resets_at > v.now => format!("до {}", clock(wn.resets_at, v.now, v.tz)),
            Some(_) => "окно обновилось".into(),
            None => String::new(),
        };
        g.text(&reset, Font::SmallC, Rect::new(cx - 50.0, cy + 51.0, 100.0, 15.0), rgb(DIM, 1.0));
    }

    // Справа — плитки: процессор, видеокарта, память, видеопамять.
    let gx = bx + 228.0;
    let gw = ox + w - P - gx;
    let (tw, th) = ((gw - 10.0) / 2.0, 52.0);
    let gb = 1024.0 * 1024.0 * 1024.0;
    let gpu = t.gpu.as_ref();
    let net_hist: std::collections::VecDeque<f32> = v.ex.net_hist.iter().copied().collect();
    let tiles: [(&str, String, Col, String, Option<&std::collections::VecDeque<f32>>, Option<f32>); 6] = [
        (
            "Процессор",
            t.cpu_temp.map(|x| format!("{}°", x.round())).unwrap_or("—".into()),
            t.cpu_temp.map(temp_color).unwrap_or(rgb(WHITE, 1.0)),
            format!("загрузка {}%", t.cpu_load.round()),
            Some(&t.cpu_hist),
            None,
        ),
        (
            "Видеокарта",
            gpu.map(|g| format!("{}°", g.temp)).unwrap_or("—".into()),
            gpu.map(|g| temp_color(g.temp as f32)).unwrap_or(rgb(WHITE, 1.0)),
            gpu.map(|g| format!("{}% · {} Вт", g.util, g.power_w.round())).unwrap_or("нет данных NVIDIA".into()),
            gpu.map(|_| &t.gpu_hist),
            None,
        ),
        (
            "Память",
            format!("{} ГБ", dec1(t.ram_used as f64 / gb)),
            rgb(WHITE, 1.0),
            format!("из {} ГБ", dec1(t.ram_total as f64 / gb)),
            None,
            Some(t.ram_used as f32 / t.ram_total.max(1) as f32),
        ),
        (
            "Видеопамять",
            gpu.map(|g| format!("{} ГБ", dec1(g.mem_used as f64 / gb))).unwrap_or("—".into()),
            rgb(WHITE, 1.0),
            gpu.map(|g| format!("из {} ГБ", dec1(g.mem_total as f64 / gb))).unwrap_or_default(),
            None,
            gpu.map(|g| g.mem_used as f32 / g.mem_total.max(1) as f32),
        ),
        (
            "Сеть",
            v.ex.net.map(|(d, _)| rate(d)).unwrap_or("—".into()),
            rgb(WHITE, 1.0),
            v.ex.net.map(|(_, u)| format!("↑ {}", rate(u))).unwrap_or("считаю…".into()),
            (net_hist.len() > 1).then_some(&net_hist),
            None,
        ),
        (
            "Батарея",
            v.ex.battery.map(|(p, _)| format!("{p}%")).unwrap_or("—".into()),
            match v.ex.battery {
                Some((_, true)) => rgb(0x56d364, 1.0),
                Some((p, false)) if p <= 20 => rgb(0xff7b72, 1.0),
                _ => rgb(WHITE, 1.0),
            },
            match v.ex.battery {
                Some((_, true)) => "заряжается".into(),
                Some(_) => "от батареи".into(),
                None => "от сети".into(),
            },
            None,
            v.ex.battery.map(|(p, _)| p as f32 / 100.0),
        ),
    ];
    for (i, (label, value, vcol, sub, hist, frac)) in tiles.into_iter().enumerate() {
        let x = gx + (i % 2) as f32 * (tw + 10.0);
        let y = 46.0 + (i / 2) as f32 * (th + 7.0);
        g.rrect(Rect::new(x, y, tw, th), 12.0, rgb(0xffffff, 0.05));
        // Подпись слева, пояснение справа, крупное значение ниже; справа — график или полоса.
        g.text(label, Font::Small, Rect::new(x + 12.0, y + 5.0, tw * 0.5, 15.0), rgb(GRAY, 1.0));
        g.text(&sub, Font::SmallR, Rect::new(x + tw * 0.35, y + 5.0, tw * 0.65 - 12.0, 15.0), rgb(DIM, 1.0));
        g.text(&value, Font::Big, Rect::new(x + 12.0, y + 20.0, tw * 0.55, 28.0), vcol);
        if let Some(hist) = hist.filter(|h| h.len() > 1) {
            // График — справа от значения, не наезжая на него.
            let sx = (x + tw * 0.55).max(x + 12.0 + g.measure(&value, Font::Big) + 10.0);
            let (sy, sw, sh) = (y + 25.0, (x + tw - 12.0 - sx).max(20.0), 18.0);
            let n = hist.len();
            let pts: Vec<(f32, f32)> = hist.iter().enumerate().map(|(k, v)| (sx + sw * k as f32 / (n - 1) as f32, sy + sh - sh * (v / 100.0).clamp(0.0, 1.0))).collect();
            g.polyline(&pts, rgb(0x58a6ff, 0.9), 1.4);
        }
        if let Some(f) = frac {
            let r = Rect::new(x + tw * 0.55, y + 33.0, tw * 0.45 - 12.0, 5.0);
            g.rrect(r, 2.0, rgb(0xffffff, 0.12));
            g.rrect(Rect::new(r.x, r.y, (r.w * f.clamp(0.0, 1.0)).max(4.0), r.h), 2.0, level_color(f * 100.0));
        }
    }

    let _ = h;
    match (c, &t.claude_note) {
        (None, Some(n)) => Some(n.clone()),
        (None, None) => Some("лимиты появятся после первого ответа в Claude Code".into()),
        (Some(c), Some(n)) => Some(format!("лимиты на {} · {n}", clock(c.captured_at, v.now, v.tz))),
        (Some(c), None) if v.now - c.captured_at > 300 => Some(format!("лимиты на {}", clock(c.captured_at, v.now, v.tz))),
        (Some(_), None) => Some("лимиты Claude Code · обновлено только что".into()),
    }
}

#[allow(clippy::too_many_arguments)]
fn footer(g: &Gfx, v: &View, s: &Snapshot, ox: f32, w: f32, h: f32, info: Option<String>, hits: &mut Vec<Hit>) {
    let fy = h - 21.0;
    let right = ox + w - P;

    // Шестерёнка (в настройках — «назад»).
    let gear = Rect::new(right - 22.0, fy - 11.0, 22.0, 22.0);
    let hov = gear.contains(v.mouse);
    if hov || v.settings {
        g.circle(right - 11.0, fy, 11.0, rgb(0xffffff, if v.settings { 0.16 } else { 0.08 }));
    }
    let glyph = if v.settings { "\u{E72B}" } else { "\u{E713}" };
    g.text(glyph, Font::Icon, gear, if hov || v.settings { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
    hits.push(Hit { r: gear, act: Act::Settings });

    if v.settings || v.mode != Mode::Ci {
        let mut text_w = w - 2.0 * P - 40.0;
        if v.mode == Mode::Sys && !v.settings {
            let label = "Спросить Claude";
            let bw = g.measure(label, Font::Small) + 22.0;
            let r = Rect::new(right - 22.0 - 10.0 - bw, fy - 11.0, bw, 22.0);
            let hov = r.contains(v.mouse);
            g.rrect(r, 11.0, rgb(0xd97757, if hov { 0.45 } else { 0.28 }));
            g.text(label, Font::SmallC, r, rgb(WHITE, 1.0));
            hits.push(Hit { r, act: Act::Ask });
            text_w -= bw + 12.0;
        }
        if let Some(t) = &info {
            g.text(t, Font::Small, Rect::new(ox + P, fy - 9.0, text_w, 18.0), rgb(DIM, 1.0));
        }
        return;
    }

    // Точки страниц.
    let (aw, iw, gap) = (16.0, 6.0, 6.0);
    let total = aw + (PAGES as f32 - 1.0) * (iw + gap);
    let mut x = ox + w / 2.0 - total / 2.0;
    for i in 0..PAGES {
        let dw = if i == v.page { aw } else { iw };
        let r = Rect::new(x, fy - 3.0, dw, 6.0);
        g.rrect(r, 3.0, if i == v.page { rgb(WHITE, 0.9) } else { rgb(WHITE, 0.3) });
        hits.push(Hit { r: r.grow(6.0), act: Act::Page(i) });
        x += dw + gap;
    }

    let (text, col) = match (&info, &s.error) {
        (Some(t), _) => (t.clone(), rgb(WHITE, 0.9)),
        (None, Some(e)) => (e.clone(), rgb(0xff7b72, 1.0)),
        (None, None) if s.updated > 0 => (format!("обновлено {}", if v.now - s.updated < 45 { "только что".into() } else { format!("{} назад", ago(v.now - s.updated)) }), rgb(DIM, 1.0)),
        _ => (String::new(), rgb(DIM, 1.0)),
    };
    g.text(&text, Font::Small, Rect::new(ox + P, fy - 9.0, w / 2.0 - total / 2.0 - P - 8.0, 18.0), col);
}

/// «1,2 МБ/с».
fn rate(bps: f64) -> String {
    if bps >= 1_048_576.0 {
        format!("{} МБ/с", dec1(bps / 1_048_576.0))
    } else {
        format!("{} КБ/с", (bps / 1024.0).round())
    }
}

/// Вкладки слева: значки режимов, у некоторых — бейдж (ждут сессии, лежит адрес, открытые задачи).
fn rail(g: &Gfx, v: &View, c: &Config, ox: f32, h: f32, hits: &mut Vec<Hit>) {
    let x = ox + 8.0;
    let mut y = 12.0;
    let tabs: Vec<_> = TABS.iter().filter(|t| c.tab_on(t.1)).collect();
    let step = ((h - 24.0) / tabs.len().max(1) as f32).min(32.0);
    for &&(mode, _, glyph, _) in &tabs {
        let r = Rect::new(x, y, 30.0, 28.0);
        let on = v.mode == mode && !v.settings;
        let hov = r.contains(v.mouse);
        if on || hov {
            g.rrect(r, 9.0, rgb(0xffffff, if on { 0.14 } else { 0.07 }));
        }
        g.text(glyph, Font::Icon, r, rgb(WHITE, if on { 1.0 } else if hov { 0.85 } else { 0.5 }));
        let badge = match mode {
            Mode::Claude => v.ex.sessions.iter().any(|s| s.state == 1).then_some(0xd29922).or(v.ex.sessions.iter().any(|s| s.state == 0).then_some(0xd97757)),
            Mode::Pulse => v.ex.health.iter().any(|c| c.up == Some(false)).then_some(0xf85149),
            Mode::Pocket => (v.ex.pocket.open_tasks() > 0).then_some(0x58a6ff),
            Mode::Media => None,
            _ => None,
        };
        if let Some(col) = badge {
            g.circle(r.x + r.w - 5.0, r.y + 5.0, 3.5, rgb(col, 1.0));
        }
        hits.push(Hit { r, act: Act::Tab(mode) });
        y += step;
    }
    g.line(ox + RAIL - 0.5, 14.0, ox + RAIL - 0.5, h - 14.0, rgb(0xffffff, 0.06), 1.0);
}

/// «Живой остров» в свёрнутой чёлке: значок, заголовок, полоса или значение.
fn island_view(g: &Gfx, v: &View, i: &IslandView, ox: f32, w: f32, h: f32) {
    let cy = h / 2.0;
    let ix = ox + 22.0;
    g.circle(ix, cy, 12.0, rgb(i.color, 0.22));
    g.text(&i.icon, Font::Icon, Rect::new(ix - 12.0, cy - 12.0, 24.0, 24.0), rgb(i.color, 1.0));
    let tx = ix + 20.0;
    let right = ox + w - 16.0;
    let vw = if i.value.is_empty() { 0.0 } else { g.measure(&i.value, Font::BoldR) + 6.0 };
    match i.bar {
        Some(f) => {
            let tw = g.measure(&i.title, Font::Bold) + 4.0;
            g.text(&i.title, Font::Bold, Rect::new(tx, 0.0, tw, h), rgb(WHITE, 1.0));
            let bx = tx + tw + 10.0;
            let bw = (right - vw - 8.0 - bx).max(40.0);
            g.rrect(Rect::new(bx, cy - 2.5, bw, 5.0), 2.5, rgb(0xffffff, 0.16));
            g.rrect(Rect::new(bx, cy - 2.5, (bw * f.clamp(0.0, 1.0)).max(5.0), 5.0), 2.5, rgb(i.color, 1.0));
        }
        None => {
            let tw = right - vw - tx - 6.0;
            if i.sub.is_empty() {
                g.text(&i.title, Font::Bold, Rect::new(tx, 0.0, tw, h), rgb(WHITE, 1.0));
            } else {
                g.text(&i.title, Font::Bold, Rect::new(tx, cy - 17.0, tw, 18.0), rgb(WHITE, 1.0));
                g.text(&i.sub, Font::Small, Rect::new(tx, cy, tw, 16.0), rgb(GRAY, 1.0));
            }
        }
    }
    if !i.value.is_empty() {
        g.text(&i.value, Font::BoldR, Rect::new(right - vw, 0.0, vw, h), rgb(WHITE, 0.9));
    }
    let _ = v;
}

fn panel_title(g: &Gfx, ox: f32, w: f32, title: &str, sub: &str, cap: &str) {
    let top = 12.0;
    let tw = g.measure(title, Font::Title) + 2.0;
    g.text(title, Font::Title, Rect::new(ox + P, top, tw, 28.0), rgb(WHITE, 1.0));
    g.text(sub, Font::Small, Rect::new(ox + P + tw + 8.0, top + 1.0, w * 0.5, 28.0), rgb(DIM, 1.0));
    let cw = g.measure(cap, Font::SmallR) + 2.0;
    g.text(cap, Font::SmallR, Rect::new(ox + w - P - cw, top, cw, 28.0), rgb(GRAY, 1.0));
}

fn pill(g: &Gfx, v: &View, r: Rect, label: &str, col: u32, hits: &mut Vec<Hit>, act: Act) {
    let hov = r.contains(v.mouse);
    g.rrect(r, r.h / 2.0, rgb(col, if hov { 0.55 } else { 0.32 }));
    g.text(label, Font::SmallC, r, rgb(WHITE, 1.0));
    hits.push(Hit { r, act });
}

/// Сессии Claude Code: кто работает, кто ждёт разрешения, кто закончил. Щелчок — к окну сессии.
fn sessions_view(g: &Gfx, v: &View, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) -> Option<String> {
    let working = v.ex.sessions.iter().filter(|s| s.state == 0).count();
    let waiting = v.ex.sessions.iter().filter(|s| s.state == 1).count();
    let cap = match (working, waiting) {
        (0, 0) => String::new(),
        (n, 0) => format!("работают: {n}"),
        (n, m) => format!("работают: {n} · ждут: {m}"),
    };
    panel_title(g, ox, w, "Claude Code", "сессии", &cap);
    let mut body = Rect::new(ox + P, 48.0, w - 2.0 * P, h - 48.0 - 40.0);
    // Запрос разрешения — карточкой сверху, с кнопками.
    if let Some(p) = v.ex.perms.first() {
        let card = Rect::new(body.x - 8.0, body.y - 2.0, body.w + 16.0, 58.0);
        g.rrect(card, 12.0, rgb(0xd29922, 0.16));
        g.rrect_stroke(card, 12.0, rgb(0xd29922, 0.45), 1.0, false);
        let more = if v.ex.perms.len() > 1 { format!(" · ещё {}", v.ex.perms.len() - 1) } else { String::new() };
        g.text(&format!("{} просит: {}{more}", p.project, p.tool), Font::Bold, Rect::new(body.x + 4.0, body.y + 2.0, body.w - 220.0, 20.0), rgb(WHITE, 1.0));
        g.text(&p.detail, Font::Small, Rect::new(body.x + 4.0, body.y + 24.0, body.w - 220.0, 18.0), rgb(WHITE, 0.8));
        g.text(&format!("{} с — потом спросит терминал", p.left.max(0)), Font::Tiny, Rect::new(body.x + 4.0, body.y + 40.0, body.w - 220.0, 14.0), rgb(GRAY, 1.0));
        let (bw, bh) = (98.0, 26.0);
        let deny = Rect::new(body.x + body.w - bw, body.y + 14.0, bw, bh);
        let allow = Rect::new(deny.x - 8.0 - bw, body.y + 14.0, bw, bh);
        pill(g, v, allow, "Разрешить", 0x238636, hits, Act::PermAnswer(p.id.clone(), true));
        pill(g, v, deny, "Отклонить", 0xf85149, hits, Act::PermAnswer(p.id.clone(), false));
        body.y += 64.0;
        body.h -= 64.0;
    }
    if !v.ex.hooks_ok {
        g.text("Чёлка покажет, когда агент закончил или ждёт разрешения.", Font::SmallC, Rect::new(body.x, body.y + 30.0, body.w, 18.0), rgb(GRAY, 1.0));
        g.text("Для этого она добавит свои хуки в настройки Claude Code (~/.claude/settings.json).", Font::SmallC, Rect::new(body.x, body.y + 50.0, body.w, 18.0), rgb(DIM, 1.0));
        let bw = 170.0;
        pill(g, v, Rect::new(body.x + (body.w - bw) / 2.0, body.y + 84.0, bw, 26.0), "Подключить Claude Code", 0xd97757, hits, Act::Hooks);
        return None;
    }
    if v.ex.sessions.is_empty() {
        empty(g, body, "Сессий пока нет — запустите claude в терминале");
        return None;
    }
    let rh = 34.0;
    for (i, s) in v.ex.sessions.iter().take((body.h / rh) as usize).enumerate() {
        let y = body.y + i as f32 * rh;
        let row = Rect::new(body.x - 8.0, y, body.w + 16.0, rh - 2.0);
        row_bg(g, v, row);
        hits.push(Hit { r: row, act: Act::Session(i) });
        let (cx, cy) = (body.x + 9.0, y + 16.0);
        let (col, word) = match s.state {
            0 => (0xd97757, "работает"),
            1 => (0xd29922, "ждёт вас"),
            2 => (0x3fb950, "готово"),
            _ => (0x6e7681, "закрыта"),
        };
        match s.state {
            0 => {
                g.ring(cx, cy, 7.0, rgb(col, 0.25), 2.0);
                let a0 = v.t * 5.0;
                g.arc(cx, cy, 7.0, a0, a0 + 1.9, rgb(col, 1.0), 2.0);
            }
            1 => {
                let p = 0.6 + 0.4 * (v.t * 4.0).sin().abs();
                g.circle(cx, cy, 7.5, rgb(col, p));
                g.text("!", Font::Micro, Rect::new(cx - 7.0, cy - 8.0, 14.0, 16.0), rgb(0x0b0b0d, 1.0));
            }
            2 => run_icon(g, RunState::Success, cx, cy, 7.5, v.t),
            _ => g.ring(cx, cy, 6.5, rgb(col, 1.0), 1.6),
        }
        let tx = body.x + 26.0;
        let colw = 120.0;
        g.text(&s.project, Font::Bold, Rect::new(tx, y + 1.0, body.w - colw - 30.0, 17.0), rgb(WHITE, 1.0));
        g.text(&s.message, Font::Small, Rect::new(tx, y + 17.0, body.w - colw - 30.0, 15.0), rgb(GRAY, 1.0));
        g.text(word, Font::BoldR, Rect::new(body.x + body.w - colw, y + 1.0, colw, 17.0), rgb(col, 1.0));
        let mut meta = ago(v.now - s.since);
        if let Some(c) = s.ctx {
            meta = format!("контекст {}% · {meta}", c.round());
        }
        if let Some(c) = s.cost.filter(|c| *c >= 0.005) {
            meta = format!("${c:.2} · {meta}");
        }
        let mw = g.measure(&meta, Font::SmallR).max(colw);
        g.text(&meta, Font::SmallR, Rect::new(body.x + body.w - mw, y + 17.0, mw, 15.0), rgb(DIM, 1.0));
    }
    Some("щелчок по сессии — к её окну".into())
}

/// Поле ввода в панели (задача, адрес): рисует и сообщает окну, где оно.
fn edit_box(g: &Gfx, v: &View, r: Rect, e: Option<&crate::edit::LineEdit>, hint: &str, hits: &mut Vec<Hit>, act: Act) {
    let focus = e.is_some() && v.focus;
    g.rrect(r, 10.0, rgb(0xffffff, if focus { 0.10 } else if r.contains(v.mouse) { 0.08 } else { 0.05 }));
    if focus {
        g.rrect_stroke(r.grow(-0.5), 9.5, rgb(0xd29922, 0.6), 1.0, false);
    }
    let tr = Rect::new(r.x + 12.0, r.y + (r.h - 19.0) / 2.0, r.w - 24.0, 19.0);
    match e {
        Some(e) if !e.is_empty() => {
            let text = e.text();
            let blink = focus && (v.t * 2.0) as i64 % 2 == 0;
            g.field(&text, tr, 0.0, e.caret, e.selection(), blink, rgb(WHITE, 1.0));
            v.field.set(Some((tr, 0.0)));
        }
        _ => {
            g.text(hint, Font::Body, tr, rgb(DIM, 1.0));
            if focus && (v.t * 2.0) as i64 % 2 == 0 {
                g.line(tr.x, tr.y + 2.0, tr.x, tr.y + 17.0, rgb(WHITE, 0.9), 1.4);
            }
            if e.is_some() {
                v.field.set(Some((tr, 0.0)));
            }
        }
    }
    hits.push(Hit { r, act });
}

/// «Пульс»: до пяти адресов — живой или нет, время ответа, история.
fn pulse_view(g: &Gfx, v: &View, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) -> Option<String> {
    if let Some((i, c)) = v.ex.health_detail.and_then(|i| v.ex.health.get(i).map(|c| (i, c))).filter(|(_, c)| !c.services.is_empty()) {
        return status_detail(g, v, ox, w, h, i, c, hits);
    }
    let down = v.ex.health.iter().filter(|c| c.up == Some(false)).count();
    let cap = if v.ex.health.is_empty() { String::new() } else if down > 0 { format!("не отвечает: {down}") } else { "всё работает".into() };
    panel_title(g, ox, w, "Пульс", &format!("{} из {}", v.ex.health.len(), crate::health::MAX), &cap);
    let body = Rect::new(ox + P, 48.0, w - 2.0 * P, h - 48.0 - 40.0);
    let rh = 30.0;
    for (i, c) in v.ex.health.iter().enumerate() {
        let y = body.y + i as f32 * rh;
        let row = Rect::new(body.x - 8.0, y, body.w + 16.0, rh - 2.0);
        let hov = row_bg(g, v, row);
        hits.push(Hit { r: row, act: if c.services.is_empty() { Act::HealthOpen(i) } else { Act::HealthDetail(Some(i)) } });
        let col = match c.up {
            Some(true) => 0x3fb950,
            Some(false) => 0xf85149,
            None => 0x6e7681,
        };
        let cy = y + 14.0;
        if c.up == Some(false) {
            let ph = (v.t % 1.4) / 1.4;
            g.circle(body.x + 6.0, cy, 4.0 + 6.0 * ph, rgb(col, 0.4 * (1.0 - ph)));
        }
        g.circle(body.x + 6.0, cy, 4.5, rgb(col, 1.0));
        let tx = body.x + 20.0;
        let name = c.title.as_deref().map(|t| t.split(" — ").next().unwrap_or(t)).unwrap_or(&c.name);
        g.text(name, Font::Bold, Rect::new(tx, y + 1.0, 170.0, 26.0), rgb(WHITE, 1.0));
        let sx = tx + 178.0;
        let sw = body.w - (sx - body.x) - 150.0;
        if !c.services.is_empty() {
            // Страница статуса: точка на каждый сервис, справа — сколько работает и аптайм за 30 дней.
            let n = c.services.len().min(16);
            let step = (sw / n as f32).min(22.0);
            for (k, sv) in c.services.iter().take(n).enumerate() {
                let dx = sx + k as f32 * step + step / 2.0;
                let col = if sv.up { 0x3fb950 } else { 0xf85149 };
                if !sv.up {
                    let ph = (v.t % 1.4) / 1.4;
                    g.circle(dx, cy, 5.0 + 4.0 * ph, rgb(col, 0.35 * (1.0 - ph)));
                }
                g.circle(dx, cy, 5.0, rgb(col, 0.9));
            }
            let up = c.services.iter().filter(|s| s.up).count();
            let ups: Vec<f32> = c.services.iter().filter_map(|s| s.uptime).collect();
            let avg = (!ups.is_empty()).then(|| ups.iter().sum::<f32>() / ups.len() as f32);
            let val = match avg {
                Some(a) => format!("{up}/{} · {}%", c.services.len(), dec1(a as f64)),
                None => format!("{up}/{} работают", c.services.len()),
            };
            g.text(&val, Font::SmallR, Rect::new(body.x + body.w - 140.0 - if hov { 26.0 } else { 0.0 }, y + 1.0, 140.0, 26.0), rgb(if up < c.services.len() { 0xff7b72 } else { GRAY }, 1.0));
            if hov {
                let x = Rect::new(body.x + body.w - 22.0, y + 3.0, 22.0, 22.0);
                let xh = x.contains(v.mouse);
                g.text("\u{E711}", Font::Icon, x, rgb(if xh { 0xff7b72 } else { GRAY }, 1.0));
                hits.push(Hit { r: x, act: Act::HealthDelete(i) });
            }
            continue;
        }
        // История времени ответа: столбики, пропуски — красные.
        let n = 30usize;
        let bw = sw / n as f32;
        let maxms = c.hist.iter().flatten().copied().max().unwrap_or(1).max(1) as f32;
        let skip = n.saturating_sub(c.hist.len());
        for (k, hv) in c.hist.iter().enumerate() {
            let bx = sx + (skip + k) as f32 * bw;
            match hv {
                Some(ms) => {
                    let bh = 4.0 + 14.0 * (*ms as f32 / maxms);
                    g.rrect(Rect::new(bx, cy + 9.0 - bh, (bw - 1.5).max(1.0), bh), 1.0, rgb(0x3fb950, 0.55));
                }
                None => g.rrect(Rect::new(bx, cy - 9.0, (bw - 1.5).max(1.0), 18.0), 1.0, rgb(0xf85149, 0.55)),
            }
        }
        let val = match c.up {
            Some(true) => format!("{} мс", c.ms),
            Some(false) => if c.err.is_empty() { "нет ответа".into() } else { c.err.clone() },
            None => "проверяю…".into(),
        };
        let up = c.uptime().map(|u| format!(" · {}%", u.round())).unwrap_or_default();
        g.text(&format!("{val}{up}"), Font::SmallR, Rect::new(body.x + body.w - 140.0 - if hov { 26.0 } else { 0.0 }, y + 1.0, 140.0, 26.0), rgb(if c.up == Some(false) { 0xff7b72 } else { GRAY }, 1.0));
        if hov {
            let x = Rect::new(body.x + body.w - 22.0, y + 3.0, 22.0, 22.0);
            let xh = x.contains(v.mouse);
            g.text("\u{E711}", Font::Icon, x, rgb(if xh { 0xff7b72 } else { GRAY }, 1.0));
            hits.push(Hit { r: x, act: Act::HealthDelete(i) });
        }
    }
    if v.ex.health.len() < crate::health::MAX {
        let y = body.y + v.ex.health.len() as f32 * rh + 2.0;
        let e = v.ex.edit.as_ref().filter(|(t, _)| *t == EditTarget::Health).map(|(_, e)| e);
        edit_box(g, v, Rect::new(body.x - 4.0, y, body.w + 8.0, 28.0), e, "+ Адрес для проверки: сайт, API, сервер — Enter", hits, Act::Edit(EditTarget::Health));
    }
    if v.ex.health.is_empty() {
        g.text("Раз в минуту чёлка открывает адрес и покажет, если он перестал отвечать.", Font::Small, Rect::new(body.x, body.y + 40.0, body.w, 18.0), rgb(DIM, 1.0));
    }
    Some("проверка раз в минуту · ответ 200–399 — живой".into())
}

/// «Карман»: полка, задачи, прошлая сессия.
fn pct(u: Option<f32>) -> String {
    u.map(|u| if u >= 99.995 { "100%".into() } else { let s = format!("{u:.2}%"); if crate::i18n::en() { s } else { s.replace('.', ",") } }).unwrap_or("—".into())
}

/// Подробности страницы статуса: каждый сервис, аптайм за 24 ч / 7 д / 30 д и полоска по дням.
#[allow(clippy::too_many_arguments)]
fn status_detail(g: &Gfx, v: &View, ox: f32, w: f32, h: f32, i: usize, c: &crate::health::Check, hits: &mut Vec<Hit>) -> Option<String> {
    let top = 12.0;
    // Назад к списку.
    let back = Rect::new(ox + P - 6.0, top + 1.0, 28.0, 26.0);
    let bh = back.contains(v.mouse);
    g.rrect(back, 13.0, rgb(0xffffff, if bh { 0.12 } else { 0.0 }));
    g.text("\u{E72B}", Font::Icon, back, rgb(WHITE, if bh { 1.0 } else { 0.7 }));
    hits.push(Hit { r: back, act: Act::HealthDetail(None) });
    let title = c.title.as_deref().unwrap_or(&c.name);
    let tw = g.measure(title, Font::Title).min(w * 0.45);
    g.text(title, Font::Title, Rect::new(ox + P + 28.0, top, tw + 2.0, 28.0), rgb(WHITE, 1.0));
    let up = c.services.iter().filter(|s| s.up).count();
    let n = c.services.len();
    g.text(&format!("работают {up} из {n}"), Font::Small, Rect::new(ox + P + 38.0 + tw, top + 1.0, 160.0, 28.0), rgb(if up < n { 0xff7b72 } else { DIM }, 1.0));
    // Открыть сайт: домен без пути.
    let label = format!("{}  \u{2197}", crate::health::name_of(&c.url));
    let lw = g.measure(&label, Font::SmallC) + 26.0;
    pill(g, v, Rect::new(ox + w - P - lw, top + 2.0, lw, 24.0), &label, 0x58a6ff, hits, Act::HealthOpen(i));

    let body = Rect::new(ox + P, 50.0, w - 2.0 * P, h - 50.0 - 40.0);
    let two = n > 6;
    let tail_of = |s: &crate::health::Service| if two { format!("{} · 30 д", pct(s.uptime)) } else { format!("24 ч {} · 7 д {} · 30 д {}", pct(s.u24), pct(s.u7), pct(s.uptime)) };
    // Одна ширина правой колонки — полоски дней начинаются и кончаются ровно.
    let tail_w = c.services.iter().map(|s| g.measure(&tail_of(s), Font::SmallR)).fold(0.0f32, f32::max) + 4.0;
    let rows = if two { n.div_ceil(2) } else { n }.max(1);
    let rh = (body.h / rows as f32).clamp(18.0, 30.0);
    let cw = if two { (body.w - 24.0) / 2.0 } else { body.w };
    for (k, s) in c.services.iter().enumerate() {
        let (ci, ri) = if two { (k / rows, k % rows) } else { (0, k) };
        let x = body.x + ci as f32 * (cw + 24.0);
        let cy = body.y + ri as f32 * rh + rh / 2.0 - 1.0;
        let dc = if s.up { 0x3fb950 } else { 0xf85149 };
        if !s.up {
            let ph = (v.t % 1.4) / 1.4;
            g.circle(x + 6.0, cy, 4.0 + 5.0 * ph, rgb(dc, 0.4 * (1.0 - ph)));
        }
        g.circle(x + 6.0, cy, 4.0, rgb(dc, 1.0));
        let nw = if two { cw * 0.45 } else { 150.0 };
        g.text(&s.name, Font::Body, Rect::new(x + 18.0, cy - 11.0, nw, 22.0), rgb(WHITE, 0.95));
        let tail = tail_of(s);
        let tw = if two { cw * 0.5 } else { tail_w };
        g.text(&tail, Font::SmallR, Rect::new(x + cw - tw, cy - 10.0, tw, 20.0), rgb(if s.up { GRAY } else { 0xff7b72 }, 1.0));
        // Полоска по дням: зелёный — 100 %, жёлтый — были сбои, красный — лежал заметно, серый — нет данных.
        if !two && !s.days.is_empty() {
            let sx = x + 18.0 + nw + 10.0;
            let sw = cw - tw - (sx - x) - 16.0;
            let nd = 30usize;
            let bw = sw / nd as f32;
            let skip = nd.saturating_sub(s.days.len());
            for (d, u) in s.days.iter().enumerate() {
                let col = match u {
                    None => rgb(0xffffff, 0.10),
                    Some(u) if *u >= 99.95 => rgb(0x3fb950, 0.75),
                    Some(u) if *u >= 98.0 => rgb(0xd29922, 0.85),
                    Some(_) => rgb(0xf85149, 0.85),
                };
                g.rrect(Rect::new(sx + (skip + d) as f32 * bw, cy - 8.0, (bw - 1.5).max(1.0), 16.0), 1.0, col);
            }
        }
    }
    Some("полоска — последние 30 дней · Esc — к списку".into())
}

fn pocket_view(g: &mut Gfx, v: &View, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) -> Option<String> {
    let top = 12.0;
    let tabs = [
        ("Полка".to_string(), 0usize),
        (if v.ex.pocket.open_tasks() > 0 { format!("Задачи · {}", v.ex.pocket.open_tasks()) } else { "Задачи".into() }, 1),
        ("Прошлая сессия".to_string(), 2),
        ("Буфер".to_string(), 3),
    ];
    let mut x = ox + P;
    for (label, i) in tabs {
        if i == 3 && !v.ex.clip_on {
            continue;
        }
        let tw = g.measure(&label, Font::Bold) + 22.0;
        let r = Rect::new(x, top + 2.0, tw, 24.0);
        let on = v.ex.pocket_tab == i;
        let hov = r.contains(v.mouse);
        g.rrect(r, 12.0, rgb(0xffffff, if on { 0.14 } else if hov { 0.07 } else { 0.0 }));
        g.text(&label, Font::BoldC, r, rgb(WHITE, if on { 1.0 } else { 0.6 }));
        hits.push(Hit { r, act: Act::PocketTab(i) });
        x += tw + 6.0;
    }
    let body = Rect::new(ox + P, 48.0, w - 2.0 * P, h - 48.0 - 40.0);
    match v.ex.pocket_tab {
        0 => shelf_view(g, v, body, hits),
        1 => tasks_view(g, v, body, hits),
        3 => dev::clips_view(g, v, body, hits),
        _ => apps_view(g, v, body, hits),
    }
}

fn shelf_view(g: &mut Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let items = &v.ex.pocket.shelf;
    if items.is_empty() {
        g.text("\u{E7B8}", Font::IconXL, Rect::new(body.x, body.y + 20.0, body.w, 30.0), rgb(0xd29922, 0.8));
        g.text("Бросьте сюда файл, текст или ссылку — они лягут на полку", Font::SmallC, Rect::new(body.x, body.y + 58.0, body.w, 18.0), rgb(GRAY, 1.0));
        g.text("Сюда же сами попадут свежие загрузки и скриншоты", Font::SmallC, Rect::new(body.x, body.y + 78.0, body.w, 18.0), rgb(DIM, 1.0));
        return None;
    }
    let cols = 3usize;
    let gap = 8.0;
    let cw = (body.w - gap * (cols as f32 - 1.0)) / cols as f32;
    let ch = 40.0;
    for (i, it) in items.iter().take(9).enumerate() {
        let (c, r) = ((i % cols) as f32, (i / cols) as f32);
        let card = Rect::new(body.x + c * (cw + gap), body.y + r * (ch + 6.0), cw, ch);
        let hov = card.contains(v.mouse);
        g.rrect(card, 10.0, rgb(0xffffff, if hov { 0.10 } else { 0.045 }));
        hits.push(Hit { r: card, act: Act::ShelfOpen(i) });
        let ir = Rect::new(card.x + 8.0, card.y + 6.0, 28.0, 28.0);
        let key = format!("file:{}", it.value);
        let drawn = it.kind == crate::pocket::Kind::File && g.image(&key, v.ex.icons.get(&key), ir, 1.0);
        if !drawn {
            let (glyph, col) = match it.kind {
                crate::pocket::Kind::File => ("\u{E8A5}", 0x58a6ff),
                crate::pocket::Kind::Link => ("\u{E71B}", 0x79c0ff),
                crate::pocket::Kind::Text => ("\u{E8D2}", 0xd29922),
            };
            g.rrect(ir, 8.0, rgb(col, 0.18));
            g.text(glyph, Font::Icon, ir, rgb(col, 1.0));
        }
        let tx = ir.x + ir.w + 8.0;
        let tw = card.x + card.w - tx - if hov { 26.0 } else { 8.0 };
        let gone = v.ex.live && it.kind == crate::pocket::Kind::File && !std::path::Path::new(&it.value).exists();
        g.text(&it.title(), Font::Bold, Rect::new(tx, card.y + 3.0, tw, 17.0), rgb(WHITE, if gone { 0.4 } else { 1.0 }));
        let sub = match it.kind {
            crate::pocket::Kind::File if gone => "файла уже нет".to_string(),
            crate::pocket::Kind::File => format!("файл · {}", ago(v.now - it.at)),
            crate::pocket::Kind::Link => "ссылка — открыть".to_string(),
            crate::pocket::Kind::Text => "текст — скопировать".to_string(),
        };
        g.text(&sub, Font::Small, Rect::new(tx, card.y + 20.0, tw, 15.0), rgb(DIM, 1.0));
        if hov {
            let x = Rect::new(card.x + card.w - 24.0, card.y + 9.0, 22.0, 22.0);
            let xh = x.contains(v.mouse);
            g.text("\u{E711}", Font::Icon, x, rgb(if xh { 0xff7b72 } else { GRAY }, 1.0));
            hits.push(Hit { r: x, act: Act::ShelfDelete(i) });
        }
    }
    Some("файл тяните мышью наружу · текст — щелчок копирует".into())
}

fn tasks_view(g: &Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let e = v.ex.edit.as_ref().filter(|(t, _)| *t == EditTarget::Task).map(|(_, e)| e);
    edit_box(g, v, Rect::new(body.x - 4.0, body.y, body.w + 8.0, 28.0), e, "+ Новая задача — Enter", hits, Act::Edit(EditTarget::Task));
    let rh = 26.0;
    let y0 = body.y + 36.0;
    let fit = ((body.y + body.h - y0) / rh) as usize;
    for (i, t) in v.ex.pocket.tasks.iter().take(fit).enumerate() {
        let y = y0 + i as f32 * rh;
        let row = Rect::new(body.x - 8.0, y, body.w + 16.0, rh - 2.0);
        let hov = row_bg(g, v, row);
        let cb = Rect::new(body.x - 2.0, y + 2.0, 20.0, 20.0);
        if t.done {
            g.circle(cb.x + 10.0, cb.y + 10.0, 8.0, rgb(0x3fb950, 0.9));
            g.polyline(&[(cb.x + 6.0, cb.y + 10.0), (cb.x + 9.0, cb.y + 13.0), (cb.x + 14.0, cb.y + 7.0)], rgb(0x0b0b0d, 1.0), 1.6);
        } else {
            g.ring(cb.x + 10.0, cb.y + 10.0, 7.5, rgb(WHITE, if cb.contains(v.mouse) { 0.9 } else { 0.45 }), 1.5);
        }
        hits.push(Hit { r: row, act: Act::TaskToggle(i) });
        let tx = body.x + 26.0;
        let tw = body.w - 60.0;
        g.text(&t.text, Font::Body, Rect::new(tx, y, tw, rh - 2.0), rgb(WHITE, if t.done { 0.4 } else { 0.95 }));
        if t.done {
            let lw = g.measure(&t.text, Font::Body).min(tw);
            g.line(tx, y + 12.0, tx + lw, y + 12.0, rgb(WHITE, 0.4), 1.0);
        }
        if hov {
            let x = Rect::new(body.x + body.w - 22.0, y + 1.0, 22.0, 22.0);
            let xh = x.contains(v.mouse);
            g.text("\u{E711}", Font::Icon, x, rgb(if xh { 0xff7b72 } else { GRAY }, 1.0));
            hits.push(Hit { r: x, act: Act::TaskDelete(i) });
        }
    }
    if v.ex.pocket.tasks.is_empty() {
        g.text("Список дел: щёлкните в поле сверху и впишите задачу", Font::SmallC, Rect::new(body.x, y0 + 20.0, body.w, 18.0), rgb(DIM, 1.0));
    }
    Some("сделанные исчезают через сутки".into())
}

fn apps_view(g: &mut Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    if v.ex.apps.is_empty() {
        g.text("\u{E7F4}", Font::IconXL, Rect::new(body.x, body.y + 20.0, body.w, 30.0), rgb(0x58a6ff, 0.8));
        g.text("Чёлка запоминает открытые программы. После перезагрузки здесь будет", Font::SmallC, Rect::new(body.x, body.y + 58.0, body.w, 18.0), rgb(GRAY, 1.0));
        g.text("прошлая сессия — откроете нужное одним нажатием", Font::SmallC, Rect::new(body.x, body.y + 76.0, body.w, 18.0), rgb(GRAY, 1.0));
        return None;
    }
    let cols = 8usize;
    let cw = body.w / cols as f32;
    let ch = 50.0;
    for (i, a) in v.ex.apps.iter().take(16).enumerate() {
        let (c, r) = ((i % cols) as f32, (i / cols) as f32);
        let cell = Rect::new(body.x + c * cw, body.y + r * (ch + 2.0), cw, ch);
        let hov = cell.contains(v.mouse);
        if hov {
            g.rrect(cell.grow(-2.0), 10.0, rgb(0xffffff, 0.07));
        }
        let ir = Rect::new(cell.x + (cw - 30.0) / 2.0, cell.y + 3.0, 30.0, 30.0);
        let key = format!("app:{}", a.key);
        let alpha = if a.on { 1.0 } else { 0.28 };
        if !g.image(&key, v.ex.icons.get(&key), ir, alpha) {
            g.rrect(ir, 8.0, rgb(0xffffff, 0.1 * alpha));
            let letter: String = a.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            g.text(&letter, Font::BoldC, ir, rgb(WHITE, alpha));
        }
        if a.on {
            g.circle(ir.x + ir.w, ir.y + 2.0, 6.0, rgb(if a.running { 0x6e7681 } else { 0x3fb950 }, 1.0));
            g.polyline(&[(ir.x + ir.w - 3.0, ir.y + 2.0), (ir.x + ir.w - 1.0, ir.y + 4.0), (ir.x + ir.w + 3.0, ir.y)], rgb(0x0b0b0d, 1.0), 1.3);
        }
        g.text(&a.name, Font::Tiny, Rect::new(cell.x + 2.0, cell.y + 35.0, cw - 4.0, 13.0), rgb(WHITE, 0.4 + 0.5 * alpha));
        hits.push(Hit { r: cell, act: Act::AppToggle(i) });
    }
    let n = v.ex.apps.iter().filter(|a| a.on && !a.running).count();
    if n > 0 {
        let label = format!("Открыть выбранные · {n}");
        let bw = g.measure(&label, Font::Small) + 28.0;
        pill(g, v, Rect::new(body.x + body.w - bw, body.y + body.h - 22.0, bw, 24.0), &label, 0x238636, hits, Act::AppsLaunch);
    }
    Some("щелчок — убрать или вернуть программу · серая галочка — уже открыта".into())
}

