//! «Инструменты»: порты, соединения, сеть, пипетка, свои плитки; и «Буфер» в «Кармане».
use super::*;
use crate::conf::ALL_TOOLS;
use crate::net::{filter_ok, service};

const RH: f32 = 25.0;

/// Видно ли строку при текущих «рутина» и фильтре.
fn port_shown(p: &crate::tools::Port, c: &Config, f: &str) -> bool {
    (c.show_routine || !p.routine) && filter_ok(f, &port_hay(p), &[p.port])
}

fn port_hay(p: &crate::tools::Port) -> String {
    format!(":{} {} {} {}", p.port, p.name, if p.local { "local локально" } else { "lan сеть network" }, if p.routine { "рутина routine" } else { "" })
}

fn conn_shown(x: &crate::net::Conn, c: &Config, f: &str) -> bool {
    (c.show_routine || !x.routine) && filter_ok(f, &conn_hay(x), &[x.rport])
}

fn conn_hay(x: &crate::net::Conn) -> String {
    format!("{} {}:{} {} {} {}", x.name, x.remote, x.rport, service(x.rport), if x.lan { "lan сеть" } else { "internet интернет" }, if x.routine { "рутина routine" } else { "" })
}

/// «Инструменты»: сверху разделы и быстрые переключатели (микрофон, не спать, выбор разделов).
pub(super) fn dev_view(g: &mut Gfx, v: &View, c: &Config, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) -> Option<String> {
    let on = c.tools_on();
    let f = v.ex.net_filter.as_str();
    let labels: Vec<String> = on
        .iter()
        .map(|&i| match ALL_TOOLS[i] {
            "ports" => format!("Порты · {}", v.ex.ports.iter().filter(|p| port_shown(p, c, "")).count()),
            "conns" => format!("Соединения · {}", v.ex.conns.iter().filter(|x| conn_shown(x, c, "")).count()),
            "net" => "Сеть".to_string(),
            "picker" => "Пипетка".to_string(),
            _ => "Плитки".to_string(),
        })
        .collect();
    let cur = if v.ex.dev_setup { usize::MAX } else { on.iter().position(|&i| i == v.ex.dev_tab).unwrap_or(0) };
    settings::chips_row(g, v, ox + P - 6.0, &labels, cur, hits, Act::DevTab);
    let chips_end = ox + P - 6.0 + labels.iter().map(|l| g.measure(l, Font::Bold) + 24.0).sum::<f32>();
    // Быстрые переключатели справа; тесно — только значки.
    let quick: Vec<(&str, &str, bool, u32, Act)> = [
        ("\u{E713}", "", v.ex.dev_setup, 0x58a6ff, Act::DevSetup),
        ("\u{E706}", "Не спать", c.keep_awake, 0xd29922, Act::KeepAwake),
        ("\u{E720}", if v.ex.mic_muted == Some(true) { "Микр. выкл" } else { "Микрофон" }, v.ex.mic_muted == Some(true), 0xf85149, Act::MicToggle),
    ]
    .into_iter()
    .filter(|q| !(v.ex.mic_muted.is_none() && q.4 == Act::MicToggle))
    .collect();
    let full: f32 = quick.iter().map(|q| if q.1.is_empty() { 30.0 } else { g.measure(q.1, Font::SmallC) + 40.0 } + 6.0).sum();
    let icons_only = ox + w - P - full < chips_end + 8.0;
    let mut x = ox + w - P;
    for (icon, label, on, col, act) in quick {
        let label = if icons_only { "" } else { label };
        let tw = if label.is_empty() { 30.0 } else { g.measure(label, Font::SmallC) + 40.0 };
        x -= tw;
        let r = Rect::new(x, 14.0, tw, 24.0);
        let hov = r.contains(v.mouse);
        g.rrect(r, 12.0, if on { rgb(col, if hov { 0.55 } else { 0.38 }) } else { rgb(0xffffff, if hov { 0.12 } else { 0.06 }) });
        let ir = if label.is_empty() { r } else { Rect::new(r.x + 8.0, r.y, 18.0, r.h) };
        g.text(icon, Font::Icon, ir, rgb(WHITE, if on { 1.0 } else { 0.7 }));
        if !label.is_empty() {
            g.text(label, Font::Small, Rect::new(r.x + 28.0, r.y, r.w - 32.0, r.h), rgb(WHITE, if on { 1.0 } else { 0.75 }));
        }
        hits.push(Hit { r, act });
        x -= 6.0;
    }
    let body = Rect::new(ox + P, 50.0, w - 2.0 * P, h - 50.0 - 40.0);
    if v.ex.dev_setup {
        return setup_view(g, v, c, body, hits);
    }
    match ALL_TOOLS[on.get(cur).copied().unwrap_or(0)] {
        "ports" => ports_view(g, v, c, f, body, hits),
        "conns" => conns_view(g, v, c, f, body, hits),
        "net" => net_view(g, v, c, body, hits),
        "picker" => colors_view(g, v, body, hits),
        _ => tiles_view(g, v, body, hits),
    }
}

