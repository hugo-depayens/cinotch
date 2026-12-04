//! `ci-notch.exe --snapshot <папка>`: рисует все виды чёлки на выдуманных данных в PNG — картинки для README.
//! Никаких настоящих репозиториев, токенов и чатов: организация «acme», придуманные коммиты и трек.
use crate::ask::Ask;
use crate::conf::Config;
use crate::gfx::Gfx;
use crate::gh::{Commit, Job, MyRepo, Profile, Run, RunState, Snapshot};
use crate::media::Media;
use crate::sys::{Claude, Gpu, Telemetry, Window};
use crate::ui::{self, DropStage, DropView, Mode, View};
use crate::util::now;
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

const COVER: &[u8] = include_bytes!("../assets/demo-cover.png");

fn run(id: u64, wf: &str, n: u64, state: RunState, ago: i64, took: i64, title: &str) -> Run {
    let t = now();
    Run {
        id,
        workflow_id: if wf == "CI" { 1 } else { 2 },
        repo: "api".into(),
        workflow: wf.into(),
        number: n,
        branch: "main".into(),
        title: title.into(),
        state,
        created: t - ago,
        started: t - ago,
        updated: t - ago + took,
        url: String::new(),
        startup: false,
    }
}

fn data() -> (Snapshot, Media, Telemetry, Ask) {
    let t = now();
    let mut s = Snapshot { org: "acme".into(), loaded: true, updated: t - 5, ..Default::default() };
    s.tracked = vec!["api".into(), "web".into()];
    s.org_repos = vec!["api".into(), "web".into(), "docs".into()];
    s.orgs = vec!["acme".into()];
    s.runs = vec![
        run(10, "CI", 128, RunState::Running, 214, 0, d("Кэш сборки: ускорить шаг тестов")),
        run(9, "Deploy", 61, RunState::Success, 3600, 74, d("Новая страница тарифов")),
        run(8, "CI", 127, RunState::Success, 3700, 582, d("Новая страница тарифов")),
        run(7, "CI", 126, RunState::Failure, 9000, 410, d("Обновить зависимости")),
    ];
    s.typical.insert("api/1".into(), 600);
    let job = |name: &str, state, done, total, step: &str, started| Job { name: name.into(), state, done, ok: done, total, step: step.into(), failed_step: String::new(), started, completed: 0 };
    s.jobs.insert(10, vec![job(d("Сборка и типы"), RunState::Success, 9, 9, "", t - 214), job(d("Тесты"), RunState::Running, 6, 14, "cargo test", t - 150), job(d("Docker-образ"), RunState::Queued, 0, 7, "", 0)]);
    let commit = |sha: &str, msg: &str, who: &str, ago: i64, repo: &str| Commit { sha: sha.into(), repo: repo.into(), message: msg.into(), author: who.into(), avatar: String::new(), date: t - ago, url: String::new() };
    s.commits = vec![
        commit("4f1c2a9", d("Кэш сборки: ускорить шаг тестов"), "alice", 240, "api"),
        commit("9b03e7d", d("Новая страница тарифов"), "bob", 3650, "web"),
        commit("c7d81f0", d("Поправить отступы в шапке"), "bob", 7400, "web"),
        commit("1aa5e62", d("Обновить зависимости"), "alice", 9100, "api"),
    ];
    // Активность за год: рабочие дни гуще, выходные реже, весной горячо.
    let today = t.div_euclid(86400);
    let this_week = today - (today + 4).rem_euclid(7);
    for k in 0..52i64 {
        let wd = this_week - k * 7;
        let mut d = [0u32; 7];
        for (j, x) in d.iter_mut().enumerate() {
            let h = ((wd * 31 + j as i64 * 17) % 97) as u32;
            let season = if (12..30).contains(&k) { 3 } else { 1 };
            *x = if j == 0 || j == 6 { h % 3 / 2 } else { (h % 9) * season / 3 };
        }
        s.weeks.push((wd * 86400, d));
    }
    s.weeks.reverse();
    // Календарь вкладов «вас»: гуще и ровнее, чем у организации.
    s.contrib = s.weeks.iter().map(|(w, d)| (*w, d.map(|n| n * 2 + (n > 0) as u32))).collect();
    s.me = Some(Profile {
        login: "alice".into(),
        name: "Alice Doe".into(),
        avatar: String::new(),
        bio: d("Rust, Windows и немного музыки").into(),
        url: String::new(),
        repos: 42,
        followers: 318,
        created: t - 9 * 365 * 86400,
        year: 1287,
    });
    let repo = |name: &str, private: bool, lang: &str, stars: u64, ago: i64, ci: Option<RunState>| MyRepo {
        name: name.into(),
        full: format!("alice/{name}"),
        private,
        fork: false,
        lang: lang.into(),
        stars,
        pushed: t - ago,
        url: String::new(),
        ci,
    };
    s.my_repos = vec![
        repo("ci-notch", false, "Rust", 214, 600, Some(RunState::Success)),
        repo("dotfiles", false, "Shell", 12, 7200, None),
        repo("budget-app", true, "TypeScript", 0, 86400, Some(RunState::Running)),
        repo("pixel-weather", false, "Kotlin", 37, 3 * 86400, Some(RunState::Failure)),
        repo("notes", true, "Python", 0, 9 * 86400, None),
        repo("site", false, "HTML", 5, 20 * 86400, Some(RunState::Success)),
    ];

    let m = Media {
        present: true,
        title: "Weightless".into(),
        artist: "Marconi Union".into(),
        app: "Spotify".into(),
        playing: true,
        pos: 161.0,
        dur: 488.0,
        at: Some(Instant::now()),
        can_seek: true,
        can_next: true,
        can_prev: true,
        art: Some(Arc::new(COVER.to_vec())),
        art_rev: 1,
        repeat: Some(2),
        own_repeat: false,
        shuffle: Some(false),
        vol: Some(0.62),
    };

    let hist: VecDeque<f32> = (0..60).map(|i| 22.0 + 14.0 * ((i as f32) * 0.35).sin().abs()).collect();
    let tel = Telemetry {
        cpu_name: "Ryzen 7 7840HS".into(),
        cpu_temp: Some(64.0),
        cpu_load: 27.0,
        ram_used: 14_800_000_000,
        ram_total: 34_000_000_000,
        gpu: Some(Gpu { name: "RTX 4060".into(), temp: 52, util: 18, mem_used: 2_100_000_000, mem_total: 8_589_934_592, power_w: 14.0 }),
        cpu_hist: hist.clone(),
        gpu_hist: hist.iter().map(|v| v * 0.6).collect(),
        claude: Some(Claude { five: Some(Window { pct: 23.0, resets_at: t + 3 * 3600 }), week: Some(Window { pct: 41.0, resets_at: t + 3 * 86400 }), captured_at: t }),
        claude_note: None,
        disks: vec![crate::hw::Disk { root: "C:".into(), free: 182_000_000_000, total: 511_000_000_000 }, crate::hw::Disk { root: "D:".into(), free: 640_000_000_000, total: 1_000_000_000_000 }],
        cores: (0..16).map(|i| (12.0 + 70.0 * ((i as f32) * 0.9).sin().abs()).min(100.0)).collect(),
        procs: vec![
            crate::hw::Proc { name: "chrome".into(), cpu: 9.4, mem: 2_400_000_000, count: 21 },
            crate::hw::Proc { name: "Code".into(), cpu: 4.1, mem: 1_100_000_000, count: 9 },
            crate::hw::Proc { name: "Spotify".into(), cpu: 1.2, mem: 380_000_000, count: 5 },
        ],
        av: Some(crate::hw::Av { products: vec![("Windows Defender".into(), true)], realtime: Some(true), sig_age: Some(0), threats: Vec::new() }),
    };

    let a = Ask {
        turns: vec![
            crate::ask::Turn { q: d("Что такое ETag в двух словах?").into(), a: d("Метка версии ответа сервера: клиент присылает её в `If-None-Match`, и если ничего не поменялось — сервер отвечает **304** без тела.").into(), err: None, took: Some(2.1) },
            crate::ask::Turn {
                q: d("Создай на рабочем столе папку Скрипты и положи туда скрипт, который чистит Temp").into(),
                a: d("Готово:\n\n⟦ok|Папка: ~\\Desktop\\Скрипты⟧\n⟦ok|Файл: ~\\Desktop\\Скрипты\\clean-temp.ps1⟧\n\nСкрипт **удаляет файлы старше 7 дней** из `%TEMP%`:\n\n```powershell\nGet-ChildItem $env:TEMP -Recurse |\n  Where-Object LastWriteTime -lt (Get-Date).AddDays(-7) |\n  Remove-Item -Recurse -ErrorAction SilentlyContinue\n```").into(),
                err: None,
                took: Some(3.2),
            },
        ],
        follow: false,
        ..Default::default()
    };

    (s, m, tel, a)
}

