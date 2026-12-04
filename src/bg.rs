//! Фоновые дела: свои плитки (команды), ближайшая встреча из календаря (ICS),
//! уведомления других программ, проверка новой версии. Окно будит `WM_APP_BG`.
use crate::gh::Shared;
use crate::http::Http;
use crate::notes::Note;
use crate::util::{days_from_civil, now, tz_offset};
use std::collections::{HashMap, HashSet};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_BG: u32 = 0x8000 + 13;
/// Где лежат релизы.
pub const REPO: &str = "hugo-depayens/cinotch";

/// Плитка: название, последний вывод команды, получилось ли, когда.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tile {
    pub name: String,
    pub text: String,
    pub ok: bool,
    pub at: i64,
}

/// Встреча из календаря.
#[derive(Clone, Debug, PartialEq)]
pub struct Meeting {
    pub title: String,
    pub start: i64,
    pub end: i64,
    pub link: Option<String>,
}

pub enum Ev {
    Note(Note),
    Soon(Meeting),
    Update(String),
    /// Просто сказать на «острове»: заголовок, подпись, цвет.
    Info(String, String, u32),
    /// Новая версия на месте — перезапуститься.
    Restart,
    /// Внешний адрес узнан (None — не вышло).
    PublicIp(Option<String>),
}

#[derive(Default)]
pub struct BgShared {
    pub events: Mutex<Vec<Ev>>,
    pub tiles: Mutex<Vec<Tile>>,
    pub next: Mutex<Option<Meeting>>,
    /// Запустить плитку сейчас (номер).
    pub run_now: Mutex<Option<usize>>,
}

fn wake(hwnd: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_BG, WPARAM(0), LPARAM(0));
    }
}

pub fn spawn(hwnd: isize, sh: Arc<Shared>) -> Arc<BgShared> {
    let bg = Arc::new(BgShared::default());
    {
        let (bg, sh) = (bg.clone(), sh.clone());
        std::thread::spawn(move || tiles_loop(hwnd, &sh, &bg));
    }
    {
        let bg = bg.clone();
        std::thread::spawn(move || misc_loop(hwnd, &sh, &bg));
    }
    bg
}

/// Выполнить команду без окна; первая непустая строка вывода (или ошибки).
pub fn run_cmd(cmd: &str, limit: Duration) -> (bool, String) {
    let child = Command::new("cmd").args(["/D", "/C", cmd]).creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let Ok(mut child) = child else { return (false, "не запустилась".into()) };
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if t.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                return (false, "слишком долго".into());
            }
        }
    }
    let Ok(out) = child.wait_with_output() else { return (false, "нет вывода".into()) };
    let pick = |b: &[u8]| String::from_utf8_lossy(b).lines().map(str::trim).find(|l| !l.is_empty()).map(|l| l.chars().take(80).collect::<String>());
    match pick(&out.stdout) {
        Some(s) => (out.status.success(), s),
        None => (out.status.success(), pick(&out.stderr).unwrap_or_else(|| if out.status.success() { "готово".into() } else { "ошибка".into() })),
    }
}

fn tiles_loop(hwnd: isize, sh: &Shared, bg: &BgShared) {
    let mut last: HashMap<String, Instant> = HashMap::new();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let cfg = sh.cfg.lock().unwrap().clone();
        let forced = bg.run_now.lock().unwrap().take();
        {
            // Список плиток следует настройкам; вывод сохраняем по имени.
            let mut tiles = bg.tiles.lock().unwrap();
            let old = std::mem::take(&mut *tiles);
            *tiles = cfg.widgets.iter().map(|(n, _, _)| old.iter().find(|t| t.name == *n).cloned().unwrap_or(Tile { name: n.clone(), ..Default::default() })).collect();
        }
        if !cfg.tab_on("dev") {
            continue;
        }
        for (i, (name, cmd, every)) in cfg.widgets.iter().enumerate() {
            let due = forced == Some(i) || last.get(name).is_none_or(|t| t.elapsed() >= Duration::from_secs(*every as u64));
            if !due {
                continue;
            }
            last.insert(name.clone(), Instant::now());
            let (ok, text) = run_cmd(cmd, Duration::from_secs(20));
            if let Some(t) = bg.tiles.lock().unwrap().iter_mut().find(|t| t.name == *name) {
                *t = Tile { name: name.clone(), text, ok, at: now() };
            }
            wake(hwnd);
        }
    }
}