/// Какие разделы показывать и показывать ли рутину.
fn setup_view(g: &Gfx, v: &View, c: &Config, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let names = [("Порты", "кто слушает порты: dev-серверы, базы"), ("Соединения", "какая программа куда подключена"), ("Сеть", "адрес в локальной сети, шлюз, DNS"), ("Пипетка", "цвет под курсором"), ("Плитки", "свои команды, как xbar")];
    let colw = (body.w - 28.0) / 2.0;
    for (i, (name, sub)) in names.iter().enumerate() {
        let (x, y) = if i < 3 { (body.x, body.y + i as f32 * 30.0) } else { (body.x + colw + 28.0, body.y + (i - 3) as f32 * 30.0) };
        let row = Rect::new(x - 8.0, y, colw + 8.0, 28.0);
        row_bg(g, v, row);
        let on = c.tools.iter().any(|t| t == ALL_TOOLS[i]);
        g.text(name, Font::Body, Rect::new(x, y, colw * 0.4, 28.0), rgb(WHITE, 1.0));
        g.text(sub, Font::Small, Rect::new(x + colw * 0.4, y, colw * 0.6 - 44.0, 28.0), rgb(DIM, 1.0));
        switch(g, x + colw - 34.0, y + 14.0, on);
        hits.push(Hit { r: row, act: Act::ToolToggle(i) });
    }
    let (x, y) = (body.x + colw + 28.0, body.y + 2.0 * 30.0);
    let row = Rect::new(x - 8.0, y, colw + 8.0, 28.0);
    row_bg(g, v, row);
    g.text("Показывать рутину", Font::Body, Rect::new(x, y, colw * 0.5, 28.0), rgb(WHITE, 1.0));
    g.text("службы, Docker, IDE", Font::Small, Rect::new(x + colw * 0.5, y, colw * 0.5 - 44.0, 28.0), rgb(DIM, 1.0));
    switch(g, x + colw - 34.0, y + 14.0, c.show_routine);
    hits.push(Hit { r: row, act: Act::Routine });
    Some("выключенный раздел не опрашивается · значок шестерёнки — вернуться".into())
}

/// Строка фильтра, «рутина» и адрес в сети.
fn filter_bar(g: &Gfx, v: &View, c: &Config, body: Rect, hidden: usize, hits: &mut Vec<Hit>) {
    let r = Rect::new(body.x - 4.0, body.y, (body.w * 0.38).min(300.0), 26.0);
    let editing = v.ex.edit.as_ref().filter(|(t, _)| *t == EditTarget::NetFilter).map(|(_, e)| e);
    if editing.is_none() && !v.ex.net_filter.is_empty() {
        g.rrect(r, 10.0, rgb(0x58a6ff, if r.contains(v.mouse) { 0.22 } else { 0.16 }));
        g.text("\u{E71C}", Font::Icon, Rect::new(r.x + 8.0, r.y, 18.0, r.h), rgb(0x58a6ff, 1.0));
        g.text(&v.ex.net_filter, Font::Body, Rect::new(r.x + 30.0, r.y, r.w - 60.0, r.h), rgb(WHITE, 1.0));
        hits.push(Hit { r, act: Act::Edit(EditTarget::NetFilter) });
        let x = Rect::new(r.x + r.w - 26.0, r.y + 2.0, 22.0, 22.0);
        g.text("\u{E711}", Font::Icon, x, rgb(if x.contains(v.mouse) { 0xff7b72 } else { GRAY }, 1.0));
        hits.push(Hit { r: x, act: Act::FilterClear });
    } else {
        edit_box(g, v, r, editing, "Фильтр: node  3000  !chrome", hits, Act::Edit(EditTarget::NetFilter));
    }
    let mut x = r.x + r.w + 8.0;
    let label = if c.show_routine { "Рутина видна".to_string() } else if hidden > 0 { format!("Рутина скрыта · {hidden}") } else { "Рутина скрыта".to_string() };
    let tw = g.measure(&label, Font::SmallC) + 22.0;
    let rr = Rect::new(x, body.y + 1.0, tw, 24.0);
    let hov = rr.contains(v.mouse);
    g.rrect(rr, 12.0, rgb(0xffffff, if hov { 0.12 } else { 0.06 }));
    g.text(&label, Font::SmallC, rr, rgb(WHITE, if c.show_routine { 1.0 } else { 0.7 }));
    hits.push(Hit { r: rr, act: Act::Routine });
    x += tw + 8.0;
    if let Some(ip) = &v.ex.lan_ip {
        let t = format!("IP {ip}");
        let tw = g.measure(&t, Font::SmallC) + 22.0;
        let ri = Rect::new((body.x + body.w - tw).max(x), body.y + 1.0, tw, 24.0);
        let hov = ri.contains(v.mouse);
        g.rrect(ri, 12.0, rgb(0x3fb950, if hov { 0.30 } else { 0.16 }));
        g.text(&t, Font::SmallC, ri, rgb(WHITE, 0.95));
        hits.push(Hit { r: ri, act: Act::Copy(ip.clone()) });
    }
}

