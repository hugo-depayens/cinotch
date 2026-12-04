//! «Система»: кольца лимита Claude (если он включён) и плитки железа — какие выбраны и в каком порядке.
use super::*;
use crate::conf::ALL_SYS;
use std::collections::VecDeque;

const TH: f32 = 52.0;
const GAP: f32 = 7.0;

/// Название плитки и пояснение для выбора.
pub fn tile_info(k: &str) -> (&'static str, &'static str) {
    match k {
        "claude" => ("Лимит Claude", "кольца 5 часов и недели"),
        "cpu" => ("Процессор", "температура и загрузка"),
        "gpu" => ("Видеокарта", "NVIDIA: нагрев, загрузка, ватты"),
        "ram" => ("Память", "сколько занято"),
        "vram" => ("Видеопамять", "память видеокарты"),
        "net" => ("Сеть", "скорость приёма и отдачи"),
        "battery" => ("Батарея", "заряд и питание"),
        "disk" => ("Диски", "свободное место"),
        "cores" => ("Ядра", "загрузка каждого потока"),
        "procs" => ("Программы", "кто грузит процессор"),
        "vpn" => ("VPN", "включён ли туннель или прокси"),
        "av" => ("Антивирус", "находки Microsoft Defender"),
        "uptime" => ("Без перезагрузки", "сколько работает Windows"),
        _ => ("", ""),
    }
}

enum Body {
    /// Крупное значение, справа — график или полоса.
    Value { value: String, col: Col, hist: Option<VecDeque<f32>>, frac: Option<f32> },
    Disks,
    Cores,
    Procs,
}

struct Tile {
    label: String,
    sub: String,
    body: Body,
    span: usize,
    act: Option<Act>,
}

fn gb(x: u64) -> String {
    let g = x as f64 / 1e9;
    if g >= 100.0 {
        format!("{} ГБ", g.round())
    } else {
        format!("{} ГБ", dec1(g))
    }
}

fn up_text(s: u64) -> String {
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 {
        format!("{d} д {h} ч")
    } else if h > 0 {
        format!("{h} ч {m} мин")
    } else {
        format!("{m} мин")
    }
}

fn val(value: String, col: Col) -> Body {
    Body::Value { value, col, hist: None, frac: None }
}

