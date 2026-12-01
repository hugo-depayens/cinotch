//! «Пульс»: до пяти адресов (сайт, API, сервер), которые чёлка проверяет раз в минуту.
//! Ответ 200–399 — живой; нет ответа или ошибка — лежит (после повторной проверки через 5 с, чтобы не дёргаться
//! от разовых сбоев). Смена состояния — сообщение окну: «упал» / «снова работает». Никаких ключей: обычный GET.
use crate::http::Http;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_HEALTH: u32 = 0x8000 + 11;
pub const MAX: usize = 5;
const EVERY: Duration = Duration::from_secs(60);

/// Сервис со страницы статуса (если адрес отдаёт JSON со списком сервисов).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Service {
    pub name: String,
    pub up: bool,
    /// Аптайм за 30 дней (или какой есть), %.
    pub uptime: Option<f32>,
    pub u24: Option<f32>,
    pub u7: Option<f32>,
    /// Аптайм по дням, старые слева (до 30; None — нет данных).
    pub days: Vec<Option<f32>>,
}

#[derive(Clone, Debug, Default)]
pub struct Check {
    pub name: String,
    pub url: String,
    /// None — ещё не проверяли.
    pub up: Option<bool>,
    pub status: u16,
    pub ms: u32,
    /// Время ответа последних проверок (None — не ответил), старые слева.
    pub hist: VecDeque<Option<u32>>,
    /// Когда сменилось состояние (Unix).
    pub since: i64,
    pub err: String,
    /// Страница статуса: её заголовок и сервисы (пусто — обычный сайт).
    pub title: Option<String>,
    pub services: Vec<Service>,
}

impl Check {
    /// Доля удачных проверок из истории, %.
    pub fn uptime(&self) -> Option<f32> {
        (!self.hist.is_empty()).then(|| self.hist.iter().filter(|h| h.is_some()).count() as f32 * 100.0 / self.hist.len() as f32)
    }
}

pub struct HealthShared {
    pub checks: Mutex<Vec<Check>>,
    /// Смены состояния для «острова»: (имя, живой ли).
    pub changes: Mutex<Vec<(String, bool)>>,
    wake: (Mutex<bool>, Condvar),
}

fn ok_word(s: &str) -> bool {
    matches!(s.to_lowercase().as_str(), "up" | "ok" | "operational" | "online" | "healthy" | "pass" | "passing" | "none" | "green" | "true")
}

/// Страница статуса в JSON — общий вид, без привязки к сервису:
/// `{overall, groups:[{services:[{name,state,uptime:{30d}}]}]}`, `{services:[…]}`,
/// Atlassian Statuspage (`status.indicator`, `components[].status`). None — это не страница статуса.
pub fn parse_status(body: &[u8]) -> Option<(bool, Option<String>, Vec<Service>)> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let mut list: Vec<&serde_json::Value> = Vec::new();
    for g in v["groups"].as_array().into_iter().flatten() {
        list.extend(g["services"].as_array().into_iter().flatten());
    }
    list.extend(v["services"].as_array().into_iter().flatten());
    list.extend(v["components"].as_array().into_iter().flatten().filter(|c| !c["group"].as_bool().unwrap_or(false)));
    let services: Vec<Service> = list
        .into_iter()
        .filter_map(|x| {
            let name = x["name"].as_str()?.to_string();
            let st = &x["state"];
            let st = if st.is_null() { &x["status"] } else { st };
            let up = st.as_bool().unwrap_or_else(|| st.as_str().is_some_and(ok_word));
            let u = &x["uptime"];
            let f = |k: &str| u[k].as_f64().map(|f| f as f32);
            let uptime = f("30d").or(f("7d")).or(f("24h")).or(u.as_f64().map(|f| f as f32));
            let days: Vec<Option<f32>> = x["days"].as_array().map(|d| d.iter().map(|d| d["uptime"].as_f64().or(d.as_f64()).map(|f| f as f32)).collect()).unwrap_or_default();
            let days = days[days.len().saturating_sub(30)..].to_vec();
            Some(Service { name, up, uptime, u24: f("24h"), u7: f("7d"), days })
        })
        .collect();
    let overall = v["overall"].as_str().map(ok_word).or(v["status"]["indicator"].as_str().map(ok_word)).or(v["status"].as_str().map(ok_word));
    if services.is_empty() && overall.is_none() {
        return None;
    }
    let ok = overall.unwrap_or_else(|| services.iter().all(|s| s.up));
    let title = v["title"].as_str().or(v["page"]["name"].as_str()).map(String::from);
    Some((ok, title, services))
}