/// Сколько строк влезает, с какой начинать и полоска прокрутки справа.
fn scroll_window(g: &Gfx, area: Rect, total: usize, scroll: usize) -> (usize, usize) {
    let fit = ((area.h / RH) as usize).max(1);
    let start = scroll.min(total.saturating_sub(fit));
    if total > fit {
        let track = Rect::new(area.x + area.w + 6.0, area.y, 3.0, area.h);
        g.rrect(track, 1.5, rgb(0xffffff, 0.06));
        let th = (area.h * fit as f32 / total as f32).max(16.0);
        let ty = area.y + (area.h - th) * start as f32 / (total - fit) as f32;
        g.rrect(Rect::new(track.x, ty, 3.0, th), 1.5, rgb(0xffffff, 0.35));
    }
    (start, fit)
}

fn more_hint(total: usize, start: usize, fit: usize, base: &str) -> String {
    if total > fit {
        format!("{}–{} из {total} · колесо — прокрутка · {base}", start + 1, (start + fit).min(total))
    } else {
        base.to_string()
    }
}

fn ports_view(g: &Gfx, v: &View, c: &Config, f: &str, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let hidden = if c.show_routine { 0 } else { v.ex.ports.iter().filter(|p| p.routine).count() };
    filter_bar(g, v, c, body, hidden, hits);
    let area = Rect::new(body.x, body.y + 34.0, body.w, body.h - 34.0);
    let list: Vec<(usize, &crate::tools::Port)> = v.ex.ports.iter().enumerate().filter(|(_, p)| port_shown(p, c, f)).collect();
    if list.is_empty() {
        let t = if !f.is_empty() { "По фильтру ничего — сотрите его крестиком" } else { "Никто не слушает порты — запустите dev-сервер, он появится здесь" };
        empty(g, area, t);
        return None;
    }
    let (start, fit) = scroll_window(g, area, list.len(), v.ex.dev_scroll);
    for (k, (i, p)) in list.iter().skip(start).take(fit).enumerate() {
        let y = area.y + k as f32 * RH;
        let row = Rect::new(area.x - 8.0, y, area.w + 16.0, RH - 2.0);
        let hov = row_bg(g, v, row);
        let a = if p.routine { 0.5 } else { 1.0 };
        g.text(&format!(":{}", p.port), Font::Bold, Rect::new(area.x, y, 64.0, RH - 2.0), rgb(WHITE, a));
        g.text(&p.name, Font::Body, Rect::new(area.x + 70.0, y, area.w * 0.3, RH - 2.0), rgb(WHITE, 0.85 * a));
        let wide = if p.routine { "служебный" } else if p.local { "только этот ПК" } else { "видно в сети" };
        let col = if p.routine || p.local { DIM } else { 0xd29922 };
        g.text(wide, Font::Small, Rect::new(area.x + 76.0 + area.w * 0.3, y, 130.0, RH - 2.0), rgb(col, 1.0));
        if hov || v.ex.port_confirm == Some(p.port) {
            let confirm = v.ex.port_confirm == Some(p.port);
            let mut x = area.x + area.w;
            if !p.routine {
                let stop = if confirm { "Точно стоп?" } else { "Стоп" };
                let sw = g.measure(stop, Font::SmallC) + 20.0;
                x -= sw;
                pill(g, v, Rect::new(x, y + 2.0, sw, RH - 6.0), stop, 0xf85149, hits, Act::PortStop(*i));
                x -= 6.0;
            }
            if !confirm {
                let ow = g.measure("Открыть", Font::SmallC) + 20.0;
                x -= ow;
                pill(g, v, Rect::new(x, y + 2.0, ow, RH - 6.0), "Открыть", 0x58a6ff, hits, Act::PortOpen(p.port));
                if !p.local && v.ex.lan_ip.is_some() {
                    let lw = g.measure("Ссылка для телефона", Font::SmallC) + 20.0;
                    x -= lw + 6.0;
                    pill(g, v, Rect::new(x, y + 2.0, lw, RH - 6.0), "Ссылка для телефона", 0x3fb950, hits, Act::PortLan(p.port));
                }
            }
        }
    }
    Some(more_hint(list.len(), start, fit, "«Стоп» закрывает программу, которая держит порт"))
}

