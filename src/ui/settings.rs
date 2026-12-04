//! Настройки по разделам и мастер первого запуска.
use super::*;

/// Разделы настроек.
pub const SECTIONS: [&str; 6] = ["Вид", "Вкладки", "GitHub", "Claude", "Клавиши", "Программа"];

/// Где живёт чёлка: ключ и подпись.
pub const DOCKS: [(&str, &str); 5] = [
    ("center", "сверху по центру"),
    ("left", "сверху слева"),
    ("right", "сверху справа"),
    ("edge-left", "у левого края"),
    ("edge-right", "у правого края"),
];

/// Вкладка: ключ, значок, название, пояснение.
pub fn tab_info(key: &str) -> (&'static str, &'static str, &'static str) {
    match key {
        "ci" => ("\u{E943}", "CI/CD и GitHub", "прогоны, коммиты, профиль"),
        "claude" => ("\u{E99A}", "Сессии Claude", "кто работает, кто ждёт"),
        "ask" => ("\u{E8F2}", "Спросить Claude", "чат с Claude Code"),
        "pulse" => ("\u{E95E}", "Пульс", "сайты и страницы статуса"),
        "pocket" => ("\u{E7B8}", "Карман", "полка, буфер, задачи"),
        "sys" => ("\u{E7F4}", "Система", "железо, сеть, батарея"),
        "media" => ("\u{E8D6}", "Музыка", "что играет"),
        "term" => ("\u{E756}", "Терминал", "команды с подсказками"),
        _ => ("\u{E74C}", "Инструменты", "порты, пипетка, свои плитки"),
    }
}

/// Строка-фишка разделов (как вкладки «Кармана»).
pub(super) fn chips_row(g: &Gfx, v: &View, x0: f32, labels: &[String], cur: usize, hits: &mut Vec<Hit>, act: impl Fn(usize) -> Act) {
    let top = 12.0;
    let mut x = x0;
    for (i, label) in labels.iter().enumerate() {
        let tw = g.measure(label, Font::Bold) + 20.0;
        let r = Rect::new(x, top + 2.0, tw, 24.0);
        let on = cur == i;
        let hov = r.contains(v.mouse);
        g.rrect(r, 12.0, rgb(0xffffff, if on { 0.14 } else if hov { 0.07 } else { 0.0 }));
        g.text(label, Font::BoldC, r, rgb(WHITE, if on { 1.0 } else { 0.6 }));
        hits.push(Hit { r, act: act(i) });
        x += tw + 4.0;
    }
}

/// Строка с переключателем.
fn toggle_row(g: &Gfx, v: &View, x: f32, y: f32, w: f32, label: &str, on: bool, act: Act, hits: &mut Vec<Hit>) {
    let row = Rect::new(x - 8.0, y, w + 8.0, 23.0);
    row_bg(g, v, row);
    g.text(label, Font::Body, Rect::new(x, y, w - 44.0, 23.0), rgb(WHITE, 1.0));
    switch(g, x + w - 34.0, y + 11.5, on);
    hits.push(Hit { r: row, act });
}

/// Строка с выбором по кругу: «‹ значение ›».
fn choice_row(g: &Gfx, v: &View, x: f32, y: f32, w: f32, label: &str, value: &str, act: Act, hits: &mut Vec<Hit>) {
    let row = Rect::new(x - 8.0, y, w + 8.0, 23.0);
    let hov = row_bg(g, v, row);
    g.text(label, Font::Body, Rect::new(x, y, w * 0.45, 23.0), rgb(WHITE, 1.0));
    let val = format!("‹ {value} ›");
    g.text(&val, Font::SmallR, Rect::new(x + w * 0.38, y, w * 0.62 - 2.0, 23.0), if hov { rgb(WHITE, 1.0) } else { rgb(GRAY, 1.0) });
    hits.push(Hit { r: row, act });
}