fn build(v: &View, c: &Config, t: &Telemetry, cols: usize) -> Vec<Tile> {
    let gbin = 1024.0 * 1024.0 * 1024.0;
    let gpu = t.gpu.as_ref();
    let white = rgb(WHITE, 1.0);
    let mut out = Vec::new();
    for key in ALL_SYS.iter().copied().filter(|k| *k != "claude" && c.sys_on(k)) {
        let label = tile_info(key).0.to_string();
        let tile = |sub: String, body: Body| Tile { label: label.clone(), sub, body, span: 1, act: None };
        out.push(match key {
            "cpu" => tile(
                format!("загрузка {}%", t.cpu_load.round()),
                Body::Value { value: t.cpu_temp.map(|x| format!("{}°", x.round())).unwrap_or("—".into()), col: t.cpu_temp.map(temp_color).unwrap_or(white), hist: Some(t.cpu_hist.clone()), frac: None },
            ),
            "gpu" => tile(
                gpu.map(|g| format!("{}% · {} Вт", g.util, g.power_w.round())).unwrap_or("нет данных NVIDIA".into()),
                Body::Value { value: gpu.map(|g| format!("{}°", g.temp)).unwrap_or("—".into()), col: gpu.map(|g| temp_color(g.temp as f32)).unwrap_or(white), hist: gpu.map(|_| t.gpu_hist.clone()), frac: None },
            ),
            "ram" => tile(
                format!("из {} ГБ", dec1(t.ram_total as f64 / gbin)),
                Body::Value { value: format!("{} ГБ", dec1(t.ram_used as f64 / gbin)), col: white, hist: None, frac: Some(t.ram_used as f32 / t.ram_total.max(1) as f32) },
            ),
            "vram" => tile(
                gpu.map(|g| format!("из {} ГБ", dec1(g.mem_total as f64 / gbin))).unwrap_or_default(),
                Body::Value { value: gpu.map(|g| format!("{} ГБ", dec1(g.mem_used as f64 / gbin))).unwrap_or("—".into()), col: white, hist: None, frac: gpu.map(|g| g.mem_used as f32 / g.mem_total.max(1) as f32) },
            ),
            "net" => tile(
                v.ex.net.map(|(_, u)| format!("↑ {}", rate(u))).unwrap_or("считаю…".into()),
                Body::Value { value: v.ex.net.map(|(d, _)| rate(d)).unwrap_or("—".into()), col: white, hist: (v.ex.net_hist.len() > 1).then(|| v.ex.net_hist.iter().copied().collect()), frac: None },
            ),
            "battery" => tile(
                match v.ex.battery {
                    Some((_, true)) => "заряжается".into(),
                    Some(_) => "от батареи".into(),
                    None => "от сети".into(),
                },
                Body::Value {
                    value: v.ex.battery.map(|(p, _)| format!("{p}%")).unwrap_or("—".into()),
                    col: match v.ex.battery {
                        Some((_, true)) => rgb(0x56d364, 1.0),
                        Some((p, false)) if p <= 20 => rgb(0xff7b72, 1.0),
                        _ => white,
                    },
                    hist: None,
                    frac: v.ex.battery.map(|(p, _)| p as f32 / 100.0),
                },
            ),
            "disk" => {
                let more = t.disks.len().saturating_sub(2);
                tile(if more > 0 { format!("ещё {more}") } else { "свободно".into() }, Body::Disks)
            }
            "cores" => {
                let max = t.cores.iter().copied().fold(0.0, f32::max);
                tile(if t.cores.is_empty() { "считаю…".into() } else { format!("{} · пик {}%", t.cores.len(), max.round()) }, Body::Cores)
            }
            "procs" => Tile { span: cols.min(2), ..tile("по загрузке процессора".into(), Body::Procs) },
            "vpn" => {
                let (value, col, sub) = match (&v.ex.vpn, &v.ex.proxy) {
                    (Some(n), _) => ("включён".to_string(), rgb(0x56d364, 1.0), n.clone()),
                    (None, Some(p)) => ("прокси".to_string(), rgb(0x58a6ff, 1.0), if p.is_empty() { "системный".into() } else { p.clone() }),
                    _ => ("нет".to_string(), rgb(GRAY, 1.0), "прямое подключение".into()),
                };
                tile(sub, val(value, col))
            }
            "av" => {
                let (value, col, sub) = match &t.av {
                    None => ("—".to_string(), rgb(GRAY, 1.0), "проверяю…".to_string()),
                    Some(a) => {
                        let week = a.threats.iter().filter(|x| v.now - x.at < 7 * 86400).collect::<Vec<_>>();
                        let open = week.iter().filter(|x| !x.done).count();
                        let product = a.products.iter().find(|p| p.1).or(a.products.first()).map(|p| p.0.clone()).unwrap_or("Defender".into());
                        let rt = match (a.realtime, a.sig_age) {
                            (Some(false), _) => " · защита выкл",
                            (_, Some(d)) if d > 7 => " · базы устарели",
                            _ => "",
                        };
                        if open > 0 {
                            (format!("{open} угроз"), rgb(0xff7b72, 1.0), format!("{product}{rt}"))
                        } else if !week.is_empty() {
                            (format!("{} за неделю", week.len()), rgb(0xd29922, 1.0), "обезврежено".to_string())
                        } else if a.realtime == Some(false) || a.products.iter().all(|p| !p.1) {
                            ("выкл".to_string(), rgb(0xd29922, 1.0), product)
                        } else {
                            ("чисто".to_string(), rgb(0x56d364, 1.0), format!("{product}{rt}"))
                        }
                    }
                };
                Tile { act: Some(Act::Defender), ..tile(sub, val(value, col)) }
            }
            "uptime" => tile("Windows".into(), val(up_text(v.ex.uptime), white)),
            _ => continue,
        });
    }
    out
}

/// Раскладка: (плитка, колонка, строка).
fn layout(tiles: &[Tile], cols: usize) -> Vec<(usize, usize, usize)> {
    let (mut col, mut row) = (0usize, 0usize);
    let mut out = Vec::new();
    for (i, t) in tiles.iter().enumerate() {
        if col + t.span > cols {
            col = 0;
            row += 1;
        }
        out.push((i, col, row));
        col += t.span;
        if col >= cols {
            col = 0;
            row += 1;
        }
    }
    out
}