fn conns_view(g: &Gfx, v: &View, c: &Config, f: &str, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let hidden = if c.show_routine { 0 } else { v.ex.conns.iter().filter(|x| x.routine).count() };
    filter_bar(g, v, c, body, hidden, hits);
    let area = Rect::new(body.x, body.y + 34.0, body.w, body.h - 34.0);
    let list: Vec<&crate::net::Conn> = v.ex.conns.iter().filter(|x| conn_shown(x, c, f)).collect();
    if list.is_empty() {
        let t = if !f.is_empty() { "По фильтру ничего — сотрите его крестиком" } else { "Программы сейчас никуда не подключены" };
        empty(g, area, t);
        return None;
    }
    let (start, fit) = scroll_window(g, area, list.len(), v.ex.dev_scroll);
    for (k, x) in list.iter().skip(start).take(fit).enumerate() {
        let y = area.y + k as f32 * RH;
        let row = Rect::new(area.x - 8.0, y, area.w + 16.0, RH - 2.0);
        row_bg(g, v, row);
        let a = if x.routine { 0.5 } else { 1.0 };
        let name = x.name.trim_end_matches(".exe");
        g.text(name, Font::Bold, Rect::new(area.x, y, area.w * 0.22, RH - 2.0), rgb(WHITE, a));
        if x.count > 1 {
            g.text(&format!("×{}", x.count), Font::SmallR, Rect::new(area.x + area.w * 0.22, y, 34.0, RH - 2.0), rgb(DIM, 1.0));
        }
        let addr = if x.remote.contains(':') { format!("[{}]:{}", x.remote, x.rport) } else { format!("{}:{}", x.remote, x.rport) };
        g.text(&addr, Font::Body, Rect::new(area.x + area.w * 0.22 + 40.0, y, area.w * 0.42, RH - 2.0), rgb(WHITE, 0.85 * a));
        g.text(service(x.rport), Font::Small, Rect::new(area.x + area.w * 0.68, y, area.w * 0.14, RH - 2.0), rgb(GRAY, 1.0));
        let (tag, col) = if x.routine && !x.lan { ("служебное", DIM) } else if x.lan { ("локальная сеть", 0x3fb950) } else { ("интернет", 0x58a6ff) };
        g.text(tag, Font::SmallR, Rect::new(area.x + area.w * 0.82, y, area.w * 0.18, RH - 2.0), rgb(col, a));
        hits.push(Hit { r: row, act: Act::Copy(format!("{}:{}", x.remote, x.rport)) });
    }
    Some(more_hint(list.len(), start, fit, "щелчок — скопировать адрес"))
}

