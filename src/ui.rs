//! Что и где нарисовано: свёрнутая чёлка, панель со страницами, настройки.
use crate::conf::Config;
use crate::gfx::{rgb, Col, Font, Gfx, Rect};
use crate::gh::{headline, overall, typical_key, Run, RunState, Snapshot};
use crate::ask::Ask;
use crate::media::Media;
use std::cell::Cell;
use crate::sys::{Claude, Telemetry};
use crate::util::*;

pub const CW: f32 = 300.0;
pub const CH: f32 = 30.0;
pub const EW: f32 = 580.0;
pub const EH: f32 = 236.0;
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
const GAP: f32 = 8.0;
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
    /// Над чёлкой несут файл: «кармашек» для отправки в Telegram.
    Drop,
}

/// Панель вопросов к Claude выше остальных — ответам нужно место.
pub const AH: f32 = 360.0;

/// «Кармашек» для файлов: ширина и высота.
pub const DW: f32 = 380.0;
pub const DH: f32 = 112.0;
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

/// Размер всей чёлки вместе с ушками (DIP).
pub fn size(x: f32, sides: bool, ew: f32, eh: f32) -> (f32, f32) {
    let side = if sides { 2.0 * SIDE } else { 0.0 };
    (lerp(CW, ew, x) + 2.0 * ear(x) + side, lerp(CH, eh, x).max(EAR_H))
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

#[allow(clippy::too_many_arguments)]
pub fn draw(g: &mut Gfx, v: &View, s: &Snapshot, c: &Config, m: &Media, t: &Telemetry, a: &Ask) -> Vec<Hit> {
    let mut hits = Vec::new();
    let x = v.x;
    let e = ear(x);
    let base = if has_sides(c) { SIDE } else { 0.0 };
    let (w, h) = (lerp(CW, v.ew, x), lerp(CH, v.eh, x));
    let rb = lerp(15.0, 26.0, x.clamp(0.0, 1.0));
    let state = overall(&s.runs);
    let art_key = format!("media:{}", m.art_rev);
    let art_col = if m.present { g.art_avg(&art_key, m.art.as_ref()) } else { None };
    let col = match v.mode {
        Mode::Media if x > 0.2 => art_col.unwrap_or(rgb(0x8957e5, 1.0)),
        Mode::Sys if x > 0.2 => claude_pct(t, v.now).map(level_color).unwrap_or(rgb(0x58a6ff, 1.0)),
        Mode::Ask if x > 0.2 => rgb(0xd97757, 1.0),
        Mode::Drop if x > 0.2 => rgb(TG, 1.0),
        _ => state_color(state),
    };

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
    g.fill_geo(&geo, rgb(0x0b0b0d, 1.0));
    // Плеер: размытая обложка во всю панель, сверху затемнение, чтобы читался текст.
    if v.mode == Mode::Media && m.present && x > 0.05 {
        let k = smooth(0.0, 1.0, x);
        if g.art_blur(&art_key, m.art.as_ref(), &geo, Rect::new(base + e, 0.0, w, h), 0.75 * k) {
            g.grad_geo(&geo, 0.0, rgb(0x0b0b0d, 0.25 * k), h, rgb(0x0b0b0d, 0.82 * k));
        }
    }
    if c.glow && (s.loaded || v.mode != Mode::Ci) {
        let pulse = if state == RunState::Running && v.mode == Mode::Ci { 0.7 + 0.3 * (v.t * 3.0).sin() } else { 1.0 };
        let a = lerp(0.28, 0.5, x.clamp(0.0, 1.0)) * pulse;
        g.glow(&geo, col.a(a), h * lerp(0.05, 0.55, x.clamp(0.0, 1.0)), h);
    }
    g.stroke_geo(&geo, rgb(0xffffff, 0.06), 1.0);

    let ox = base + e;
    let ca = 1.0 - smooth(0.0, 0.35, x);
    if ca > 0.01 {
        g.fade = ca;
        collapsed(g, v, s, ox, w, h);
        if x < 0.3 {
            hits.push(Hit { r: Rect::new(ox, 0.0, w, h), act: Act::Expand });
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
        ears(g, v, c, m, t, ox, w, &art_key, &mut hits);
    }
    g.untranslate();
    if v.dx != 0.0 {
        for h in hits.iter_mut() {
            h.r.x += v.dx;
        }
    }
    hits
}

/// Ушки: слева — что играет, справа — лимит Claude, температура, загрузка или время.
#[allow(clippy::too_many_arguments)]
fn ears(g: &mut Gfx, v: &View, c: &Config, m: &Media, t: &Telemetry, ox: f32, w: f32, art_key: &str, hits: &mut Vec<Hit>) {
    let shell = |g: &Gfx, xb: f32, ew: f32, active: bool| -> Rect {
        let r = Rect::new(xb, 0.0, ew, EAR_H);
        if let Ok(geo) = g.notch(xb - EAR_E, EAR_E, ew, EAR_H, 12.0) {
            g.fill_geo(&geo, rgb(0x0b0b0d, 1.0));
            if active || r.contains(v.mouse) {
                g.fill_geo(&geo, rgb(0xffffff, if active { 0.10 } else { 0.06 }));
            }
            g.stroke_geo(&geo, rgb(0xffffff, 0.06), 1.0);
        }
        r
    };
    let open = v.x > 0.5;

    if c.left == "media" && m.present {
        let xb = ox - GAP - EAR_LW;
        let r = shell(g, xb, EAR_LW, open && v.mode == Mode::Media);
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
        let r = shell(g, xb, EAR_RW, open && v.mode == Mode::Sys);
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

    if let Some(cm) = s.commits.first() {
        let ar = 8.0;
        let ax = ox + w - 15.0 - ar;
        g.avatar(&cm.avatar, s.avatars.get(&cm.avatar), ax, cy, ar, &cm.author);
        let left = ox + w * 0.62;
        g.text(&ago(v.now - cm.date), Font::SmallR, Rect::new(left, 0.0, ax - ar - 6.0 - left, h), rgb(GRAY, 1.0));
    }
}

#[allow(clippy::too_many_arguments)]
fn expanded(g: &mut Gfx, v: &View, s: &Snapshot, c: &Config, m: &Media, t: &Telemetry, a: &Ask, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) {
    if v.mode == Mode::Drop {
        return drop_view(g, v, ox, w, h);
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
    if v.settings {
        settings(g, v, s, c, body, hits);
    } else {
        match v.page {
            0 => runs_page(g, v, s, body, hits),
            1 => commits_page(g, v, s, body, hits),
            2 => info = activity_page(g, v, s, body, hits),
            4 => info = profile_page(g, v, s, body, hits),
            5 => repos_page(g, v, s, body, hits),
            _ => build_page(g, v, s, body, hits),
        }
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
fn drop_view(g: &mut Gfx, v: &View, ox: f32, w: f32, h: f32) {
    let Some(d) = &v.drop else { return };
    let pocket = Rect::new(ox + 12.0, 8.0, w - 24.0, h - 20.0);
    let hot = d.stage == DropStage::Hover;
    g.grad_rrect(pocket, 18.0, rgb(0x000000, 0.95), rgb(0x0c1820, 1.0));
    if hot {
        g.clip(pocket);
        g.spot(d.cx.clamp(pocket.x, pocket.x + pocket.w), d.cy.clamp(pocket.y, pocket.y + pocket.h), 110.0, rgb(TG, 0.30));
        g.unclip();
    }
    g.inset_shadow(pocket, 18.0, 13.0, 0.9);
    g.rrect_stroke(pocket.grow(-1.5), 16.5, rgb(TG, if hot { 0.6 } else { 0.22 }), 1.2, hot);

    let cy = pocket.y + pocket.h / 2.0;
    let ix = pocket.x + 36.0;
    let (ring, glyph, title, sub) = match &d.stage {
        DropStage::Hover => (rgb(TG, 0.95), "\u{E724}", "Отпустите — отправить через Telegram".to_string(), d.names.clone()),
        DropStage::Sending => (rgb(TG, 0.35), "", "Открываю Telegram…".to_string(), d.names.clone()),
        DropStage::Pick => (rgb(0x3fb950, 0.95), "\u{E73E}", "Выберите чат, кому скинуть".to_string(), d.names.clone()),
        DropStage::Failed(e) => (rgb(0xff7b72, 0.95), "\u{E711}", "Не получилось".to_string(), e.clone()),
    };
    if d.stage == DropStage::Sending {
        g.ring(ix, cy, 16.0, rgb(TG, 0.25), 2.4);
        let a0 = v.t * 5.0;
        g.arc(ix, cy, 16.0, a0, a0 + 1.9, rgb(TG, 1.0), 2.4);
    } else {
        // Иконка чуть «дышит», пока файл над кармашком.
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

fn settings(g: &Gfx, v: &View, s: &Snapshot, c: &Config, body: Rect, hits: &mut Vec<Hit>) {
    let rh = 22.0;
    let colw = (body.w - 24.0) / 2.0;
    let lx = body.x;
    let rx = lx + colw + 24.0;
    let toggles: [(&str, bool, Act); 4] = [
        ("Запуск вместе с Windows", v.autostart, Act::Autostart),
        ("Раскрываться при событиях", c.peek, Act::Peek),
        ("Прятать в полноэкранном", c.hide_fullscreen, Act::HideFs),
        ("Цветная подсветка", c.glow, Act::Glow),
    ];
    for (i, (label, on, act)) in toggles.into_iter().enumerate() {
        let y = body.y + i as f32 * rh;
        let row = Rect::new(lx - 8.0, y, colw + 8.0, rh - 1.0);
        row_bg(g, v, row);
        g.text(label, Font::Body, Rect::new(lx, y, colw - 40.0, rh - 1.0), rgb(WHITE, 1.0));
        switch(g, lx + colw - 34.0, y + (rh - 1.0) / 2.0, on);
        hits.push(Hit { r: row, act });
    }
    let label_of = |list: &[(&str, &'static str)], key: &str| list.iter().find(|(k, _)| *k == key).map(|(_, l)| l.to_string()).unwrap_or_else(|| key.to_string());
    let monitor = if c.monitor == 0 || c.monitor as usize >= v.monitors { "основной".to_string() } else { format!("экран {}", c.monitor + 1) };
    let poll = match c.poll_seconds {
        n if n < 60 => format!("{n} с"),
        n => format!("{} мин", n / 60),
    };
    let org = if s.org.is_empty() { "—".to_string() } else { s.org.clone() };
    let cycles: [(&str, String, Act, f32, f32); 5] = [
        ("Где показывать", monitor, Act::Monitor, lx, body.y + 4.0 * rh),
        ("Ушко слева", label_of(&LEFTS, &c.left), Act::LeftMode, lx, body.y + 5.0 * rh),
        ("Проверять каждые", poll, Act::Poll, rx, body.y),
        ("Организация", org, Act::Org, rx, body.y + rh),
        ("Ушко справа", label_of(&RIGHTS, &c.right), Act::RightMode, rx, body.y + 2.0 * rh),
    ];
    for (label, value, act, x, y) in cycles {
        let row = Rect::new(x - 8.0, y, colw + 8.0, rh - 1.0);
        let hov = row_bg(g, v, row);
        g.text(label, Font::Body, Rect::new(x, y, colw * 0.5, rh - 1.0), rgb(WHITE, 1.0));
        let val = format!("‹ {value} ›");
        g.text(&val, Font::SmallR, Rect::new(x + colw * 0.4, y, colw * 0.6 - 4.0, rh - 1.0), if hov { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
        hits.push(Hit { r: row, act });
    }

    // Репозитории фишками: включённые подсвечены; ни одной — берутся свежие сами.
    let mut y = body.y + 3.0 * rh + 2.0;
    let auto = c.repos.is_empty();
    g.text(if auto { "Репозитории · сами, свежие" } else { "Репозитории" }, Font::Small, Rect::new(rx, y, colw, 18.0), rgb(GRAY, 1.0));
    y += 20.0;
    let mut x = rx;
    for name in s.org_repos.iter().take(8) {
        let on = if auto { s.tracked.contains(name) } else { c.repos.contains(name) };
        let cw = g.measure(name, Font::Small) + (if on { 30.0 } else { 18.0 });
        if x + cw > rx + colw {
            x = rx;
            y += 24.0;
        }
        if y + 20.0 > body.y + body.h + 4.0 {
            break;
        }
        let chip = Rect::new(x, y, cw, 20.0);
        let hov = chip.contains(v.mouse);
        g.rrect(chip, 10.0, if on { rgb(0x238636, if hov { 0.75 } else { 0.55 }) } else { rgb(0xffffff, if hov { 0.14 } else { 0.08 }) });
        let mut tx = x + 9.0;
        if on {
            g.polyline(&[(tx, y + 10.0), (tx + 3.0, y + 13.0), (tx + 9.0, y + 7.0)], rgb(WHITE, 1.0), 1.5);
            tx += 13.0;
        }
        g.text(name, Font::Small, Rect::new(tx, y, cw - (tx - x) - 6.0, 20.0), if on { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
        hits.push(Hit { r: chip, act: Act::Repo(name.clone()) });
        x += cw + 6.0;
    }
}

fn chip(g: &Gfx, v: &View, r: Rect, label: &str, on: bool) -> bool {
    let hov = r.contains(v.mouse);
    g.rrect(r, r.h / 2.0, if on { rgb(0xd97757, if hov { 0.6 } else { 0.45 }) } else { rgb(0xffffff, if hov { 0.14 } else { 0.07 }) });
    g.text(label, Font::SmallC, r, if on { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
    hov
}

/// «Спросить Claude»: поле ввода, выбор модели, ответ по мере генерации.
#[allow(clippy::too_many_arguments)]
fn ask_view(g: &mut Gfx, v: &View, c: &Config, a: &Ask, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) {
    let top = 12.0;
    let right = ox + w - P;
    g.text("Claude", Font::Title, Rect::new(ox + P, top, 70.0, 28.0), rgb(WHITE, 1.0));
    g.text("терминальный Claude Code", Font::Small, Rect::new(ox + P + 68.0, top + 1.0, 200.0, 28.0), rgb(DIM, 1.0));
    // Модель: Sonnet или Haiku.
    let mut x = right;
    for (key, label) in MODELS.iter().rev() {
        let cw = g.measure(label, Font::Small) + 22.0;
        x -= cw;
        let r = Rect::new(x, top + 3.0, cw, 22.0);
        chip(g, v, r, label, c.ask_model == *key);
        hits.push(Hit { r, act: Act::Model(key.to_string()) });
        x -= 6.0;
    }

    // Поле ввода.
    let bx = Rect::new(ox + P, 46.0, w - 2.0 * P, 34.0);
    g.rrect(bx, 12.0, rgb(0xffffff, if v.focus { 0.10 } else { 0.06 }));
    if v.focus {
        g.rrect(Rect::new(bx.x, bx.y + bx.h - 2.0, bx.w, 2.0), 1.0, rgb(0xd97757, 0.0));
    }
    hits.push(Hit { r: bx, act: Act::AskFocus });
    let btn = Rect::new(bx.x + bx.w - 30.0, bx.y + 5.0, 24.0, 24.0);
    let tx = bx.x + 14.0;
    let tw = btn.x - 8.0 - tx;
    let text: String = a.input.iter().collect();
    if text.is_empty() {
        let hint = if a.running { "Claude отвечает…" } else { "Спросите Claude… Enter — отправить, Esc — закрыть" };
        g.text(hint, Font::Body, Rect::new(tx, bx.y, tw, bx.h), rgb(DIM, 1.0));
    }
    // Длинная строка уезжает влево, чтобы курсор всегда был виден.
    let before: String = a.input[..a.caret.min(a.input.len())].iter().collect();
    let cx = g.measure(&before, Font::Body);
    let shift = (cx - (tw - 6.0)).max(0.0);
    g.clip(Rect::new(tx, bx.y, tw, bx.h));
    if !text.is_empty() {
        g.text(&text, Font::Body, Rect::new(tx - shift, bx.y, tw + shift + 4000.0, bx.h), rgb(WHITE, 1.0));
    }
    if v.focus && (v.t * 2.0) as i64 % 2 == 0 {
        let x = tx + cx - shift;
        g.line(x, bx.y + 9.0, x, bx.y + bx.h - 9.0, rgb(WHITE, 0.9), 1.4);
    }
    g.unclip();
    // Отправить / остановить.
    let hov = btn.contains(v.mouse);
    if a.running {
        g.circle(btn.x + 12.0, btn.y + 12.0, 12.0, rgb(0xffffff, if hov { 0.25 } else { 0.15 }));
        g.rrect(Rect::new(btn.x + 8.0, btn.y + 8.0, 8.0, 8.0), 1.5, rgb(WHITE, 1.0));
        hits.push(Hit { r: btn, act: Act::AskStop });
    } else {
        let on = !text.trim().is_empty();
        g.circle(btn.x + 12.0, btn.y + 12.0, 12.0, if on { rgb(0xd97757, if hov { 1.0 } else { 0.85 }) } else { rgb(0xffffff, 0.08) });
        g.polyline(&[(btn.x + 7.5, btn.y + 12.5), (btn.x + 12.0, btn.y + 8.0), (btn.x + 16.5, btn.y + 12.5)], rgb(WHITE, if on { 1.0 } else { 0.4 }), 1.6);
        g.line(btn.x + 12.0, btn.y + 8.5, btn.x + 12.0, btn.y + 16.5, rgb(WHITE, if on { 1.0 } else { 0.4 }), 1.6);
        if on {
            hits.push(Hit { r: btn, act: Act::AskSend });
        }
    }

    // Вопрос и ответ.
    let mut y = 90.0;
    if !a.question.is_empty() {
        // Вопрос — плашкой справа, как в чате.
        let qw = (g.measure(&a.question, Font::Small) + 22.0).min(w - 2.0 * P - 60.0);
        let q = Rect::new(right - qw, y, qw, 20.0);
        g.rrect(q, 10.0, rgb(0xd97757, 0.22));
        g.text(&a.question, Font::Small, Rect::new(q.x + 11.0, y + 1.0, qw - 20.0, 18.0), rgb(WHITE, 0.92));
        y += 28.0;
    }
    let area = Rect::new(ox + P, y, w - 2.0 * P - 8.0, h - y - 44.0);
    if let Some(e) = &a.error {
        g.text(e, Font::Small, Rect::new(area.x, area.y, area.w, 16.0), rgb(0xff7b72, 1.0));
    } else if a.running && a.answer.is_empty() {
        let el = a.started.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
        let a0 = v.t * 5.0;
        g.ring(area.x + 7.0, area.y + 8.0, 6.0, rgb(0xd97757, 0.25), 2.0);
        g.arc(area.x + 7.0, area.y + 8.0, 6.0, a0, a0 + 1.8, rgb(0xd97757, 1.0), 2.0);
        g.text(&format!("Claude думает… {} с", dec1(el as f64)), Font::Small, Rect::new(area.x + 20.0, area.y, 300.0, 16.0), rgb(GRAY, 1.0));
    } else if !a.answer.is_empty() {
        // Ответ с разметкой: жирный, `код`, списки, блоки кода, плашки действий. Раскладка кэшируется.
        let full = g.md_layout(&a.answer, area.w);
        let max = (full - area.h).max(0.0);
        v.ask_max.set(max);
        let scroll = v.ask_scroll.clamp(0.0, max);
        g.md_draw(area, scroll);
        if max > 0.0 {
            // Тень сверху: видно, что выше есть ещё текст (снизу фон подсвечен, там хватает полосы прокрутки).
            if scroll > 1.0 {
                g.grad_rrect(Rect::new(area.x, area.y, area.w, 14.0), 0.0, rgb(0x0b0b0d, 0.9), rgb(0x0b0b0d, 0.0));
            }
            let th = (area.h * area.h / full).max(18.0);
            let ty = area.y + (area.h - th) * (scroll / max);
            g.rrect(Rect::new(area.x + area.w + 4.0, ty, 3.0, th), 1.5, rgb(0xffffff, 0.25));
        }
    } else {
        g.text("Ответ появится здесь — по словам, по мере генерации", Font::Small, Rect::new(area.x, area.y, area.w, 16.0), rgb(DIM, 1.0));
    }

    // Подвал: новый разговор, копировать, статус.
    let fy = h - 21.0;
    let mut bxp = ox + P - 8.0;
    let mut buttons: Vec<(&str, Act)> = Vec::new();
    if a.turns > 0 || !a.question.is_empty() {
        buttons.push(("Новый разговор", Act::AskReset));
    }
    if !a.answer.is_empty() && !a.running {
        buttons.push(("Копировать ответ", Act::AskCopy));
    }
    for (label, act) in buttons {
        let bw = g.measure(label, Font::Small) + 16.0;
        let r = Rect::new(bxp, fy - 11.0, bw, 22.0);
        let hov = r.contains(v.mouse);
        g.rrect(r, 11.0, rgb(0xffffff, if hov { 0.12 } else { 0.05 }));
        g.text(label, Font::SmallC, r, if hov { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
        hits.push(Hit { r, act });
        bxp += bw + 8.0;
    }
    let model = MODELS.iter().find(|(k, _)| *k == c.ask_model).map(|(_, l)| *l).unwrap_or("Claude");
    let status = match (a.running, a.took) {
        (true, _) => format!("{model} пишет…"),
        (false, Some(t)) => format!("{model} · ответ за {} с · {}", dec1(t as f64), v.hotkey),
        _ => format!("{} — открыть и закрыть", v.hotkey),
    };
    let sw = g.measure(&status, Font::SmallR) + 4.0;
    g.text(&status, Font::SmallR, Rect::new(right - sw, fy - 9.0, sw, 18.0), rgb(DIM, 1.0));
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
    let (tw, th) = ((gw - 10.0) / 2.0, 68.0);
    let gb = 1024.0 * 1024.0 * 1024.0;
    let gpu = t.gpu.as_ref();
    let tiles: [(&str, String, Col, String, Option<&std::collections::VecDeque<f32>>, Option<f32>); 4] = [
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
            gpu.map(|g| format!("загрузка {}% · {} Вт", g.util, g.power_w.round())).unwrap_or("нет данных NVIDIA".into()),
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
    ];
    for (i, (label, value, vcol, sub, hist, frac)) in tiles.into_iter().enumerate() {
        let x = gx + (i % 2) as f32 * (tw + 10.0);
        let y = 46.0 + (i / 2) as f32 * (th + 10.0);
        g.rrect(Rect::new(x, y, tw, th), 12.0, rgb(0xffffff, 0.05));
        g.text(label, Font::Small, Rect::new(x + 12.0, y + 6.0, tw - 24.0, 15.0), rgb(GRAY, 1.0));
        g.text(&value, Font::Big, Rect::new(x + 12.0, y + 20.0, tw * 0.6, 28.0), vcol);
        g.text(&sub, Font::Small, Rect::new(x + 12.0, y + 47.0, tw - 24.0, 15.0), rgb(DIM, 1.0));
        if let Some(hist) = hist.filter(|h| h.len() > 1) {
            let (sx, sy, sw, sh) = (x + tw * 0.55, y + 22.0, tw * 0.45 - 12.0, 22.0);
            let n = hist.len();
            let pts: Vec<(f32, f32)> = hist.iter().enumerate().map(|(k, v)| (sx + sw * k as f32 / (n - 1) as f32, sy + sh - sh * (v / 100.0).clamp(0.0, 1.0))).collect();
            g.polyline(&pts, rgb(0x58a6ff, 0.9), 1.4);
        }
        if let Some(f) = frac {
            let r = Rect::new(x + tw * 0.5, y + 53.0, tw * 0.5 - 12.0, 4.0);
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

    if v.settings {
        let mut x = ox + P - 8.0;
        for (label, act) in [("Обновить сейчас", Act::Refresh), ("Закрыть программу", Act::Quit)] {
            let bw = g.measure(label, Font::Small) + 16.0;
            let r = Rect::new(x, fy - 11.0, bw, 22.0);
            let hov = r.contains(v.mouse);
            g.rrect(r, 11.0, rgb(0xffffff, if hov { 0.12 } else { 0.05 }));
            g.text(label, Font::SmallC, r, if hov { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
            hits.push(Hit { r, act });
            x += bw + 8.0;
        }
        return;
    }

    if v.mode != Mode::Ci {
        let mut text_w = w - 2.0 * P - 40.0;
        if v.mode == Mode::Sys {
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