pub fn sys_view(g: &Gfx, v: &View, c: &Config, t: &Telemetry, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) -> Option<String> {
    let top = 12.0;
    g.text("Система", Font::Title, Rect::new(ox + P, top, 90.0, 28.0), rgb(WHITE, 1.0));
    // «Плитки» — выбор, что показывать.
    let label = if v.ex.sys_setup { "Готово" } else { "Плитки" };
    let bw = g.measure(label, Font::SmallC) + 40.0;
    let br = Rect::new(ox + w - P - bw, top + 3.0, bw, 24.0);
    let hov = br.contains(v.mouse);
    g.rrect(br, 12.0, rgb(0xffffff, if hov || v.ex.sys_setup { 0.14 } else { 0.07 }));
    g.text(if v.ex.sys_setup { "\u{E73E}" } else { "\u{E713}" }, Font::Icon, Rect::new(br.x + 10.0, br.y, 16.0, br.h), rgb(WHITE, 0.85));
    g.text(label, Font::Small, Rect::new(br.x + 30.0, br.y, bw - 34.0, br.h), rgb(WHITE, 0.9));
    hits.push(Hit { r: br, act: Act::SysSetup });

    if v.ex.sys_setup {
        return setup(g, v, c, Rect::new(ox + P, 48.0, w - 2.0 * P, h - 78.0), hits);
    }
    let gname = t.gpu.as_ref().map(|g| g.name.clone()).unwrap_or_default();
    let sub = [t.cpu_name.clone(), gname].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    g.text(&sub, Font::Small, Rect::new(ox + P + 76.0, top + 1.0, br.x - ox - P - 86.0, 28.0), rgb(DIM, 1.0));

    let bx = ox + P;
    let rings = c.sys_on("claude");
    let cl = t.claude.as_ref();
    if rings {
        g.text("Claude Code", Font::Small, Rect::new(bx, 46.0, 200.0, 16.0), rgb(GRAY, 1.0));
        // На некоторых тарифах 5-часового лимита нет — тогда одно кольцо по центру.
        let mut wins: Vec<(&str, Option<crate::sys::Window>)> = Vec::new();
        if let Some(f) = cl.and_then(|c| c.five) {
            wins.push(("5 часов", Some(f)));
        }
        if cl.and_then(|c| c.week).is_some() || wins.is_empty() {
            wins.push(("неделя", cl.and_then(|c| c.week)));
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
    }

    let gx = if rings { bx + 228.0 } else { bx };
    let gw = ox + w - P - gx;
    let cols = if rings { 2 } else { 3 };
    let tw = (gw - 10.0 * (cols - 1) as f32) / cols as f32;
    let tiles = build(v, c, t, cols);
    if tiles.is_empty() {
        empty(g, Rect::new(gx, 46.0, gw, h - 80.0), "Плитки не выбраны — нажмите «Плитки» вверху");
    }
    let lay = layout(&tiles, cols);
    let rows = lay.last().map(|l| l.2 + 1).unwrap_or(0);
    let fit = (((h - 46.0 - 30.0) + GAP) / (TH + GAP)).floor().max(1.0) as usize;
    let scroll = v.ex.sys_scroll.min(rows.saturating_sub(fit));
    // Плитки растягиваются на свободную высоту (содержимое — по центру).
    let th = (((h - 46.0 - 30.0) + GAP) / fit as f32 - GAP).clamp(TH, 66.0);
    for &(i, col, row) in &lay {
        if row < scroll || row >= scroll + fit {
            continue;
        }
        let tile = &tiles[i];
        let x = gx + col as f32 * (tw + 10.0);
        let y = 46.0 + (row - scroll) as f32 * (th + GAP);
        let ww = tw * tile.span as f32 + 10.0 * (tile.span - 1) as f32;
        let r = Rect::new(x, y, ww, th);
        let hov = tile.act.is_some() && r.contains(v.mouse);
        g.rrect(r, 12.0, rgb(0xffffff, if hov { 0.09 } else { 0.05 }));
        if let Some(a) = &tile.act {
            hits.push(Hit { r, act: a.clone() });
        }
        draw_tile(g, t, tile, Rect::new(r.x, r.y + (th - TH) / 2.0, r.w, TH));
    }
    if rows > fit {
        // Полоса прокрутки справа от плиток.
        let track = Rect::new(ox + w - P + 6.0, 46.0, 3.0, fit as f32 * (th + GAP) - GAP);
        g.rrect(track, 1.5, rgb(0xffffff, 0.08));
        let th = track.h * fit as f32 / rows as f32;
        let ty = track.y + (track.h - th) * scroll as f32 / (rows - fit).max(1) as f32;
        g.rrect(Rect::new(track.x, ty, 3.0, th), 1.5, rgb(0xffffff, 0.35));
    }

    let more = if rows > fit { " · колесо — ещё плитки" } else { "" };
    if !rings {
        return Some(format!("щёлкните «Плитки», чтобы выбрать{more}"));
    }
    Some(match (cl, &t.claude_note) {
        (None, Some(n)) => n.clone(),
        (None, None) => "лимиты появятся после первого ответа в Claude Code".into(),
        (Some(c), Some(n)) => format!("лимиты на {} · {n}", clock(c.captured_at, v.now, v.tz)),
        (Some(c), None) if v.now - c.captured_at > 300 => format!("лимиты на {}{more}", clock(c.captured_at, v.now, v.tz)),
        (Some(_), None) => format!("лимиты Claude Code · обновлено только что{more}"),
    })
}

fn draw_tile(g: &Gfx, t: &Telemetry, tile: &Tile, r: Rect) {
    let (x, y, tw) = (r.x, r.y, r.w);
    g.text(&tile.label, Font::Small, Rect::new(x + 12.0, y + 5.0, tw * 0.5, 15.0), rgb(GRAY, 1.0));
    // Пояснение — справа от подписи, не наезжая на неё.
    let sx = (x + tw * 0.35).max(x + 12.0 + g.measure(&tile.label, Font::Small) + 10.0);
    g.text(&tile.sub, Font::SmallR, Rect::new(sx, y + 5.0, (x + tw - 12.0 - sx).max(0.0), 15.0), rgb(DIM, 1.0));
    match &tile.body {
        Body::Value { value, col, hist, frac } => {
            g.text(value, Font::Big, Rect::new(x + 12.0, y + 20.0, tw * 0.62, 28.0), *col);
            if let Some(hist) = hist.as_ref().filter(|h| h.len() > 1) {
                let sx = (x + tw * 0.55).max(x + 12.0 + g.measure(value, Font::Big) + 10.0);
                let (sy, sw, sh) = (y + 25.0, (x + tw - 12.0 - sx).max(20.0), 18.0);
                let n = hist.len();
                let pts: Vec<(f32, f32)> = hist.iter().enumerate().map(|(k, v)| (sx + sw * k as f32 / (n - 1) as f32, sy + sh - sh * (v / 100.0).clamp(0.0, 1.0))).collect();
                g.polyline(&pts, rgb(0x58a6ff, 0.9), 1.4);
            }
            if let Some(f) = frac {
                let b = Rect::new(x + tw * 0.55, y + 33.0, tw * 0.45 - 12.0, 5.0);
                g.rrect(b, 2.0, rgb(0xffffff, 0.12));
                g.rrect(Rect::new(b.x, b.y, (b.w * f.clamp(0.0, 1.0)).max(4.0), b.h), 2.0, level_color(f * 100.0));
            }
        }
        Body::Disks => {
            if t.disks.is_empty() {
                g.text("считаю…", Font::Small, Rect::new(x + 12.0, y + 24.0, tw - 24.0, 18.0), rgb(DIM, 1.0));
            }
            for (k, d) in t.disks.iter().take(2).enumerate() {
                let ly = y + 22.0 + k as f32 * 14.0;
                let used = 1.0 - d.free as f32 / d.total.max(1) as f32;
                g.text(&d.root, Font::Small, Rect::new(x + 12.0, ly, 24.0, 14.0), rgb(WHITE, 0.9));
                let freew = 62.0;
                let b = Rect::new(x + 38.0, ly + 5.0, (tw - 38.0 - freew - 16.0).max(10.0), 5.0);
                g.rrect(b, 2.0, rgb(0xffffff, 0.12));
                g.rrect(Rect::new(b.x, b.y, (b.w * used.clamp(0.0, 1.0)).max(4.0), b.h), 2.0, level_color(used * 100.0));
                g.text(&gb(d.free), Font::SmallR, Rect::new(x + tw - 12.0 - freew, ly, freew, 14.0), rgb(WHITE, 0.85));
            }
        }
        Body::Cores => {
            let n = t.cores.len().max(1);
            let area = Rect::new(x + 12.0, y + 22.0, tw - 24.0, 24.0);
            let bw = ((area.w - (n - 1) as f32 * 2.0) / n as f32).max(1.5);
            for (k, l) in t.cores.iter().enumerate() {
                let bh = (area.h * l / 100.0).max(2.0);
                let bx = area.x + k as f32 * (bw + 2.0);
                g.rrect(Rect::new(bx, area.y, bw, area.h), 1.0, rgb(0xffffff, 0.06));
                g.rrect(Rect::new(bx, area.y + area.h - bh, bw, bh), 1.0, level_color(*l));
            }
        }
        Body::Procs => {
            let per = if tile.span > 1 { 3 } else { 2 };
            if t.procs.is_empty() {
                g.text("считаю…", Font::Small, Rect::new(x + 12.0, y + 24.0, tw - 24.0, 18.0), rgb(DIM, 1.0));
            }
            if per == 3 {
                let cw = (tw - 24.0) / 3.0;
                for (k, p) in t.procs.iter().take(3).enumerate() {
                    let cx = x + 12.0 + k as f32 * cw;
                    let name = if p.count > 1 { format!("{} ×{}", p.name, p.count) } else { p.name.clone() };
                    g.text(&name, Font::Small, Rect::new(cx, y + 21.0, cw - 8.0, 15.0), rgb(WHITE, 0.95));
                    g.text(&format!("{}% · {}", dec1(p.cpu as f64), gb(p.mem)), Font::Tiny, Rect::new(cx, y + 35.0, cw - 8.0, 13.0), rgb(DIM, 1.0));
                }
            } else {
                for (k, p) in t.procs.iter().take(2).enumerate() {
                    let ly = y + 21.0 + k as f32 * 14.0;
                    g.text(&p.name, Font::Small, Rect::new(x + 12.0, ly, tw * 0.55, 14.0), rgb(WHITE, 0.9));
                    g.text(&format!("{}%", dec1(p.cpu as f64)), Font::SmallR, Rect::new(x + tw * 0.55, ly, tw * 0.45 - 12.0, 14.0), rgb(WHITE, 0.75));
                }
            }
        }
    }
}

/// Выбор плиток: щелчок — показать/скрыть; и острова антивируса и VPN.
fn setup(g: &Gfx, v: &View, c: &Config, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let cols = 3;
    let cw = (body.w - 16.0 * (cols - 1) as f32) / cols as f32;
    let rh = 26.0;
    for (i, k) in ALL_SYS.iter().enumerate() {
        let (x, y) = (body.x + (i % cols) as f32 * (cw + 16.0), body.y + (i / cols) as f32 * (rh + 2.0));
        let row = Rect::new(x - 6.0, y, cw + 6.0, rh);
        let blocked = *k == "claude" && !c.claude;
        if !blocked {
            row_bg(g, v, row);
            hits.push(Hit { r: row, act: Act::SysTile(i) });
        }
        let on = c.sys_tiles.iter().any(|t| t == k);
        let (name, _) = tile_info(k);
        g.text(name, Font::Body, Rect::new(x, y, cw - 40.0, rh), rgb(WHITE, if blocked { 0.35 } else { 1.0 }));
        switch(g, x + cw - 34.0, y + rh / 2.0, on && !blocked);
    }
    let y = body.y + ALL_SYS.len().div_ceil(cols) as f32 * (rh + 2.0) + 6.0;
    let opts: [(&str, bool, Act); 2] = [("Остров: антивирус что-то нашёл", c.av_alerts, Act::AvAlerts), ("Остров: VPN включился или отключился", c.vpn_alerts, Act::VpnAlerts)];
    let ow = (body.w - 16.0) / 2.0;
    for (k, (label, on, act)) in opts.into_iter().enumerate() {
        let x = body.x + k as f32 * (ow + 16.0);
        let row = Rect::new(x - 6.0, y, ow + 6.0, rh);
        row_bg(g, v, row);
        g.text(label, Font::Small, Rect::new(x, y, ow - 44.0, rh), rgb(WHITE, 0.9));
        switch(g, x + ow - 34.0, y + rh / 2.0, on);
        hits.push(Hit { r: row, act });
    }
    Some(if c.claude { "плиток больше, чем влезает, — колесо листает".into() } else { "Claude выключен — вместо колец три колонки плиток".into() })
}