pub fn render_all(dir: &Path) -> windows::core::Result<()> {
    std::fs::create_dir_all(dir).ok();
    let (s, m, t, a) = data();
    let lang = if crate::i18n::en() { "en" } else { "ru" };
    let c = Config { org: "acme".into(), lang: lang.into(), ..Config::default() };
    let mut g = Gfx::new()?;
    g.dpi = 192.0;
    let scale = 2.0;
    // (файл, раскрыта, режим, страница, настройки)
    let scenes: Vec<(&str, f32, Mode, usize, bool)> = vec![
        ("collapsed", 0.0, Mode::Ci, 0, false),
        ("ci", 1.0, Mode::Ci, 0, false),
        ("build", 1.0, Mode::Ci, 3, false),
        ("activity", 1.0, Mode::Ci, 2, false),
        ("media", 1.0, Mode::Media, 0, false),
        ("system", 1.0, Mode::Sys, 0, false),
        ("system-all", 1.0, Mode::Sys, 0, false),
        ("system-more", 1.0, Mode::Sys, 0, false),
        ("system-tiles", 1.0, Mode::Sys, 0, false),
        ("conns", 1.0, Mode::Dev, 0, false),
        ("net", 1.0, Mode::Dev, 0, false),
        ("ask", 1.0, Mode::Ask, 0, false),
        ("settings", 1.0, Mode::Ci, 0, true),
        ("profile", 1.0, Mode::Ci, 4, false),
        ("repos", 1.0, Mode::Ci, 5, false),
        ("pocket", 1.0, Mode::Drop, 0, false),
        ("sessions", 1.0, Mode::Claude, 0, false),
        ("pulse", 1.0, Mode::Pulse, 0, false),
        ("status", 1.0, Mode::Pulse, 0, false),
        ("shelf", 1.0, Mode::Pocket, 0, false),
        ("tasks", 1.0, Mode::Pocket, 0, false),
        ("apps", 1.0, Mode::Pocket, 0, false),
        ("island", 0.0, Mode::Ci, 0, false),
        ("island-claude", 0.0, Mode::Ci, 0, false),
        ("calm", 0.0, Mode::Media, 0, false),
        ("settings-tabs", 1.0, Mode::Ci, 0, true),
        ("settings-github", 1.0, Mode::Ci, 0, true),
        ("settings-claude", 1.0, Mode::Ci, 0, true),
        ("settings-keys", 1.0, Mode::Ci, 0, true),
        ("settings-app", 1.0, Mode::Ci, 0, true),
        ("setup-1", 1.0, Mode::Ci, 0, false),
        ("setup-2", 1.0, Mode::Ci, 0, false),
        ("setup-3", 1.0, Mode::Ci, 0, false),
        ("edge", 0.0, Mode::Ci, 0, false),
        ("edge-open", 1.0, Mode::Ci, 0, false),
        ("edge-island", 0.0, Mode::Ci, 0, false),
        ("dev", 1.0, Mode::Dev, 0, false),
        ("colors", 1.0, Mode::Dev, 0, false),
        ("clips", 1.0, Mode::Pocket, 0, false),
        ("clip-sync", 1.0, Mode::Pocket, 0, false),
        ("clip-pick", 1.0, Mode::Pocket, 0, false),
        ("term", 1.0, Mode::Term, 0, false),
        ("perm", 1.0, Mode::Claude, 0, false),
    ];
    for (name, x, mode, page, settings) in scenes {
        let eh = ui::panel_h(mode);
        let mut ex = extra(name, now());
        let mut c = c.clone();
        ex.keys = vec!["Ctrl+Shift+C".into(), "Ctrl+Shift+T".into(), "Ctrl+Alt+M".into(), "Ctrl+Alt+P".into(), "Ctrl+Alt+T".into(), "Ctrl+B".into()];
        if let Some(i) = ["settings", "settings-tabs", "settings-github", "settings-claude", "settings-keys", "settings-app"].iter().position(|n| *n == name) {
            ex.set_tab = i;
        }
        if let Some(step) = name.strip_prefix("setup-").and_then(|n| n.parse::<usize>().ok()) {
            ex.setup = Some(step - 1);
            if step == 3 {
                c.tabs = ["pocket", "sys", "media", "dev"].iter().map(|s| s.to_string()).collect();
            }
        }
        if name == "system-all" || name == "system-more" {
            c.claude = false;
            c.sys_tiles = crate::conf::ALL_SYS.iter().map(|s| s.to_string()).collect();
        }
        if name == "settings-keys" {
            ex.capture = Some(2);
        }
        if name == "calm" || name == "settings-tabs" {
            c.tabs.retain(|t| t != "ci" && t != "pulse");
        }
        let m = if name == "calm" { Media { title: String::new(), ..m.clone() } } else { m.clone() };
        if name.starts_with("edge") {
            c.anchor = if name == "edge-open" { "edge-right".into() } else { "edge-left".into() };
        }
        let (wd, hd) = if c.edge() { ui::size_edge(x, ui::panel_w(mode), eh, ex.isl) } else { ui::size(x, true, ui::panel_w(mode), eh, ex.isl) };
        let pocket = (mode == Mode::Drop).then(|| DropView { names: d("отчёт-ноябрь.pdf и ещё 2").into(), stage: DropStage::Hover, cx: wd / 2.0 + 70.0, cy: 60.0 });
        let (wp, hp) = ((wd * scale).ceil() as i32 + 1, (hd * scale).ceil() as i32 + 1);
        let v = View {
            x,
            page,
            settings,
            mouse: None,
            t: 0.9,
            now: now(),
            autostart: true,
            monitors: 1,
            mode,
            seek: None,
            tz: crate::util::tz_offset(),
            eh,
            focus: false,
            hotkey: "Ctrl+Shift+C".into(),
            ask_max: Cell::new(0.0),
            ask_scroll: 0.0,
            ew: ui::panel_w(mode),
            dx: 0.0,
            drop: pocket,
            ex,
            field: Cell::new(None),
        };
        g.ensure_dib(wp, hp)?;
        g.begin(wp, hp)?;
        ui::draw(&mut g, &v, &s, &c, &m, &t, &a);
        let _ = &m;
        g.end()?;
        g.save_png(&dir.join(format!("{name}.png")), wp, hp)?;
    }
    Ok(())
}