fn misc_loop(hwnd: isize, sh: &Shared, bg: &BgShared) {
    let http = Http::new();
    let mut cal_at: Option<Instant> = None;
    let mut cal_urls: Vec<String> = Vec::new();
    let mut meetings: Vec<Meeting> = Vec::new();
    let mut told: HashSet<(String, i64)> = HashSet::new();
    let mut seen: Option<HashSet<u32>> = None;
    // First check a minute after start, then every 6 hours. (Instant minus hours can underflow right after boot.)
    let mut upd_next = Instant::now() + Duration::from_secs(60);
    let mut upd_told: Option<String> = None;
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let cfg = sh.cfg.lock().unwrap().clone();
        // Календарь: раз в 10 минут или сразу после смены ссылок.
        if cfg.calendars.is_empty() {
            meetings.clear();
        } else if cal_urls != cfg.calendars || cal_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(600)) {
            cal_at = Some(Instant::now());
            cal_urls = cfg.calendars.clone();
            if let Some(h) = &http {
                let (t, off) = (now(), tz_offset());
                let mut all = Vec::new();
                for u in &cal_urls {
                    let url = u.replacen("webcal://", "https://", 1);
                    if let Ok(r) = h.get(&url, &[]) {
                        if r.status == 200 {
                            all.extend(parse_ics(&String::from_utf8_lossy(&r.body), t, off));
                        }
                    }
                }
                all.sort_by_key(|m| m.start);
                meetings = all;
            }
        }
        let t = now();
        let next = meetings.iter().find(|m| m.end > t).cloned();
        if *bg.next.lock().unwrap() != next {
            *bg.next.lock().unwrap() = next.clone();
            wake(hwnd);
        }
        if let Some(m) = next.filter(|m| m.start > t && m.start - t <= 300) {
            if told.insert((m.title.clone(), m.start)) {
                bg.events.lock().unwrap().push(Ev::Soon(m));
                wake(hwnd);
            }
        }
        // Уведомления: новые с прошлого раза; при включении — только запоминаем, что уже было.
        if cfg.notes {
            if let Ok(list) = crate::notes::current() {
                let ids: HashSet<u32> = list.iter().map(|n| n.id).collect();
                if let Some(prev) = &seen {
                    let fresh: Vec<Note> = list.into_iter().filter(|n| !(prev.contains(&n.id) || n.title.is_empty() && n.body.is_empty())).collect();
                    if !fresh.is_empty() {
                        bg.events.lock().unwrap().extend(fresh.into_iter().map(Ev::Note));
                        wake(hwnd);
                    }
                }
                seen = Some(ids);
            }
        } else {
            seen = None;
        }
        // Новая версия: раз в 6 часов.
        if cfg.updates && Instant::now() >= upd_next {
            upd_next = Instant::now() + Duration::from_secs(6 * 3600);
            if let Some(ver) = http.as_ref().and_then(latest_version) {
                if newer(&ver, env!("CARGO_PKG_VERSION")) && upd_told.as_deref() != Some(ver.as_str()) {
                    upd_told = Some(ver.clone());
                    bg.events.lock().unwrap().push(Ev::Update(ver));
                    wake(hwnd);
                }
            }
        }
    }
}

/// Номер последнего релиза («0.4.0»).
pub fn latest_version(h: &Http) -> Option<String> {
    let r = h.get(&format!("https://api.github.com/repos/{REPO}/releases/latest"), &[("Accept", "application/vnd.github+json")]).ok()?;
    if r.status != 200 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&r.body).ok()?;
    Some(v["tag_name"].as_str()?.trim_start_matches('v').to_string())
}

/// «0.10.0» новее «0.9.3».
pub fn newer(a: &str, b: &str) -> bool {
    let parse = |s: &str| s.split(['.', '-']).take(3).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parse(a) > parse(b)
}

// ---------- ICS ----------