/// Плитки вкладок: значок, название, пояснение, переключатель.
fn tab_tiles(g: &Gfx, v: &View, c: &Config, body: Rect, hits: &mut Vec<Hit>) {
    let n = crate::conf::ALL_TABS.len();
    let cols = if n > 8 { 3usize } else { 2 };
    let rows = n.div_ceil(cols);
    let gap = 8.0;
    let tw = (body.w - gap) / cols as f32;
    let th = ((body.h - gap * (rows as f32 - 1.0)) / rows as f32).min(40.0);
    for (i, key) in crate::conf::ALL_TABS.iter().enumerate() {
        let (cx, cy) = (i % cols, i / cols);
        let r = Rect::new(body.x + cx as f32 * (tw + gap), body.y + cy as f32 * (th + gap), tw, th);
        let on = c.tab_on(key);
        let hov = r.contains(v.mouse);
        g.rrect(r, 10.0, rgb(0xffffff, if hov { 0.09 } else { 0.05 }));
        let (icon, name, sub) = tab_info(key);
        g.text(icon, Font::Icon, Rect::new(r.x + 8.0, r.y, 24.0, r.h), rgb(WHITE, if on { 0.95 } else { 0.4 }));
        g.text(name, Font::Bold, Rect::new(r.x + 38.0, r.y + 2.0, r.w - 84.0, r.h / 2.0), rgb(WHITE, if on { 1.0 } else { 0.55 }));
        g.text(sub, Font::Tiny, Rect::new(r.x + 38.0, r.y + r.h / 2.0 - 2.0, r.w - 84.0, r.h / 2.0), rgb(DIM, 1.0));
        switch(g, r.x + r.w - 40.0, r.y + r.h / 2.0, on);
        hits.push(Hit { r, act: Act::TabToggle(key.to_string()) });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn settings_view(g: &Gfx, v: &View, s: &Snapshot, c: &Config, ox: f32, w: f32, h: f32, hits: &mut Vec<Hit>) -> Option<String> {
    let labels: Vec<String> = SECTIONS.iter().map(|s| s.to_string()).collect();
    chips_row(g, v, ox + P - 6.0, &labels, v.ex.set_tab, hits, Act::SetTab);
    let body = Rect::new(ox + P, 50.0, w - 2.0 * P, h - 50.0 - 40.0);
    let colw = (body.w - 28.0) / 2.0;
    let (lx, rx) = (body.x, body.x + colw + 28.0);
    let row = |i: usize| body.y + i as f32 * 24.0;
    let label_of = |list: &[(&str, &'static str)], key: &str| list.iter().find(|(k, _)| *k == key).map(|(_, l)| l.to_string()).unwrap_or_else(|| key.to_string());
    match v.ex.set_tab {
        0 => {
            let monitor = if c.monitor == 0 || c.monitor as usize >= v.monitors { "основной".to_string() } else { format!("экран {}", c.monitor + 1) };
            choice_row(g, v, lx, row(0), colw, "Где стоит", &label_of(&DOCKS, &c.anchor), Act::Anchor, hits);
            choice_row(g, v, lx, row(1), colw, "Экран", &monitor, Act::Monitor, hits);
            choice_row(g, v, lx, row(2), colw, "Ушко слева", &label_of(&LEFTS, &c.left), Act::LeftMode, hits);
            choice_row(g, v, lx, row(3), colw, "Ушко справа", &label_of(&RIGHTS, c.right_ear()), Act::RightMode, hits);
            choice_row(g, v, lx, row(4), colw, "Язык", if c.en() { "English" } else { "Русский" }, Act::Lang, hits);
            toggle_row(g, v, rx, row(0), colw, "Цветная подсветка", c.glow, Act::Glow, hits);
            toggle_row(g, v, rx, row(1), colw, "Живой остров", c.island, Act::Island, hits);
            toggle_row(g, v, rx, row(2), colw, "Камера и микрофон", c.privacy, Act::Privacy, hits);
            toggle_row(g, v, rx, row(3), colw, "Прятать в полноэкранном", c.hide_fullscreen, Act::HideFs, hits);
            toggle_row(g, v, rx, row(4), colw, "Раскрываться при событиях", c.peek, Act::Peek, hits);
            toggle_row(g, v, rx, row(5), colw, "Уведомления программ", v.ex.notes_on, Act::Notes, hits);
            Some("чёлку можно и просто перетащить мышью — к краю или на другой экран".into())
        }
        1 => {
            tab_tiles(g, v, c, body, hits);
            Some("выключенная вкладка не работает вовсе: без CI/CD чёлка не ходит в GitHub".into())
        }
        2 => {
            toggle_row(g, v, lx, row(0), colw, "GitHub и CI/CD", c.github(), Act::TabToggle("ci".into()), hits);
            if !c.github() {
                g.text("GitHub выключен: чёлка его не опрашивает и токен не ищет.", Font::Small, Rect::new(lx, row(1) + 4.0, body.w, 18.0), rgb(DIM, 1.0));
                g.text("Включите, если пользуетесь GitHub Actions.", Font::Small, Rect::new(lx, row(2), body.w, 18.0), rgb(DIM, 1.0));
                return None;
            }
            let poll = match c.poll_seconds {
                n if n < 60 => format!("{n} с"),
                n => format!("{} мин", n / 60),
            };
            let org = if s.org.is_empty() { "—".to_string() } else { s.org.clone() };
            choice_row(g, v, lx, row(1), colw, "Организация", &org, Act::Org, hits);
            choice_row(g, v, lx, row(2), colw, "Проверять каждые", &poll, Act::Poll, hits);
            repo_chips(g, v, s, c, Rect::new(rx, body.y, colw, body.h), hits);
            Some("токен берётся из Git на этом компьютере и никуда не сохраняется".into())
        }
        3 => {
            toggle_row(g, v, lx, row(0), colw, "Claude Code", c.claude, Act::ClaudeToggle, hits);
            if !c.claude {
                g.text_wrap("Claude выключен целиком: нет вкладок «Сессии» и «Спросить Claude», нет кольца лимита, чёлка не читает вход Claude и не обращается к Anthropic. Пользуетесь ChatGPT, Antigravity или другим помощником — оставьте так.", Font::Small, Rect::new(rx, row(0) + 4.0, colw + 8.0, 100.0), rgb(DIM, 1.0));
                return Some("включить обратно можно здесь же".into());
            }
            let hooks = if v.ex.hooks_ok { "подключены" } else { "подключить" };
            choice_row(g, v, lx, row(1), colw, "Сессии Claude", hooks, Act::Hooks, hits);
            toggle_row(g, v, lx, row(2), colw, "Разрешать из чёлки", v.ex.perm_on, Act::PermToggle, hits);
            let wait = if c.perm_wait == 0 { "выкл".to_string() } else { format!("{} с", c.perm_wait) };
            choice_row(g, v, lx, row(3), colw, "Ждать ответа", &wait, Act::PermWait, hits);
            let model = MODELS.iter().find(|(k, _)| *k == c.ask_model).map(|(_, l)| *l).unwrap_or("Sonnet");
            choice_row(g, v, rx, row(0), colw, "Модель чата", model, Act::ModelCycle, hits);
            g.text_wrap("«Разрешать из чёлки»: когда Claude Code спрашивает разрешение, в чёлке появятся кнопки «Разрешить» и «Отклонить». Не ответили за это время — спросит терминал, как обычно.", Font::Small, Rect::new(rx, row(1) + 4.0, colw + 8.0, 80.0), rgb(DIM, 1.0));
            Some("хуки пишутся в ~/.claude/settings.json, рядом — копия прежнего файла".into())
        }
        4 => {
            let names = ["Спросить Claude", "Задачи", "Выключить микрофон", "Пипетка", "Терминал", "Буфер обмена"];
            for (i, name) in names.iter().enumerate() {
                let label = if v.ex.capture == Some(i as u8) { "нажмите сочетание…".to_string() } else { v.ex.keys.get(i).cloned().unwrap_or_default() };
                let r = Rect::new(lx - 8.0, row(i), body.w + 8.0, 23.0);
                let hov = row_bg(g, v, r);
                g.text(name, Font::Body, Rect::new(lx, row(i), body.w * 0.5, 23.0), rgb(WHITE, 1.0));
                let kw = g.measure(&label, Font::SmallC) + 20.0;
                let k = Rect::new(lx + body.w - kw, row(i) + 2.0, kw, 19.0);
                g.rrect(k, 6.0, rgb(if v.ex.capture == Some(i as u8) { 0xd29922 } else { 0xffffff }, if hov { 0.16 } else { 0.08 }));
                g.text(&label, Font::SmallC, k, rgb(WHITE, 0.95));
                hits.push(Hit { r, act: Act::HotkeyEdit(i as u8) });
            }
            Some("щёлкните строку и нажмите новое сочетание · Esc — отмена · Backspace — выключить".into())
        }
        _ => {
            toggle_row(g, v, lx, row(0), colw, "Запуск вместе с Windows", v.autostart, Act::Autostart, hits);
            toggle_row(g, v, lx, row(1), colw, "Проверять обновления", c.updates, Act::Updates, hits);
            toggle_row(g, v, lx, row(2), colw, "История буфера обмена", c.clipboard, Act::Clipboard, hits);
            toggle_row(g, v, lx, row(3), colw, "Не давать засыпать", c.keep_awake, Act::KeepAwake, hits);
            let cals = if c.calendars.is_empty() { "добавить".to_string() } else { format!("{} шт.", c.calendars.len()) };
            choice_row(g, v, lx, row(4), colw, "Календари (ICS)", &cals, Act::OpenConfig, hits);
            let ver = match &v.ex.update {
                Some(nv) => format!("CiNotch {} · есть {nv}", env!("CARGO_PKG_VERSION")),
                None => format!("CiNotch {}", env!("CARGO_PKG_VERSION")),
            };
            g.text(&ver, Font::Bold, Rect::new(rx, row(0), colw, 23.0), rgb(WHITE, 1.0));
            let buttons: [(&str, Act); 4] = [
                (if v.ex.updating { "Подождите…" } else if v.ex.update.is_some() { "Обновить сейчас" } else { "Проверить обновления" }, Act::CheckUpdate),
                ("Пройти мастер заново", Act::RerunSetup),
                ("Открыть файл настроек", Act::OpenConfig),
                ("Закрыть программу", Act::Quit),
            ];
            for (i, (label, act)) in buttons.into_iter().enumerate() {
                let bw = g.measure(label, Font::Small) + 22.0;
                let r = Rect::new(rx - 4.0, row(1 + i) + 1.0, bw, 21.0);
                let hov = r.contains(v.mouse);
                let warn = act == Act::Quit;
                g.rrect(r, 10.5, rgb(if warn { 0xf85149 } else { 0xffffff }, if hov { 0.22 } else { 0.08 }));
                g.text(label, Font::SmallC, r, rgb(WHITE, if hov { 1.0 } else { 0.8 }));
                hits.push(Hit { r, act });
            }
            Some("календари и свои плитки — в config.json: ключи calendars и widgets".into())
        }
    }
}

/// Репозитории фишками: включённые подсвечены; ни одной — берутся свежие сами.
fn repo_chips(g: &Gfx, v: &View, s: &Snapshot, c: &Config, area: Rect, hits: &mut Vec<Hit>) {
    let auto = c.repos.is_empty();
    let mut y = area.y + 3.0;
    g.text(if auto { "Репозитории · сами, свежие" } else { "Репозитории" }, Font::Small, Rect::new(area.x, y, area.w, 18.0), rgb(GRAY, 1.0));
    y += 22.0;
    let mut x = area.x;
    for name in s.org_repos.iter().take(12) {
        let on = if auto { s.tracked.contains(name) } else { c.repos.contains(name) };
        let cw = g.measure(name, Font::Small) + (if on { 30.0 } else { 18.0 });
        if x + cw > area.x + area.w {
            x = area.x;
            y += 24.0;
        }
        if y + 20.0 > area.y + area.h + 4.0 {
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

/// Маленький экран с чёлкой в нужном месте — для выбора положения.
fn dock_picture(g: &Gfx, r: Rect, key: &str, on: bool) {
    g.rrect(r, 6.0, rgb(0xffffff, if on { 0.16 } else { 0.07 }));
    let col = rgb(if on { 0x58a6ff } else { 0xffffff }, if on { 1.0 } else { 0.55 });
    let (pw, ph) = (r.w * 0.34, 5.0);
    match key {
        "left" => g.rrect(Rect::new(r.x + 6.0, r.y, pw, ph), 2.5, col),
        "right" => g.rrect(Rect::new(r.x + r.w - 6.0 - pw, r.y, pw, ph), 2.5, col),
        "edge-left" => g.rrect(Rect::new(r.x, r.y + r.h * 0.3, ph, r.h * 0.4), 2.5, col),
        "edge-right" => g.rrect(Rect::new(r.x + r.w - ph, r.y + r.h * 0.3, ph, r.h * 0.4), 2.5, col),
        _ => g.rrect(Rect::new(r.x + (r.w - pw) / 2.0, r.y, pw, ph), 2.5, col),
    }
}

/// Мастер первого запуска: кто вы → где поселить → какие вкладки.
pub(super) fn setup_view(g: &Gfx, v: &View, c: &Config, ox: f32, w: f32, h: f32, step: usize, hits: &mut Vec<Hit>) {
    let x0 = ox + P;
    let bw = w - 2.0 * P;
    let (title, sub) = match step {
        0 => ("Привет! Это CiNotch", "Три вопроса — и чёлка готова. Всё можно поменять потом в настройках."),
        1 => ("Где поселить чёлку?", "Под камерой, в углу или сбоку экрана. Потом её можно просто перетащить."),
        _ => ("Что показывать?", "Выключенные вкладки не работают вовсе и ничего не опрашивают."),
    };
    g.text(title, Font::Title, Rect::new(x0, 12.0, bw * 0.7, 28.0), rgb(WHITE, 1.0));
    g.text(sub, Font::Small, Rect::new(x0, 40.0, bw, 18.0), rgb(GRAY, 1.0));
    if step == 0 {
        // Язык — сразу, фишками справа.
        let mut x = x0 + bw;
        for (label, en) in [("English", true), ("Русский", false)] {
            let lw = g.measure(label, Font::SmallC) + 22.0;
            x -= lw;
            let r = Rect::new(x, 14.0, lw, 22.0);
            chip(g, v, r, label, c.en() == en);
            hits.push(Hit { r, act: Act::SetupLang(en) });
            x -= 6.0;
        }
    }
    let body = Rect::new(x0, 66.0, bw, h - 66.0 - 44.0);
    match step {
        0 => {
            let cards: [(&str, &str, &str, u8); 2] = [
                ("\u{E943}", "Для работы с кодом", "GitHub CI/CD, сессии Claude Code, проверка сайтов, порты — и всё для всех", 0),
                ("\u{E8D6}", "Для всех", "музыка, система, карман с файлами и задачами, живой остров. Без GitHub", 1),
            ];
            let cw = (body.w - 12.0) / 2.0;
            for (i, (icon, name, desc, pick)) in cards.into_iter().enumerate() {
                let r = Rect::new(body.x + i as f32 * (cw + 12.0), body.y, cw, body.h);
                let hov = r.contains(v.mouse);
                g.rrect(r, 14.0, rgb(0xffffff, if hov { 0.12 } else { 0.06 }));
                g.text(icon, Font::IconL, Rect::new(r.x + 16.0, r.y + 12.0, 32.0, 32.0), rgb(if pick == 0 { 0x58a6ff } else { 0xd29922 }, 1.0));
                g.text(name, Font::Head, Rect::new(r.x + 16.0, r.y + 48.0, r.w - 32.0, 26.0), rgb(WHITE, 1.0));
                g.text_wrap(desc, Font::Small, Rect::new(r.x + 16.0, r.y + 76.0, r.w - 32.0, r.h - 80.0), rgb(GRAY, 1.0));
                hits.push(Hit { r, act: Act::SetupPick(pick) });
            }
        }
        1 => {
            let n = DOCKS.len() as f32;
            let cw = (body.w - 10.0 * (n - 1.0)) / n;
            for (i, (key, label)) in DOCKS.iter().enumerate() {
                let r = Rect::new(body.x + i as f32 * (cw + 10.0), body.y, cw, body.h);
                let on = c.anchor == *key;
                let hov = r.contains(v.mouse);
                g.rrect(r, 12.0, rgb(0xffffff, if on { 0.12 } else if hov { 0.09 } else { 0.05 }));
                dock_picture(g, Rect::new(r.x + 12.0, r.y + 12.0, r.w - 24.0, (r.w - 24.0) * 0.62), key, on || hov);
                g.text_wrap(label, Font::SmallC, Rect::new(r.x + 6.0, r.y + r.h - 40.0, r.w - 12.0, 36.0), rgb(WHITE, if on { 1.0 } else { 0.7 }));
                hits.push(Hit { r, act: Act::SetupDock(key.to_string()) });
            }
        }
        _ => tab_tiles(g, v, c, body, hits),
    }
    // Низ: шаги точками, «Назад» и «Дальше/Готово».
    let fy = h - 22.0;
    let mut dx = ox + w / 2.0 - 20.0;
    for i in 0..3 {
        let dw = if i == step { 16.0 } else { 6.0 };
        g.rrect(Rect::new(dx, fy - 3.0, dw, 6.0), 3.0, rgb(WHITE, if i == step { 0.9 } else { 0.3 }));
        dx += dw + 6.0;
    }
    if step > 0 {
        let r = Rect::new(x0 - 6.0, fy - 12.0, 80.0, 24.0);
        let hov = r.contains(v.mouse);
        g.rrect(r, 12.0, rgb(0xffffff, if hov { 0.12 } else { 0.05 }));
        g.text("Назад", Font::SmallC, r, rgb(WHITE, 0.85));
        hits.push(Hit { r, act: Act::Setup(step - 1) });
    }
    if step > 0 {
        let (label, act) = if step == 2 { ("Готово", Act::SetupDone) } else { ("Дальше", Act::Setup(step + 1)) };
        let lw = g.measure(label, Font::SmallC) + 34.0;
        let r = Rect::new(x0 + bw - lw, fy - 12.0, lw, 24.0);
        let hov = r.contains(v.mouse);
        g.rrect(r, 12.0, rgb(0x238636, if hov { 0.95 } else { 0.75 }));
        g.text(label, Font::SmallC, r, rgb(WHITE, 1.0));
        hits.push(Hit { r, act });
    }
}