/// Выдуманные данные для новых панелей (сессии, пульс, карман, остров).
fn extra(name: &str, now: i64) -> ui::Extra {
    use crate::health::Check;
    use crate::pocket::{Item, Kind, Pocket, Task};
    let mut ex = ui::Extra { hooks_ok: true, tg_ok: true, ..Default::default() };
    ex.net = Some((2_400_000.0, 180_000.0));
    ex.net_hist = (0..30).map(|i| 25.0 + 20.0 * ((i as f32) * 0.7).sin().abs() + (i * 13 % 17) as f32).collect();
    ex.battery = Some((76, true));
    ex.mic_muted = Some(false);
    ex.clip_on = true;
    ex.keys = vec!["Ctrl+Shift+C".into(), "Ctrl+Shift+T".into(), "Ctrl+Alt+M".into(), "Ctrl+Alt+P".into(), "Ctrl+Alt+T".into(), "Ctrl+B".into()];
    match name {
        "dev" => {
            use crate::tools::Port;
            ex.ports = vec![
                Port { port: 3000, pid: 1, name: "node.exe".into(), local: true, routine: false },
                Port { port: 5173, pid: 2, name: "node.exe".into(), local: true, routine: false },
                Port { port: 8000, pid: 3, name: "python.exe".into(), local: false, routine: false },
                Port { port: 5432, pid: 4, name: "postgres.exe".into(), local: true, routine: false },
            ];
            ex.port_confirm = Some(8000);
        }
        "system-tiles" => ex.sys_setup = true,
        "term" => {
            use crate::term::Kind;
            let mut input = crate::edit::LineEdit::default();
            input.set("git st");
            ex.term = ui::TermView {
                lines: vec![
                    (r"cd projects\shop".into(), Kind::Cmd),
                    ("git pull".into(), Kind::Cmd),
                    ("Already up to date.".into(), Kind::Out),
                    ("npm run build".into(), Kind::Cmd),
                    ("> shop@1.4.0 build".into(), Kind::Out),
                    ("> vite build".into(), Kind::Out),
                    ("vite v5.4.2 building for production...".into(), Kind::Out),
                    ("✓ 412 modules transformed.".into(), Kind::Out),
                    ("dist/index.html                0.46 kB".into(), Kind::Out),
                    ("dist/assets/index-4f1c.js    182.30 kB │ gzip: 58.12 kB".into(), Kind::Out),
                    ("✓ built in 3.41s".into(), Kind::Out),
                    (format!("готово за {}", crate::util::dec1(4.2)), Kind::Info),
                    ("ping 8.8.8.8 -n 1".into(), Kind::Cmd),
                    (d("Ответ от 8.8.8.8: число байт=32 время=24мс TTL=117").into(), Kind::Out),
                ],
                total: 14,
                scroll: 0,
                cwd: r"~\projects\shop".into(),
                running: false,
                secs: 0.0,
                input,
                ghost: Some("git status".into()),
                chips: vec![("git status".into(), "что изменено".into()), ("git stash".into(), "убрать изменения в сторону".into()), ("git switch".into(), "перейти на ветку".into())],
                shell: "PowerShell 7",
            };
        }
        "system-all" | "system-more" => {
            ex.sys_scroll = if name == "system-more" { 2 } else { 0 };
            ex.vpn = Some("WireGuard".into());
            ex.uptime = 3 * 86400 + 4 * 3600;
        }
        "conns" => {
            use crate::net::Conn;
            ex.dev_tab = 1;
            let c = |name: &str, remote: &str, rport: u16, count: u32, lan: bool| Conn { name: name.into(), pid: 1, remote: remote.into(), rport, count, lan, routine: false };
            ex.conns = vec![
                c("chrome.exe", "142.250.74.110", 443, 14, false),
                c("Telegram.exe", "149.154.167.51", 443, 3, false),
                c("node.exe", "192.168.1.20", 5432, 2, true),
                c("Code.exe", "140.82.112.21", 443, 2, false),
                c("ssh.exe", "203.0.113.7", 22, 1, false),
            ];
            ex.net_filter = String::new();
        }
        "net" => {
            use crate::net::Adapter;
            ex.dev_tab = 2;
            ex.lan_ip = Some("192.168.1.34".into());
            ex.vpn = Some("WireGuard".into());
            ex.adapters = vec![
                Adapter { name: "WireGuard".into(), desc: "WireGuard Tunnel".into(), ipv4: vec!["10.8.0.2".into()], vpn: true, ..Default::default() },
                Adapter { name: "Wi-Fi".into(), desc: "Wi-Fi 6".into(), ipv4: vec!["192.168.1.34".into()], gateway: Some("192.168.1.1".into()), dns: vec!["192.168.1.1".into()], mbps: 866, wifi: true, ..Default::default() },
            ];
        }
        "colors" => {
            ex.dev_tab = 3;
            ex.colors = ["#D97757", "#58A6FF", "#3FB950", "#F0F3F6", "#0B0B0D", "#A371F7"].iter().map(|s| s.to_string()).collect();
        }
        "clips" => {
            ex.pocket_tab = 3;
            ex.clips = demo_clips(now);
            ex.clip_sync = true;
        }
        "clip-pick" => {
            ex.pocket_tab = 3;
            ex.clips = demo_clips(now);
            ex.clip_sel = Some(1);
        }
        "clip-sync" => {
            ex.pocket_tab = 3;
            ex.clip_setup = true;
            ex.clip_sync = true;
            ex.clip_code = "k7pm-x3dq-9vht".into();
            ex.clip_peers = vec!["192.168.1.50".into(), "server.local".into()];
            ex.lan_ip = Some("192.168.1.34".into());
            ex.host = "LAPTOP".into();
            ex.clip_status = Some("общий буфер включён · порт 47821".into());
        }
        "sessions" | "perm" => {
            if name == "perm" {
                ex.perms = vec![ui::PermView { id: "1".into(), project: "api".into(), tool: "Bash".into(), detail: "cargo test --release".into(), left: 24 }];
            }
            ex.sessions = vec![
                ui::SessView { project: "api".into(), state: 1, message: d("Разрешить запуск cargo test?").into(), since: now - 40, cost: Some(0.42), ctx: Some(38.0) },
                ui::SessView { project: "web".into(), state: 0, message: d("Сделай тёмную тему для настроек").into(), since: now - 190, cost: Some(1.87), ctx: Some(64.0) },
                ui::SessView { project: "docs".into(), state: 2, message: d("Обнови README под новый релиз").into(), since: now - 900, cost: Some(0.09), ctx: Some(12.0) },
                ui::SessView { project: "scripts".into(), state: 3, message: d("Почистить старые логи").into(), since: now - 3600, cost: None, ctx: None },
            ];
        }
        "pulse" | "status" => {
            if name == "status" {
                ex.health_detail = Some(2);
            }
            let hist = |ok: bool, base: u32| -> std::collections::VecDeque<Option<u32>> { (0..30).map(|i| if !ok && i > 26 { None } else { Some(base + (i * 37 % 60) as u32) }).collect() };
            ex.health = vec![
                Check { name: "acme.dev".into(), url: "https://acme.dev".into(), up: Some(true), status: 200, ms: 142, hist: hist(true, 110), since: now - 86400, err: String::new(), ..Default::default() },
                Check { name: "api.acme.dev".into(), url: "https://api.acme.dev/health".into(), up: Some(true), status: 200, ms: 88, hist: hist(true, 60), since: now - 7200, err: String::new(), ..Default::default() },
                Check {
                    name: "status.acme.dev".into(),
                    url: "https://status.acme.dev/api/sla.json".into(),
                    up: Some(true),
                    status: 200,
                    ms: 310,
                    hist: hist(true, 280),
                    since: now - 3 * 86400,
                    title: Some(d("Acme — состояние сервисов").into()),
                    services: [d("Сайт"), d("Магазин"), "API", d("Бот"), d("Почта"), "CDN"].iter().enumerate().map(|(i, n)| crate::health::Service { name: (*n).into(), up: i != 3, uptime: Some(99.9 - i as f32 * 0.03), u24: Some(if i == 3 { 96.5 } else { 100.0 }), u7: Some(99.95 - i as f32 * 0.02), days: (0..30).map(|d| if d < 4 { None } else if (d * 7 + i) % 23 == 0 { Some(99.2) } else if i == 3 && d == 29 { Some(96.5) } else { Some(100.0) }).collect() }).collect(),
                    ..Default::default()
                },
                Check { name: "staging.acme.dev".into(), url: "https://staging.acme.dev".into(), up: Some(false), status: 502, ms: 0, hist: hist(false, 200), since: now - 120, err: d("ответ 502").into(), ..Default::default() },
            ];
        }
        "shelf" | "tasks" => {
            let item = |kind, v: &str, ago: i64| Item { kind, value: v.into(), at: now - ago };
            ex.pocket = Pocket {
                shelf: vec![
                    item(Kind::File, d("C:/Users/alice/Downloads/отчёт-ноябрь.pdf"), 300),
                    item(Kind::File, d("C:/Users/alice/Pictures/Screenshots/Снимок 12.png"), 900),
                    item(Kind::Link, "https://github.com/acme/api/pull/42", 1800),
                    item(Kind::Text, d("Пароль Wi-Fi в переговорке — спросить у админа"), 3600),
                    item(Kind::File, d("C:/Users/alice/Desktop/макет-v3.fig"), 7200),
                ],
                tasks: vec![
                    Task { text: d("Ответить на ревью PR #42").into(), done: false, at: now - 600, done_at: 0 },
                    Task { text: d("Выложить релиз 0.3").into(), done: false, at: now - 3000, done_at: 0 },
                    Task { text: d("Купить бумагу для принтера").into(), done: true, at: now - 9000, done_at: now - 100 },
                ],
            };
            ex.pocket_tab = if name == "tasks" { 1 } else { 0 };
        }
        "apps" => {
            ex.pocket_tab = 2;
            ex.apps = ["Google Chrome", "Telegram", "Visual Studio Code", "Spotify", "Figma", d("Проводник"), d("Терминал"), "Docker Desktop"]
                .iter()
                .enumerate()
                .map(|(i, n)| ui::AppView { key: n.to_lowercase(), name: n.to_string(), on: i != 4 && i != 7, running: false })
                .collect();
        }
        "island" | "edge-island" => {
            ex.isl = 1.0;
            ex.island = Some(ui::IslandView { icon: "\u{E767}".into(), color: 0x58a6ff, title: d("Громкость").into(), bar: Some(0.45), value: "45".into(), ..Default::default() });
        }
        "island-claude" => {
            ex.isl = 1.0;
            ex.island = Some(ui::IslandView { icon: "\u{E7BA}".into(), color: 0xd29922, title: d("Claude ждёт разрешения").into(), sub: d("api · Разрешить запуск cargo test?").into(), ..Default::default() });
        }
        "pocket" => ex.drop_left = false,
        _ => {}
    }
    ex
}