fn unescape(s: &str) -> String {
    s.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

/// «20261203T150000Z» → Unix; без Z — местное время; «20261203» (весь день) — None.
fn ics_time(v: &str, off: i64) -> Option<i64> {
    let v = v.trim();
    if v.len() < 15 || v.as_bytes().get(8) != Some(&b'T') {
        return None;
    }
    let n = |a: usize, b: usize| v.get(a..b)?.parse::<i64>().ok();
    let day = days_from_civil(n(0, 4)?, n(4, 6)?, n(6, 8)?);
    let secs = day * 86400 + n(9, 11)? * 3600 + n(11, 13)? * 60 + n(13, 15)?;
    Some(if v.ends_with('Z') { secs } else { secs - off })
}

/// Ссылка для подключения: сначала известные сервисы видеозвонков, потом поле URL.
fn join_link(fields: &[&str]) -> Option<String> {
    const KNOWN: [&str; 7] = ["meet.google.com", "zoom.us", "teams.microsoft.com", "teams.live.com", "telemost.yandex", "webex.com", "whereby.com"];
    let mut first = None;
    for f in fields {
        let mut rest = *f;
        while let Some(i) = rest.find("https://") {
            let tail = &rest[i..];
            let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>' | '\\' | ')')).unwrap_or(tail.len());
            let url = &tail[..end];
            if KNOWN.iter().any(|k| url.contains(k)) {
                return Some(url.to_string());
            }
            first.get_or_insert_with(|| url.to_string());
            rest = &tail[end..];
        }
    }
    first
}