/// Имя по адресу: «https://api.example.com/health» → «api.example.com».
pub fn name_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_string()
}

/// Куда вести по клику: адрес без пути — «https://status.example.com/api/sla.json» → «https://status.example.com/».
pub fn origin(url: &str) -> String {
    let scheme = url.split("://").next().filter(|s| *s != url).unwrap_or("https");
    format!("{scheme}://{}/", name_of(url))
}

/// Привести введённое к адресу: без схемы — https://.
pub fn normalize(input: &str) -> Option<String> {
    let t = input.trim();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return None;
    }
    let url = if t.starts_with("http://") || t.starts_with("https://") { t.to_string() } else { format!("https://{t}") };
    let host = name_of(&url);
    (host.contains('.') || host.starts_with("localhost")).then_some(url)
}

impl HealthShared {
    /// Новый список адресов из настроек; проверить сразу.
    pub fn set_targets(&self, targets: &[(String, String)]) {
        {
            let mut c = self.checks.lock().unwrap();
            let old = std::mem::take(&mut *c);
            for (name, url) in targets.iter().take(MAX) {
                let mut ch = old.iter().find(|o| o.url == *url).cloned().unwrap_or_default();
                ch.name = if name.is_empty() { name_of(url) } else { name.clone() };
                ch.url = url.clone();
                c.push(ch);
            }
        }
        self.poke();
    }

    pub fn poke(&self) {
        let (m, cv) = &self.wake;
        *m.lock().unwrap() = true;
        cv.notify_one();
    }

    fn sleep(&self, d: Duration) {
        let (m, cv) = &self.wake;
        let g = m.lock().unwrap();
        let (mut g, _) = cv.wait_timeout_while(g, d, |woke| !*woke).unwrap();
        *g = false;
    }
}

pub fn spawn(hwnd: isize, targets: &[(String, String)]) -> Arc<HealthShared> {
    let sh = Arc::new(HealthShared { checks: Mutex::new(Vec::new()), changes: Mutex::new(Vec::new()), wake: (Mutex::new(false), Condvar::new()) });
    sh.set_targets(targets);
    let me = sh.clone();
    std::thread::spawn(move || {
        let Some(http) = Http::new() else { return };
        loop {
            let list: Vec<String> = me.checks.lock().unwrap().iter().map(|c| c.url.clone()).collect();
            let mut changed = false;
            for url in list {
                let (mut ok, mut status, mut ms, mut err, mut page) = probe(&http, &url);
                let was = me.checks.lock().unwrap().iter().find(|c| c.url == url).and_then(|c| c.up);
                if !ok && was != Some(false) {
                    // Разовый сбой не считаем: проверяем ещё раз.
                    std::thread::sleep(Duration::from_secs(5));
                    (ok, status, ms, err, page) = probe(&http, &url);
                }
                let mut c = me.checks.lock().unwrap();
                let Some(ch) = c.iter_mut().find(|c| c.url == url) else { continue };
                ch.status = status;
                ch.ms = ms;
                ch.err = err;
                if let Some((_, title, services)) = page {
                    // Упал или поднялся отдельный сервис — тоже на «остров».
                    if ch.up.is_some() {
                        for s in &services {
                            if let Some(old) = ch.services.iter().find(|o| o.name == s.name) {
                                if old.up != s.up {
                                    me.changes.lock().unwrap().push((format!("{} · {}", ch.name, s.name), s.up));
                                }
                            }
                        }
                    }
                    ch.title = title;
                    ch.services = services;
                }
                ch.hist.push_back(ok.then_some(ms));
                while ch.hist.len() > 30 {
                    ch.hist.pop_front();
                }
                if ch.up != Some(ok) {
                    if ch.up.is_some() {
                        me.changes.lock().unwrap().push((ch.name.clone(), ok));
                    }
                    ch.up = Some(ok);
                    ch.since = crate::util::now();
                }
                changed = true;
            }
            if changed {
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_HEALTH, WPARAM(0), LPARAM(0));
                }
            }
            me.sleep(EVERY);
        }
    });
    sh
}