fn net_view(g: &Gfx, v: &View, c: &Config, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    // Главное — адрес этого компьютера в локальной сети, крупно.
    let top = Rect::new(body.x - 8.0, body.y - 2.0, body.w * 0.5, 44.0);
    match &v.ex.lan_ip {
        Some(ip) => {
            row_bg(g, v, top);
            g.text("Адрес в локальной сети", Font::Small, Rect::new(body.x, body.y - 2.0, 260.0, 16.0), rgb(GRAY, 1.0));
            g.text(ip, Font::Big, Rect::new(body.x, body.y + 12.0, body.w * 0.5, 30.0), rgb(WHITE, 1.0));
            hits.push(Hit { r: top, act: Act::Copy(ip.clone()) });
        }
        None => g.text("Нет подключения к сети", Font::Bold, Rect::new(body.x, body.y, body.w * 0.5, 40.0), rgb(GRAY, 1.0)),
    }
    // Внешний адрес — только по нажатию (это запрос в интернет).
    let pr = Rect::new(body.x + body.w * 0.55, body.y - 4.0, body.w * 0.45, 28.0);
    // Под ним — VPN или прокси, если включены.
    {
        let (t, col) = match (&v.ex.vpn, &v.ex.proxy) {
            (Some(n), _) => (format!("VPN · {n}"), 0x56d364),
            (None, Some(p)) if !p.is_empty() => (format!("прокси · {p}"), 0x58a6ff),
            (None, Some(_)) => ("системный прокси".to_string(), 0x58a6ff),
            _ => ("без VPN".to_string(), GRAY),
        };
        let tw = (g.measure(&t, Font::Small) + 34.0).min(pr.w);
        let r = Rect::new(pr.x + pr.w - tw, pr.y + 28.0, tw, 20.0);
        g.rrect(r, 10.0, rgb(col, 0.16));
        g.text("\u{E705}", Font::Icon, Rect::new(r.x + 6.0, r.y, 16.0, r.h), rgb(col, 1.0));
        g.text(&t, Font::Small, Rect::new(r.x + 24.0, r.y, r.w - 30.0, r.h), rgb(WHITE, 0.9));
    }
    match v.ex.public_ip.as_deref() {
        None => {
            let lw = g.measure("Узнать внешний IP", Font::SmallC) + 24.0;
            pill(g, v, Rect::new(pr.x + pr.w - lw, pr.y + 2.0, lw, 24.0), "Узнать внешний IP", 0x58a6ff, hits, Act::PublicIp);
        }
        Some("…") => g.text("узнаю внешний IP…", Font::SmallR, pr, rgb(GRAY, 1.0)),
        Some(ip) => {
            let t = format!("внешний IP {ip}");
            let tw = g.measure(&t, Font::SmallC) + 22.0;
            let r = Rect::new(pr.x + pr.w - tw, pr.y + 2.0, tw, 24.0);
            g.rrect(r, 12.0, rgb(0x58a6ff, if r.contains(v.mouse) { 0.30 } else { 0.16 }));
            g.text(&t, Font::SmallC, r, rgb(WHITE, 0.95));
            hits.push(Hit { r, act: Act::Copy(ip.to_string()) });
        }
    }
    let area = Rect::new(body.x, body.y + 50.0, body.w, body.h - 50.0);
    let list: Vec<&crate::net::Adapter> = v.ex.adapters.iter().filter(|a| c.show_routine || !a.routine).collect();
    let (start, fit) = scroll_window(g, area, list.len(), v.ex.dev_scroll);
    for (k, a) in list.iter().skip(start).take(fit).enumerate() {
        let y = area.y + k as f32 * RH;
        let row = Rect::new(area.x - 8.0, y, area.w + 16.0, RH - 2.0);
        row_bg(g, v, row);
        let al = if a.routine { 0.5 } else { 1.0 };
        let icon = if a.vpn { "\u{E705}" } else if a.wifi { "\u{E701}" } else { "\u{E839}" };
        g.text(icon, Font::Icon, Rect::new(area.x, y, 18.0, RH - 2.0), rgb(WHITE, 0.7 * al));
        g.text(&a.name, Font::Bold, Rect::new(area.x + 24.0, y, area.w * 0.2, RH - 2.0), rgb(WHITE, al));
        let ip = a.ipv4.first().or(a.ipv6.first()).cloned().unwrap_or_default();
        g.text(&ip, Font::Body, Rect::new(area.x + 30.0 + area.w * 0.2, y, area.w * 0.17, RH - 2.0), rgb(WHITE, 0.9 * al));
        let gw = a.gateway.as_ref().map(|g| format!("шлюз {g}")).unwrap_or_default();
        g.text(&gw, Font::Small, Rect::new(area.x + 30.0 + area.w * 0.38, y, area.w * 0.19, RH - 2.0), rgb(GRAY, al));
        let dns = if a.dns.is_empty() { String::new() } else { format!("DNS {}", a.dns.join(", ")) };
        g.text(&dns, Font::Small, Rect::new(area.x + 30.0 + area.w * 0.57, y, area.w * 0.25, RH - 2.0), rgb(GRAY, al));
        if a.mbps > 0 {
            let sp = if a.mbps >= 1000 { format!("{} Гбит/с", a.mbps / 1000) } else { format!("{} Мбит/с", a.mbps) };
            g.text(&sp, Font::SmallR, Rect::new(area.x + area.w * 0.84, y, area.w * 0.16, RH - 2.0), rgb(DIM, 1.0));
        }
        if !ip.is_empty() {
            hits.push(Hit { r: row, act: Act::Copy(ip) });
        }
    }
    let hidden = if c.show_routine { 0 } else { v.ex.adapters.iter().filter(|a| a.routine).count() };
    let base = if hidden > 0 { format!("щелчок — скопировать адрес · виртуальных адаптеров скрыто: {hidden}") } else { "щелчок — скопировать адрес".to_string() };
    Some(more_hint(list.len(), start, fit, &base))
}

