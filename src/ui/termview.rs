//! «Терминал»: вывод команд, подсказки фишками и строка ввода с серой подсказкой.
use super::*;
use crate::term::Kind;

const LH: f32 = 16.0;

#[derive(Clone, Default)]
pub struct TermView {
    /// Окно строк, кончающееся там, где сейчас прокрутка.
    pub lines: Vec<(String, Kind)>,
    pub total: usize,
    pub scroll: usize,
    pub cwd: String,
    pub running: bool,
    pub secs: f32,
    pub input: crate::edit::LineEdit,
    /// Что дописать серым (полная строка).
    pub ghost: Option<String>,
    pub chips: Vec<(String, String)>,
    pub shell: &'static str,
}

pub fn term_view(g: &mut Gfx, v: &View, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) {
    let t = &v.ex.term;
    let top = 12.0;
    let right = ox + w - P;
    g.text("Терминал", Font::Title, Rect::new(ox + P, top, 100.0, 28.0), rgb(WHITE, 1.0));
    // Справа: «Стоп» (пока идёт), «Очистить».
    let mut x = right;
    let cl = "Очистить";
    let cw = g.measure(cl, Font::SmallC) + 22.0;
    x -= cw;
    let r = Rect::new(x, top + 3.0, cw, 22.0);
    let hov = r.contains(v.mouse);
    g.rrect(r, 11.0, rgb(0xffffff, if hov { 0.12 } else { 0.05 }));
    g.text(cl, Font::SmallC, r, rgb(WHITE, if hov { 1.0 } else { 0.7 }));
    hits.push(Hit { r, act: Act::TermClear });
    if t.running {
        let label = format!("Стоп · {} с", t.secs as u32);
        let sw = g.measure(&label, Font::SmallC) + 22.0;
        x -= sw + 6.0;
        pill(g, v, Rect::new(x, top + 3.0, sw, 22.0), &label, 0xf85149, hits, Act::TermStop);
    }
    // Папка — между названием и кнопками.
    let cx = ox + P + 92.0;
    g.text(&format!("{} · {}", t.cwd, t.shell), Font::Small, Rect::new(cx, top + 1.0, (x - 10.0 - cx).max(0.0), 28.0), rgb(DIM, 1.0));

    // Строка ввода внизу, над ней — подсказки.
    let ib = Rect::new(ox + P, h - 60.0, w - 2.0 * P, 34.0);
    let chips_y = ib.y - 30.0;
    let out = Rect::new(ox + P, 46.0, w - 2.0 * P, chips_y - 6.0 - 46.0);
    hits.push(Hit { r: out, act: Act::TermFocus });

    // Вывод: снизу вверх, сколько влезает.
    let fit = (out.h / LH).floor().max(1.0) as usize;
    if t.total == 0 {
        g.text_wrap(
            "Пишите команды, как в PowerShell: ls, git status, ping 8.8.8.8, winget upgrade --all. Папка запоминается между командами. Tab — дописать серую подсказку, ↑ ↓ — прошлые команды, Ctrl+C — остановить, Ctrl+L — очистить.",
            Font::Small,
            Rect::new(out.x, out.y + 6.0, out.w * 0.8, out.h),
            rgb(GRAY, 1.0),
        );
    }
    let shown: Vec<&(String, Kind)> = t.lines.iter().rev().take(fit).collect();
    for (k, (line, kind)) in shown.iter().enumerate() {
        let y = out.y + out.h - (k + 1) as f32 * LH;
        let (text, col) = match kind {
            Kind::Cmd => (format!("› {line}"), rgb(0xd29922, 1.0)),
            Kind::Err => (line.clone(), rgb(0xff7b72, 0.95)),
            Kind::Info => (format!("  {}", crate::i18n::tr(line)), rgb(DIM, 1.0)),
            Kind::Out => (line.clone(), rgb(WHITE, 0.9)),
        };
        g.text(&text, Font::Mono, Rect::new(out.x, y, out.w - 10.0, LH), col);
    }
    if t.total > fit {
        let track = Rect::new(right + 6.0, out.y, 3.0, out.h);
        g.rrect(track, 1.5, rgb(0xffffff, 0.08));
        let th = (track.h * fit as f32 / t.total as f32).max(12.0);
        let max = (t.total - fit) as f32;
        let pos = (max - t.scroll as f32).clamp(0.0, max) / max.max(1.0);
        g.rrect(Rect::new(track.x, track.y + (track.h - th) * pos, 3.0, th), 1.5, rgb(0xffffff, 0.35));
    }
    if t.scroll > 0 {
        let label = format!("↓ ещё {} строк ниже", t.scroll);
        let lw = g.measure(&label, Font::SmallC) + 20.0;
        let r = Rect::new(out.x + out.w - lw, out.y + out.h - 22.0, lw, 20.0);
        g.rrect(r, 10.0, rgb(0x58a6ff, 0.3));
        g.text(&label, Font::SmallC, r, rgb(WHITE, 0.95));
    }

    // Подсказки: щелчок — подставить в строку.
    let mut hint: Option<String> = None;
    let mut cx = ib.x;
    for (i, (s, d)) in t.chips.iter().enumerate() {
        let label: String = if s.chars().count() > 34 { format!("{}…", s.chars().take(33).collect::<String>()) } else { s.clone() };
        let cw = g.measure(&label, Font::Small) + 20.0;
        if cx + cw > ib.x + ib.w {
            break;
        }
        let r = Rect::new(cx, chips_y, cw, 24.0);
        let hov = r.contains(v.mouse);
        g.rrect(r, 12.0, rgb(0xffffff, if hov { 0.14 } else { 0.06 }));
        g.text(&label, Font::Small, Rect::new(r.x + 10.0, r.y, r.w - 14.0, r.h), rgb(WHITE, if hov { 1.0 } else { 0.8 }));
        if hov {
            hint = Some(format!("{s} — {d}"));
        }
        hits.push(Hit { r, act: Act::TermPick(i) });
        cx += cw + 6.0;
    }

    // Строка ввода.
    let focus = v.focus;
    g.rrect(ib, 12.0, rgb(0xffffff, if focus { 0.09 } else { 0.06 }));
    if focus {
        g.rrect_stroke(ib.grow(-0.5), 11.5, rgb(0xd29922, 0.6), 1.0, false);
    }
    hits.push(Hit { r: ib, act: Act::TermFocus });
    g.text("›", Font::Title, Rect::new(ib.x + 12.0, ib.y, 14.0, ib.h), rgb(0xd29922, 1.0));
    let text = t.input.text();
    let tr = Rect::new(ib.x + 30.0, ib.y + (ib.h - 19.0) / 2.0, ib.w - 44.0, 19.0);
    if text.is_empty() {
        let ph = if t.running { "команда выполняется… можно набрать следующую" } else { "команда… например: git status" };
        g.text(ph, Font::Body, tr, rgb(DIM, 1.0));
    } else if let Some(gh) = t.ghost.as_ref().filter(|g| g.to_lowercase().starts_with(&text.to_lowercase()) && g.len() > text.len()) {
        // Серым — чем можно дописать (Tab).
        let tail: String = gh.chars().skip(text.chars().count()).collect();
        let gx = tr.x + g.field_width(&text);
        g.text(&tail, Font::Body, Rect::new(gx, tr.y - 1.0, (tr.x + tr.w - gx).max(0.0), 21.0), rgb(DIM, 0.9));
        g.text("Tab", Font::SmallC, Rect::new(ib.x + ib.w - 40.0, ib.y + 8.0, 30.0, 18.0), rgb(DIM, 1.0));
    }
    let blink = focus && (v.t * 2.0) as i64 % 2 == 0;
    g.field(&text, tr, 0.0, t.input.caret, t.input.selection(), blink, rgb(WHITE, 1.0));
    v.field.set(Some((tr, 0.0)));

    let foot = hint.unwrap_or_else(|| "Enter — выполнить · Tab — дописать · ↑ ↓ — история · Ctrl+C — стоп · Ctrl+L — очистить".into());
    g.text(&foot, Font::Small, Rect::new(ox + P, h - 22.0, w - 2.0 * P, 18.0), rgb(DIM, 1.0));
}