type Probe = (bool, u16, u32, String, Option<(bool, Option<String>, Vec<Service>)>);

/// Одна проверка: (живой, код, мс, ошибка, страница статуса).
fn probe(http: &Http, url: &str) -> Probe {
    let t = Instant::now();
    match http.get(url, &[("Cache-Control", "no-cache")]) {
        Ok(r) => {
            let ms = t.elapsed().as_millis() as u32;
            let mut ok = (200..400).contains(&r.status);
            let status = if ok { parse_status(&r.body) } else { None };
            let mut err = if ok { String::new() } else { format!("ответ {}", r.status) };
            if let Some((all_ok, _, services)) = &status {
                if !all_ok {
                    ok = false;
                    let down: Vec<&str> = services.iter().filter(|s| !s.up).map(|s| s.name.as_str()).collect();
                    err = if down.is_empty() { "сбой по странице статуса".into() } else { format!("не работает: {}", down.join(", ")) };
                }
            }
            (ok, r.status, ms, err, status)
        }
        Err(e) => (false, 0, 0, e, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_pages() {
        let own = r#"{"title":"Acme","overall":"ok","groups":[{"name":"Сайты","services":[{"name":"Сайт","state":"up","uptime":{"24h":100,"30d":99.9}},{"name":"API","state":"down","uptime":{"30d":98.5}}]}]}"#.as_bytes();
        let (ok, title, s) = parse_status(own).unwrap();
        assert!(ok);
        assert_eq!(title.as_deref(), Some("Acme"));
        assert_eq!(s[0], Service { name: "Сайт".into(), up: true, uptime: Some(99.9), u24: Some(100.0), u7: None, days: vec![] });
        assert_eq!((s[1].up, s[1].uptime), (false, Some(98.5)));
        let sp = br#"{"page":{"name":"X"},"status":{"indicator":"minor"},"components":[{"name":"Web","status":"operational"},{"name":"DB","status":"major_outage"}]}"#;
        let (ok, _, s) = parse_status(sp).unwrap();
        assert!(!ok);
        assert_eq!(s.len(), 2);
        assert!(parse_status(b"<html>").is_none());
        assert!(parse_status(br#"{"hello":1}"#).is_none());
    }

    /// Своя страница статуса: `CINOTCH_SLA=файл.json cargo test -- --ignored real_status`.
    #[test]
    #[ignore]
    fn real_status() {
        let body = std::fs::read(std::env::var("CINOTCH_SLA").unwrap()).unwrap();
        let (ok, title, s) = parse_status(&body).expect("не распознано");
        println!("ok={ok} title={title:?} services={}", s.len());
        for x in &s {
            println!("  {} up={} {:?}", x.name, x.up, x.uptime);
        }
    }

    #[test]
    fn urls() {
        assert_eq!(normalize("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(normalize(" http://10.0.0.5:8080/health ").as_deref(), Some("http://10.0.0.5:8080/health"));
        assert_eq!(normalize("localhost:3000").as_deref(), Some("https://localhost:3000"));
        assert_eq!(normalize("not a url"), None);
        assert_eq!(normalize("word"), None);
        assert_eq!(name_of("https://api.example.com/health?x=1"), "api.example.com");
        assert_eq!(origin("https://status.example.com/api/sla.json"), "https://status.example.com/");
        assert_eq!(origin("http://10.0.0.5:8080/health"), "http://10.0.0.5:8080/");
    }
}