fn colors_view(g: &Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let key = v.ex.keys.get(3).cloned().unwrap_or_default();
    if v.ex.colors.is_empty() {
        let hint = if key == "выкл" || key.is_empty() { "Пипетка выключена — включите сочетание в настройках, раздел «Клавиши»".to_string() } else { format!("Наведите курсор на любую точку экрана и нажмите {key} — цвет скопируется") };
        empty(g, body, &hint);
        return None;
    }
    let n = 8usize;
    let gap = 10.0;
    let sw = (body.w - gap * (n as f32 - 1.0)) / n as f32;
    for (i, hex) in v.ex.colors.iter().take(n).enumerate() {
        let r = Rect::new(body.x + i as f32 * (sw + gap), body.y + 4.0, sw, sw.min(body.h - 30.0));
        let hov = r.contains(v.mouse);
        let col = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
        g.rrect(r, 10.0, rgb(col, 1.0));
        g.rrect_stroke(r, 10.0, rgb(WHITE, if hov { 0.9 } else { 0.14 }), if hov { 1.5 } else { 1.0 }, false);
        g.text(hex, Font::SmallC, Rect::new(r.x - 4.0, r.y + r.h + 4.0, r.w + 8.0, 18.0), rgb(WHITE, if hov { 1.0 } else { 0.75 }));
        hits.push(Hit { r, act: Act::ColorCopy(i) });
    }
    Some(format!("{key} — цвет под курсором · щелчок по образцу — скопировать снова"))
}

