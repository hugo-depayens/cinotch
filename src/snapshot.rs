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
        run(10, "CI", 128, RunState::Running, 214, 0, "Кэш сборки: ускорить шаг тестов"),
        run(9, "Deploy", 61, RunState::Success, 3600, 74, "Новая страница тарифов"),
        run(8, "CI", 127, RunState::Success, 3700, 582, "Новая страница тарифов"),
        run(7, "CI", 126, RunState::Failure, 9000, 410, "Обновить зависимости"),
    ];
    s.typical.insert("api/1".into(), 600);
    let job = |name: &str, state, done, total, step: &str, started| Job { name: name.into(), state, done, ok: done, total, step: step.into(), failed_step: String::new(), started, completed: 0 };
    s.jobs.insert(10, vec![job("Сборка и типы", RunState::Success, 9, 9, "", t - 214), job("Тесты", RunState::Running, 6, 14, "cargo test", t - 150), job("Docker-образ", RunState::Queued, 0, 7, "", 0)]);
    let commit = |sha: &str, msg: &str, who: &str, ago: i64, repo: &str| Commit { sha: sha.into(), repo: repo.into(), message: msg.into(), author: who.into(), avatar: String::new(), date: t - ago, url: String::new() };
    s.commits = vec![
        commit("4f1c2a9", "Кэш сборки: ускорить шаг тестов", "alice", 240, "api"),
        commit("9b03e7d", "Новая страница тарифов", "bob", 3650, "web"),
        commit("c7d81f0", "Поправить отступы в шапке", "bob", 7400, "web"),
        commit("1aa5e62", "Обновить зависимости", "alice", 9100, "api"),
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
        bio: "Rust, Windows и немного музыки".into(),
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
    };

    let a = Ask {
        question: "Создай на рабочем столе папку Скрипты и положи туда скрипт, который чистит Temp".into(),
        answer: "Готово:\n\n⟦ok|Папка: ~\\Desktop\\Скрипты⟧\n⟦ok|Файл: ~\\Desktop\\Скрипты\\clean-temp.ps1⟧\n\nСкрипт **удаляет файлы старше 7 дней** из `%TEMP%`:\n\n```powershell\nGet-ChildItem $env:TEMP -Recurse |\n  Where-Object LastWriteTime -lt (Get-Date).AddDays(-7) |\n  Remove-Item -Recurse -ErrorAction SilentlyContinue\n```\n\n- запуск: правый клик → *Выполнить с PowerShell*\n- ничего не трогает, кроме `Temp`".into(),
        took: Some(3.2),
        turns: 1,
        follow: false,
        ..Default::default()
    };
    (s, m, tel, a)
}

pub fn render_all(dir: &Path) -> windows::core::Result<()> {
    std::fs::create_dir_all(dir).ok();
    let (s, m, t, a) = data();
    let c = Config { org: "acme".into(), ..Config::default() };
    let mut g = Gfx::new()?;
    g.dpi = 192.0;
    let scale = 2.0;
    // (файл, раскрыта, режим, страница, настройки)
    let scenes: [(&str, f32, Mode, usize, bool); 11] = [
        ("collapsed", 0.0, Mode::Ci, 0, false),
        ("ci", 1.0, Mode::Ci, 0, false),
        ("build", 1.0, Mode::Ci, 3, false),
        ("activity", 1.0, Mode::Ci, 2, false),
        ("media", 1.0, Mode::Media, 0, false),
        ("system", 1.0, Mode::Sys, 0, false),
        ("ask", 1.0, Mode::Ask, 0, false),
        ("settings", 1.0, Mode::Ci, 0, true),
        ("profile", 1.0, Mode::Ci, 4, false),
        ("repos", 1.0, Mode::Ci, 5, false),
        ("pocket", 1.0, Mode::Drop, 0, false),
    ];
    for (name, x, mode, page, settings) in scenes {
        let eh = ui::panel_h(mode);
        let (wd, hd) = ui::size(x, true, ui::panel_w(mode), eh);
        let pocket = (mode == Mode::Drop).then(|| DropView { names: "отчёт-ноябрь.pdf и ещё 2".into(), stage: DropStage::Hover, cx: wd / 2.0 + 70.0, cy: 60.0 });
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
        };
        g.ensure_dib(wp, hp)?;
        g.begin(wp, hp)?;
        ui::draw(&mut g, &v, &s, &c, &m, &t, &a);
        g.end()?;
        g.save_png(&dir.join(format!("{name}.png")), wp, hp)?;
    }
    Ok(())
}