/// English demo data for `--snapshot <dir> --lang en`.
fn d(s: &'static str) -> &'static str {
    if !crate::i18n::en() {
        return s;
    }
    DEMO.iter().find(|(ru, _)| *ru == s).map(|(_, en)| *en).unwrap_or(s)
}

const DEMO: &[(&str, &str)] = &[
    ("Кэш сборки: ускорить шаг тестов", "Build cache: speed up the test step"),
    ("Новая страница тарифов", "New pricing page"),
    ("Обновить зависимости", "Update dependencies"),
    ("Сборка и типы", "Build and types"),
    ("Тесты", "Tests"),
    ("Docker-образ", "Docker image"),
    ("Поправить отступы в шапке", "Fix header spacing"),
    ("Rust, Windows и немного музыки", "Rust, Windows and a bit of music"),
    ("Что такое ETag в двух словах?", "What is an ETag, in two sentences?"),
    ("Метка версии ответа сервера: клиент присылает её в `If-None-Match`, и если ничего не поменялось — сервер отвечает **304** без тела.", "A version tag for a server response: the client sends it back in `If-None-Match`, and if nothing changed the server answers **304** with no body."),
    ("Создай на рабочем столе папку Скрипты и положи туда скрипт, который чистит Temp", "Make a Scripts folder on my desktop and put a script there that cleans Temp"),
    ("Готово:\n\n⟦ok|Папка: ~\\Desktop\\Скрипты⟧\n⟦ok|Файл: ~\\Desktop\\Скрипты\\clean-temp.ps1⟧\n\nСкрипт **удаляет файлы старше 7 дней** из `%TEMP%`:\n\n```powershell\nGet-ChildItem $env:TEMP -Recurse |\n  Where-Object LastWriteTime -lt (Get-Date).AddDays(-7) |\n  Remove-Item -Recurse -ErrorAction SilentlyContinue\n```", "Done:\n\n⟦ok|Folder: ~\\Desktop\\Scripts⟧\n⟦ok|File: ~\\Desktop\\Scripts\\clean-temp.ps1⟧\n\nThe script **deletes files older than 7 days** from `%TEMP%`:\n\n```powershell\nGet-ChildItem $env:TEMP -Recurse |\n  Where-Object LastWriteTime -lt (Get-Date).AddDays(-7) |\n  Remove-Item -Recurse -ErrorAction SilentlyContinue\n```"),
    ("отчёт-ноябрь.pdf и ещё 2", "report-november.pdf and 2 more"),
    ("Встреча перенесена на четверг, 15:00", "Meeting moved to Thursday, 3 pm"),
    ("Ответ от 8.8.8.8: число байт=32 время=24мс TTL=117", "Reply from 8.8.8.8: bytes=32 time=24ms TTL=117"),
    ("Разрешить запуск cargo test?", "Allow running cargo test?"),
    ("Сделай тёмную тему для настроек", "Add a dark theme to settings"),
    ("Обнови README под новый релиз", "Update the README for the new release"),
    ("Почистить старые логи", "Clean up old logs"),
    ("Acme — состояние сервисов", "Acme — service status"),
    ("Сайт", "Website"),
    ("Магазин", "Store"),
    ("Бот", "Bot"),
    ("Почта", "Mail"),
    ("ответ 502", "response 502"),
    ("C:/Users/alice/Downloads/отчёт-ноябрь.pdf", "C:/Users/alice/Downloads/report-november.pdf"),
    ("C:/Users/alice/Pictures/Screenshots/Снимок 12.png", "C:/Users/alice/Pictures/Screenshots/Screenshot 12.png"),
    ("Пароль Wi-Fi в переговорке — спросить у админа", "Meeting-room Wi-Fi — ask the admin"),
    ("C:/Users/alice/Desktop/макет-v3.fig", "C:/Users/alice/Desktop/mockup-v3.fig"),
    ("Ответить на ревью PR #42", "Reply to the PR #42 review"),
    ("Выложить релиз 0.3", "Ship release 0.3"),
    ("Купить бумагу для принтера", "Buy printer paper"),
    ("Проводник", "File Explorer"),
    ("Терминал", "Terminal"),
    ("Громкость", "Volume"),
    ("Claude ждёт разрешения", "Claude needs permission"),
    ("api · Разрешить запуск cargo test?", "api · Allow running cargo test?"),
];

/// Пример истории буфера: текст, картинка, файлы, пришедшее по RDP и из виртуалки.
fn demo_clips(now: i64) -> Vec<crate::clip::Clip> {
    use crate::clip::{Clip, ClipData};
    // Картинка 64×40: градиент, DIB 32 бита снизу вверх.
    let (w, h) = (64u32, 40u32);
    let mut dib = vec![0u8; 40];
    dib[0] = 40;
    dib[4..8].copy_from_slice(&w.to_le_bytes());
    dib[8..12].copy_from_slice(&h.to_le_bytes());
    dib[12] = 1;
    dib[14] = 32;
    for y in 0..h {
        for x in 0..w {
            dib.extend_from_slice(&[(255 * x / w) as u8, (120 + 100 * y / h) as u8, 210, 255]);
        }
    }
    let (bmp, w, h) = crate::clip::dib_to_bmp(&dib).unwrap();
    let c = |data, ago, src: &str| Clip { data, at: now - ago, src: src.into() };
    vec![
        c(ClipData::Text("https://example.com/docs/getting-started".into()), 30, ""),
        c(ClipData::Image { bmp: std::sync::Arc::new(bmp), w, h, id: 7 }, 90, "RDP"),
        c(ClipData::Text("Get-Service | Where Status -eq Running".into()), 120, "RDP"),
        c(ClipData::Files(vec![r"C:\Users\demo\Desktop\report.pdf".into(), r"C:\Users\demo\Desktop\logo.png".into()]), 200, "VirtualBox"),
        c(ClipData::Text("cargo build --release".into()), 300, ""),
        c(ClipData::Text(d("Встреча перенесена на четверг, 15:00").into()), 1500, "VirtualBox"),
        c(ClipData::Text("#58A6FF".into()), 4000, ""),
    ]
}