/// Свои плитки: вывод команд из config.json, щелчок — выполнить сейчас.
fn tiles_view(g: &Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    if v.ex.tiles.is_empty() {
        g.text("Свои плитки — как xbar: команда и как часто её запускать (в секундах).", Font::SmallC, Rect::new(body.x, body.y + 26.0, body.w, 18.0), rgb(GRAY, 1.0));
        g.text(r#"config.json → "widgets": [{"name": "IP", "cmd": "curl -s ifconfig.me", "every": 300}]"#, Font::SmallC, Rect::new(body.x, body.y + 48.0, body.w, 18.0), rgb(DIM, 1.0));
        let r = Rect::new(body.x + body.w / 2.0 - 84.0, body.y + 82.0, 168.0, 24.0);
        pill(g, v, r, "Открыть файл настроек", 0x58a6ff, hits, Act::OpenConfig);
        return None;
    }
    let cols = 4usize;
    let gap = 10.0;
    let tw = (body.w - gap * (cols as f32 - 1.0)) / cols as f32;
    let th = 58.0;
    for (i, t) in v.ex.tiles.iter().take(8).enumerate() {
        let r = Rect::new(body.x + (i % cols) as f32 * (tw + gap), body.y + (i / cols) as f32 * (th + gap), tw, th);
        let hov = r.contains(v.mouse);
        g.rrect(r, 12.0, rgb(0xffffff, if hov { 0.10 } else { 0.05 }));
        g.text(&t.name, Font::Small, Rect::new(r.x + 12.0, r.y + 6.0, r.w - 24.0, 18.0), rgb(GRAY, 1.0));
        let (text, col) = if t.at == 0 { ("…".to_string(), rgb(DIM, 1.0)) } else { (t.text.clone(), if t.ok { rgb(WHITE, 1.0) } else { rgb(0xff7b72, 1.0) }) };
        g.text(&text, Font::Bold, Rect::new(r.x + 12.0, r.y + 26.0, r.w - 24.0, 24.0), col);
        hits.push(Hit { r, act: Act::TileRun(i) });
    }
    Some("щелчок по плитке — выполнить сейчас · команды из config.json, ключ widgets".into())
}

/// «Буфер» в «Кармане»: последние 20 копирований текста, только в памяти.
pub(super) fn clips_view(g: &mut Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    // Справа в строке вкладок — «Общий буфер» (с другими своими компьютерами).
    let label = if v.ex.clip_setup { "Готово".to_string() } else if v.ex.clip_sync { "Общий буфер · вкл".to_string() } else { "Общий буфер".to_string() };
    let bw = g.measure(&label, Font::SmallC) + 22.0;
    let bx = if v.ex.clip_setup { body.x + body.w - bw } else { body.x + body.w - 74.0 - 8.0 - bw };
    let br = Rect::new(bx, 15.0, bw, 22.0);
    let hov = br.contains(v.mouse);
    let col = if v.ex.clip_sync { 0x56d364 } else { 0xffffff };
    g.rrect(br, 11.0, rgb(col, if hov || v.ex.clip_setup { 0.22 } else { 0.1 }));
    g.text(&label, Font::SmallC, br, rgb(WHITE, 0.9));
    hits.push(Hit { r: br, act: Act::ClipSetup });
    if v.ex.clip_setup {
        return clip_sync_view(g, v, body, hits);
    }
    if v.ex.clips.is_empty() {
        empty(g, body, "Скопируйте текст, картинку или файлы где угодно — в программе, по RDP, в виртуалке — они появятся здесь (пароли из менеджеров паролей не попадают)");
        return v.ex.clip_status.clone();
    }
    let rh = 24.0;
    let fit = (body.h / rh) as usize;
    let first = v.ex.clip_sel.map(|s| s.saturating_sub(fit - 1)).unwrap_or(0);
    for (i, clip) in v.ex.clips.iter().enumerate().skip(first).take(fit) {
        let (at, src) = (&clip.at, &clip.src);
        let y = body.y + (i - first) as f32 * rh;
        let row = Rect::new(body.x - 8.0, y, body.w + 16.0, rh - 2.0);
        let sel = v.ex.clip_sel == Some(i);
        if sel {
            g.rrect(row, 10.0, rgb(0xd29922, 0.22));
        }
        let hov = row_bg(g, v, row);
        let line = clip.line();
        let mut tx = body.x;
        // В режиме выбора — номер для быстрой вставки (1–9).
        if v.ex.clip_sel.is_some() && i < 9 {
            g.text(&format!("{}", i + 1), Font::SmallC, Rect::new(tx - 4.0, y, 16.0, rh - 2.0), rgb(if sel { 0xd29922 } else { GRAY }, 1.0));
            tx += 16.0;
        }
        // Картинка — миниатюрой, файлы — значком.
        match &clip.data {
            crate::clip::ClipData::Image { bmp, id, .. } => {
                let r = Rect::new(tx, y + 2.0, 34.0, rh - 6.0);
                if g.art(&format!("clip:{id}"), Some(bmp), r, 4.0).is_none() {
                    g.text("\u{EB9F}", Font::Icon, r, rgb(WHITE, 0.7));
                }
                tx += 42.0;
            }
            crate::clip::ClipData::Files(f) => {
                g.text(if f.len() > 1 { "\u{E8B7}" } else { "\u{E7C3}" }, Font::Icon, Rect::new(tx, y, 18.0, rh - 2.0), rgb(0xd29922, 0.9));
                tx += 24.0;
            }
            _ => {}
        }
        // Откуда пришло: RDP, виртуалка, другой свой компьютер.
        if !src.is_empty() {
            let tw = g.measure(src, Font::Small) + 14.0;
            let r = Rect::new(tx, y + 3.0, tw, rh - 8.0);
            g.rrect(r, 8.0, rgb(0x58a6ff, 0.2));
            g.text(src, Font::SmallC, r, rgb(0x9ecbff, 1.0));
            tx += tw + 8.0;
        }
        g.text(&line, Font::Body, Rect::new(tx, y, body.x + body.w - 90.0 - tx, rh - 2.0), rgb(WHITE, 0.92));
        g.text(&ago(v.now - at), Font::SmallR, Rect::new(body.x + body.w - 84.0, y, 56.0, rh - 2.0), rgb(DIM, 1.0));
        hits.push(Hit { r: row, act: Act::ClipCopy(i) });
        if hov {
            let x = Rect::new(body.x + body.w - 22.0, y, 22.0, 22.0);
            g.text("\u{E711}", Font::Icon, x, rgb(if x.contains(v.mouse) { 0xff7b72 } else { GRAY }, 1.0));
            hits.push(Hit { r: x, act: Act::ClipDelete(i) });
        }
    }
    let r = Rect::new(body.x + body.w - 74.0, 15.0, 74.0, 22.0);
    let hov = r.contains(v.mouse);
    g.rrect(r, 11.0, rgb(0xffffff, if hov { 0.12 } else { 0.05 }));
    g.text("Очистить", Font::SmallC, r, rgb(WHITE, if hov { 1.0 } else { 0.7 }));
    hits.push(Hit { r, act: Act::ClipClear });
    if v.ex.clip_sel.is_some() {
        return Some("↑ ↓ — выбрать · Enter или 1–9 — вставить туда, где вы были · Delete — убрать · Esc — закрыть".into());
    }
    let key = v.ex.keys.get(5).filter(|k| !k.is_empty() && *k != "выкл").map(|k| format!("{k} — выбрать и вставить · ")).unwrap_or_default();
    Some(v.ex.clip_status.clone().unwrap_or_else(|| format!("щелчок — скопировать снова · {key}хранится только в памяти")))
}

/// Общий буфер: код связки и свои компьютеры (сервер по RDP, виртуалка, второй ноутбук).
fn clip_sync_view(g: &Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    let rh = 30.0;
    let lw = 150.0;
    // Включить.
    let row = Rect::new(body.x - 8.0, body.y, body.w * 0.5, rh - 2.0);
    row_bg(g, v, row);
    g.text("Общий буфер", Font::Body, Rect::new(body.x, body.y, lw, rh - 2.0), rgb(WHITE, 1.0));
    switch(g, body.x + body.w * 0.5 - 44.0, body.y + (rh - 2.0) / 2.0, v.ex.clip_sync);
    hits.push(Hit { r: row, act: Act::ClipSync });
    let me = match &v.ex.lan_ip {
        Some(ip) => format!("этот компьютер: {} · {ip}", v.ex.host),
        None => format!("этот компьютер: {} · нет сети", v.ex.host),
    };
    g.text(&me, Font::SmallR, Rect::new(body.x + body.w * 0.5, body.y, body.w * 0.5, rh - 2.0), rgb(GRAY, 1.0));
    if let Some(ip) = &v.ex.lan_ip {
        hits.push(Hit { r: Rect::new(body.x + body.w * 0.5, body.y, body.w * 0.5, rh - 2.0), act: Act::Copy(ip.clone()) });
    }

    // Код связки.
    let y = body.y + rh;
    g.text("Код связки", Font::Body, Rect::new(body.x, y, lw, rh - 2.0), rgb(WHITE, 0.85));
    let editing = |t: EditTarget| v.ex.edit.as_ref().filter(|(x, _)| *x == t).map(|(_, e)| e);
    let fx = body.x + lw;
    if let Some(e) = editing(EditTarget::ClipCode) {
        edit_box(g, v, Rect::new(fx, y + 1.0, 220.0, rh - 4.0), Some(e), "код с другого компьютера", hits, Act::Edit(EditTarget::ClipCode));
    } else {
        let code = if v.ex.clip_code.is_empty() { "нет — нажмите «Новый»".to_string() } else { v.ex.clip_code.clone() };
        g.text(&code, Font::Bold, Rect::new(fx, y, 200.0, rh - 2.0), rgb(if v.ex.clip_code.is_empty() { GRAY } else { WHITE }, 1.0));
        let pills: Vec<(&str, Act)> = [("Скопировать", Act::Copy(v.ex.clip_code.clone()), !v.ex.clip_code.is_empty()), ("Новый", Act::ClipNewCode, true), ("Ввести", Act::Edit(EditTarget::ClipCode), true)]
            .into_iter()
            .filter(|p| p.2)
            .map(|p| (p.0, p.1))
            .collect();
        // Кнопки — у правого края.
        let total: f32 = pills.iter().map(|(l, _)| g.measure(l, Font::SmallC) + 22.0 + 6.0).sum::<f32>() - 6.0;
        let mut px = body.x + body.w - total;
        for (label, act) in pills {
            let pw = g.measure(label, Font::SmallC) + 22.0;
            pill(g, v, Rect::new(px, y + 3.0, pw, 22.0), label, 0x58a6ff, hits, act);
            px += pw + 6.0;
        }
    }

    // Свои компьютеры.
    let y = y + rh;
    g.text("Компьютеры", Font::Body, Rect::new(body.x, y, lw, rh - 2.0), rgb(WHITE, 0.85));
    let fr = Rect::new(fx, y + 1.0, body.w - lw, rh - 4.0);
    if let Some(e) = editing(EditTarget::ClipPeers) {
        edit_box(g, v, fr, Some(e), "адреса через запятую: 192.168.1.50, server.local", hits, Act::Edit(EditTarget::ClipPeers));
    } else {
        let list = if v.ex.clip_peers.is_empty() { "не добавлены — щёлкните, чтобы ввести адрес".to_string() } else { v.ex.clip_peers.join(", ") };
        let hov = fr.contains(v.mouse);
        g.rrect(fr, 10.0, rgb(0xffffff, if hov { 0.08 } else { 0.04 }));
        g.text(&list, Font::Body, Rect::new(fr.x + 12.0, fr.y, fr.w - 24.0, fr.h), rgb(if v.ex.clip_peers.is_empty() { GRAY } else { WHITE }, 1.0));
        hits.push(Hit { r: fr, act: Act::Edit(EditTarget::ClipPeers) });
    }

    g.text_wrap(
        "Поставьте CiNotch на сервер (RDP) или в виртуалку, введите там тот же код и адрес этого компьютера. Скопировали на одном — вставляйте на другом. Текст идёт напрямую по сети, зашифрован; пароли из менеджеров паролей не отправляются. Windows один раз спросит про брандмауэр.",
        Font::Small,
        Rect::new(body.x, y + rh + 4.0, body.w, 60.0),
        rgb(DIM, 1.0),
    );
    Some(v.ex.clip_status.clone().unwrap_or_else(|| format!("порт {} · Enter — сохранить поле", crate::clipsync::PORT)))
}
