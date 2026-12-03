//! «Инструменты»: порты, пипетка, свои плитки; и «Буфер» в «Кармане».
use super::*;

/// «Инструменты»: сверху вкладки и быстрые переключатели (микрофон, не спать).
pub(super) fn dev_view(g: &mut Gfx, v: &View, c: &Config, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) -> Option<String> {
    let ports = if v.ex.ports.is_empty() { "Порты".to_string() } else { format!("Порты · {}", v.ex.ports.len()) };
    let labels = vec![ports, "Пипетка".to_string(), "Плитки".to_string()];
    settings::chips_row(g, v, ox + P - 6.0, &labels, v.ex.dev_tab, hits, Act::DevTab);
    // Быстрые переключатели справа.
    let mut x = ox + w - P;
    let quick: [(&str, &str, bool, u32, Act); 2] = [
        ("\u{E706}", "Не спать", c.keep_awake, 0xd29922, Act::KeepAwake),
        ("\u{E720}", if v.ex.mic_muted == Some(true) { "Микр. выкл" } else { "Микрофон" }, v.ex.mic_muted == Some(true), 0xf85149, Act::MicToggle),
    ];
    for (icon, label, on, col, act) in quick {
        if v.ex.mic_muted.is_none() && act == Act::MicToggle {
            continue;
        }
        let tw = g.measure(label, Font::SmallC) + 40.0;
        x -= tw;
        let r = Rect::new(x, 14.0, tw, 24.0);
        let hov = r.contains(v.mouse);
        g.rrect(r, 12.0, if on { rgb(col, if hov { 0.55 } else { 0.38 }) } else { rgb(0xffffff, if hov { 0.12 } else { 0.06 }) });
        g.text(icon, Font::Icon, Rect::new(r.x + 8.0, r.y, 18.0, r.h), rgb(WHITE, if on { 1.0 } else { 0.7 }));
        g.text(label, Font::Small, Rect::new(r.x + 28.0, r.y, r.w - 32.0, r.h), rgb(WHITE, if on { 1.0 } else { 0.75 }));
        hits.push(Hit { r, act });
        x -= 6.0;
    }
    let body = Rect::new(ox + P, 50.0, w - 2.0 * P, h - 50.0 - 40.0);
    match v.ex.dev_tab {
        0 => ports_view(g, v, body, hits),
        1 => colors_view(g, v, body, hits),
        _ => tiles_view(g, v, body, hits),
    }
}

fn ports_view(g: &Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    if v.ex.ports.is_empty() {
        empty(g, body, "Никто не слушает порты — запустите dev-сервер, он появится здесь");
        return None;
    }
    let rh = 26.0;
    let fit = (body.h / rh) as usize;
    for (i, p) in v.ex.ports.iter().take(fit).enumerate() {
        let y = body.y + i as f32 * rh;
        let row = Rect::new(body.x - 8.0, y, body.w + 16.0, rh - 2.0);
        let hov = row_bg(g, v, row);
        g.text(&format!(":{}", p.port), Font::Bold, Rect::new(body.x, y, 64.0, rh - 2.0), rgb(WHITE, 1.0));
        g.text(&p.name, Font::Body, Rect::new(body.x + 70.0, y, body.w * 0.36, rh - 2.0), rgb(WHITE, 0.85));
        let wide = if p.local { "только этот ПК" } else { "видно в сети" };
        g.text(wide, Font::Small, Rect::new(body.x + 70.0 + body.w * 0.37, y, 120.0, rh - 2.0), rgb(if p.local { DIM } else { 0xd29922 }, 1.0));
        if hov || v.ex.port_confirm == Some(p.port) {
            let confirm = v.ex.port_confirm == Some(p.port);
            let stop = if confirm { "Точно стоп?" } else { "Стоп" };
            let sw = g.measure(stop, Font::SmallC) + 20.0;
            let rs = Rect::new(body.x + body.w - sw, y + 2.0, sw, rh - 6.0);
            pill(g, v, rs, stop, 0xf85149, hits, Act::PortStop(i));
            if !confirm {
                let ow = g.measure("Открыть", Font::SmallC) + 20.0;
                let ro = Rect::new(rs.x - 6.0 - ow, y + 2.0, ow, rh - 6.0);
                pill(g, v, ro, "Открыть", 0x58a6ff, hits, Act::PortOpen(p.port));
            }
        }
    }
    Some("«Стоп» закрывает программу, которая держит порт · службы Windows скрыты".into())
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
pub(super) fn clips_view(g: &Gfx, v: &View, body: Rect, hits: &mut Vec<Hit>) -> Option<String> {
    if v.ex.clips.is_empty() {
        empty(g, body, "Скопируйте текст где угодно — он появится здесь (пароли из менеджеров паролей не попадают)");
        return None;
    }
    let rh = 24.0;
    let fit = (body.h / rh) as usize;
    for (i, (text, at)) in v.ex.clips.iter().take(fit).enumerate() {
        let y = body.y + i as f32 * rh;
        let row = Rect::new(body.x - 8.0, y, body.w + 16.0, rh - 2.0);
        let hov = row_bg(g, v, row);
        let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        g.text(&line, Font::Body, Rect::new(body.x, y, body.w - 90.0, rh - 2.0), rgb(WHITE, 0.92));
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
    Some("щелчок — скопировать снова · хранится только в памяти".into())
}