/// Встречи из ICS в окне «сутки назад … двое суток вперёд», с простыми повторами (каждый день/неделю).
pub fn parse_ics(text: &str, now: i64, off: i64) -> Vec<Meeting> {
    // Склеить перенесённые строки.
    let mut lines: Vec<String> = Vec::new();
    for l in text.lines() {
        if (l.starts_with(' ') || l.starts_with('\t')) && !lines.is_empty() {
            lines.last_mut().unwrap().push_str(&l[1..]);
        } else {
            lines.push(l.to_string());
        }
    }
    struct Ev {
        uid: String,
        start: Option<i64>,
        end: Option<i64>,
        title: String,
        fields: Vec<String>,
        rrule: Option<String>,
        exdates: Vec<i64>,
        recur_id: Option<i64>,
        cancelled: bool,
    }
    let mut evs: Vec<Ev> = Vec::new();
    let mut cur: Option<Ev> = None;
    for l in &lines {
        if l == "BEGIN:VEVENT" {
            cur = Some(Ev { uid: String::new(), start: None, end: None, title: String::new(), fields: Vec::new(), rrule: None, exdates: Vec::new(), recur_id: None, cancelled: false });
            continue;
        }
        if l == "END:VEVENT" {
            if let Some(e) = cur.take() {
                evs.push(e);
            }
            continue;
        }
        let Some(e) = cur.as_mut() else { continue };
        let Some((key, val)) = l.split_once(':') else { continue };
        let name = key.split(';').next().unwrap_or("");
        match name {
            "UID" => e.uid = val.to_string(),
            "DTSTART" => e.start = ics_time(val, off),
            "DTEND" => e.end = ics_time(val, off),
            "SUMMARY" => e.title = unescape(val),
            "LOCATION" | "DESCRIPTION" | "URL" | "X-GOOGLE-CONFERENCE" => e.fields.push(unescape(val)),
            "RRULE" => e.rrule = Some(val.to_string()),
            "EXDATE" => e.exdates.extend(val.split(',').filter_map(|v| ics_time(v, off))),
            "RECURRENCE-ID" => e.recur_id = ics_time(val, off),
            "STATUS" => e.cancelled = val.eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }
    // Перенесённые разы повторяющихся встреч заменяют исходные.
    let moved: HashSet<(String, i64)> = evs.iter().filter_map(|e| Some((e.uid.clone(), e.recur_id?))).collect();
    let (from, to) = (now - 86400, now + 2 * 86400);
    let mut out = Vec::new();
    for e in &evs {
        let Some(start) = e.start else { continue };
        let dur = e.end.map(|x| (x - start).max(0)).unwrap_or(1800);
        let fields: Vec<&str> = e.fields.iter().map(String::as_str).collect();
        let mk = |s: i64| Meeting { title: if e.title.is_empty() { "Встреча".into() } else { e.title.clone() }, start: s, end: s + dur, link: join_link(&fields) };
        let skip = |s: i64| e.exdates.contains(&s) || (e.recur_id.is_none() && moved.contains(&(e.uid.clone(), s)));
        if e.cancelled {
            continue;
        }
        let Some(rule) = e.rrule.as_ref().filter(|_| e.recur_id.is_none()) else {
            if start < to && start + dur > from {
                out.push(mk(start));
            }
            continue;
        };
        let part = |k: &str| rule.split(';').find_map(|p| p.strip_prefix(k).and_then(|x| x.strip_prefix('=')));
        let freq = part("FREQ").unwrap_or("");
        let interval = part("INTERVAL").and_then(|x| x.parse::<i64>().ok()).unwrap_or(1).max(1);
        let count = part("COUNT").and_then(|x| x.parse::<usize>().ok());
        let until = part("UNTIL").and_then(|x| if x.len() == 8 { ics_time(&format!("{x}T235959Z"), off) } else { ics_time(x, off) });
        const DAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
        let wd = |t: i64| ((t + off).div_euclid(86400) + 3).rem_euclid(7) as usize;
        let byday: Vec<usize> = part("BYDAY").map(|b| b.split(',').filter_map(|d| DAYS.iter().position(|x| d.ends_with(x))).collect()).unwrap_or_default();
        if freq != "DAILY" && freq != "WEEKLY" {
            continue;
        }
        let start_week = ((start + off).div_euclid(86400) + 3).div_euclid(7);
        let mut n = 0usize;
        let mut k = 0i64;
        loop {
            let s = start + k * 86400;
            k += 1;
            if s > to || until.is_some_and(|u| s > u) || count.is_some_and(|c| n >= c) || k > 4000 {
                break;
            }
            let ok = match freq {
                "DAILY" => (k - 1) % interval == 0,
                _ => {
                    let week = ((s + off).div_euclid(86400) + 3).div_euclid(7) - start_week;
                    week % interval == 0 && if byday.is_empty() { wd(s) == wd(start) } else { byday.contains(&wd(s)) }
                }
            };
            if !ok {
                continue;
            }
            n += 1;
            if s + dur > from && !skip(s) {
                out.push(mk(s));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("0.10.0", "0.9.3"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(!newer("0.3.0", "0.3.0"));
        assert!(!newer("0.2.9", "0.3.0"));
    }

    #[test]
    fn commands() {
        let (ok, text) = run_cmd("echo  hello  ", Duration::from_secs(5));
        assert!(ok);
        assert_eq!(text, "hello");
        let (ok, _) = run_cmd("exit 3", Duration::from_secs(5));
        assert!(!ok);
    }

    #[test]
    fn ics() {
        // Среда 2026-12-02 10:00 UTC — «сейчас».
        let now = days_from_civil(2026, 12, 2) * 86400 + 10 * 3600;
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261202T120000Z\r\nDTEND:20261202T123000Z\r\nSUMMARY:Созвон\\, команда\r\nDESCRIPTION:Ссылка: https://meet.google.com/abc-defg-hij\\nи ещё https://example.com\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:b\r\nDTSTART;TZID=Asia/Tashkent:20261101T090000\r\nDTEND;TZID=Asia/Tashkent:20261101T091500\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,TH\r\nEXDATE;TZID=Asia/Tashkent:20261203T090000\r\nSUMMARY:Стендап\r\nLOCATION:https://zoom.us/j/1\r\n 23\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:c\r\nDTSTART;VALUE=DATE:20261202\r\nSUMMARY:Весь день\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let off = 5 * 3600;
        let m = parse_ics(text, now, off);
        let first = m.iter().find(|x| x.title == "Созвон, команда").expect("встреча");
        assert_eq!(first.start, now + 2 * 3600);
        assert_eq!(first.link.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
        // Стендап по пн и чт; чт 3 декабря исключён, пн 30 ноября — больше суток назад.
        let stand: Vec<_> = m.iter().filter(|x| x.title == "Стендап").collect();
        assert!(stand.is_empty(), "{stand:?}");
        assert!(!m.iter().any(|x| x.title == "Весь день"));
        // Без исключения — четверг на месте, ссылка склеена из перенесённой строки.
        let m2 = parse_ics(&text.replace("EXDATE", "X-NONE"), now, off);
        let thu = m2.iter().find(|x| x.title == "Стендап").expect("четверг");
        assert_eq!(thu.start, days_from_civil(2026, 12, 3) * 86400 + 9 * 3600 - off);
        assert_eq!(thu.link.as_deref(), Some("https://zoom.us/j/123"));
    }
}
