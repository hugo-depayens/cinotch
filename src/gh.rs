//! Опрос GitHub в отдельном потоке: прогоны Actions, коммиты, активность за год.
use crate::conf::{self, Config};
use crate::http::Http;
use crate::util::{first_line, now, parse_iso};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunState {
    Queued,
    Running,
    Success,
    Failure,
    Cancelled,
    Skipped,
    Unknown,
}

impl RunState {
    pub fn active(self) -> bool {
        matches!(self, RunState::Queued | RunState::Running)
    }
}

#[derive(Clone, Debug)]
pub struct Run {
    pub id: u64,
    pub workflow_id: u64,
    pub repo: String,
    pub workflow: String,
    pub number: u64,
    pub branch: String,
    pub title: String,
    pub state: RunState,
    pub created: i64,
    pub started: i64,
    pub updated: i64,
    pub url: String,
    /// Прогон даже не начался: GitHub не смог прочитать файл workflow (startup_failure).
    pub startup: bool,
}

/// Сбой запуска, после которого в репозитории уже что-то запускалось, — устарел и статус не портит.
fn stale_startup(r: &Run, runs: &[Run]) -> bool {
    r.startup && runs.iter().any(|o| o.repo == r.repo && o.id != r.id && o.created > r.created)
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub sha: String,
    pub repo: String,
    pub message: String,
    pub author: String,
    pub avatar: String,
    pub date: i64,
    pub url: String,
}

/// Job прогона: сколько шагов прошло, какой идёт, на каком упал.
#[derive(Clone, Debug)]
pub struct Job {
    pub name: String,
    pub state: RunState,
    pub done: u32,
    pub ok: u32,
    pub total: u32,
    pub step: String,
    pub failed_step: String,
    pub started: i64,
    pub completed: i64,
}

/// Ваш профиль GitHub (страница «Профиль»).
#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub login: String,
    pub name: String,
    pub avatar: String,
    pub bio: String,
    pub url: String,
    pub repos: u64,
    pub followers: u64,
    pub created: i64,
    /// Вклад за год по календарю GitHub (коммиты, PR, issues, ревью — во всех репозиториях).
    pub year: u64,
}

/// Ваш репозиторий (страница «Мои репозитории»).
#[derive(Clone, Debug)]
pub struct MyRepo {
    pub name: String,
    pub full: String,
    pub private: bool,
    pub fork: bool,
    pub lang: String,
    pub stars: u64,
    pub pushed: i64,
    pub url: String,
    /// Последний прогон Actions (если есть).
    pub ci: Option<RunState>,
}

#[derive(Default)]
pub struct Snapshot {
    pub org: String,
    pub org_avatar: String,
    pub orgs: Vec<String>,
    pub org_repos: Vec<String>,
    pub tracked: Vec<String>,
    pub runs: Vec<Run>,
    pub commits: Vec<Commit>,
    /// Недели (начало недели, воскресенье — Unix) с коммитами по дням.
    pub weeks: Vec<(i64, [u32; 7])>,
    pub error: Option<String>,
    pub loaded: bool,
    pub updated: i64,
    pub avatars: HashMap<String, Arc<Vec<u8>>>,
    /// Job'ы идущих и последних прогонов.
    pub jobs: HashMap<u64, Vec<Job>>,
    /// Обычная длительность успешного прогона: ключ «репозиторий/workflow_id».
    pub typical: HashMap<String, i64>,
    pub me: Option<Profile>,
    pub my_repos: Vec<MyRepo>,
    /// Календарь вкладов: недели (воскресенье — Unix) по дням.
    pub contrib: Vec<(i64, [u32; 7])>,
}

pub fn typical_key(r: &Run) -> String {
    format!("{}/{}", r.repo, r.workflow_id)
}

pub struct Shared {
    pub snap: Mutex<Snapshot>,
    pub cfg: Mutex<Config>,
}

pub enum Cmd {
    Refresh,
    Quit,
}

pub const WM_APP_DATA: u32 = 0x8000 + 1;
pub const EV_COMMIT: usize = 1;
pub const EV_RUN_DONE: usize = 2;
pub const EV_RUN_START: usize = 4;

/// Общий статус: по последнему прогону каждого workflow.
pub fn overall(runs: &[Run]) -> RunState {
    let mut seen = HashSet::new();
    let mut latest = Vec::new();
    for r in runs {
        if r.state == RunState::Skipped || stale_startup(r, runs) {
            continue;
        }
        if seen.insert((r.repo.as_str(), r.workflow.as_str())) {
            latest.push(r.state);
        }
    }
    if latest.iter().any(|s| s.active()) {
        RunState::Running
    } else if latest.contains(&RunState::Failure) {
        RunState::Failure
    } else if latest.contains(&RunState::Success) {
        RunState::Success
    } else {
        RunState::Unknown
    }
}

/// Что показать в свёрнутой чёлке: идущий прогон, иначе последний.
pub fn headline(runs: &[Run]) -> Option<&Run> {
    runs.iter().find(|r| r.state.active()).or_else(|| runs.iter().find(|r| r.state != RunState::Skipped && !stale_startup(r, runs))).or(runs.first())
}

pub fn spawn(shared: Arc<Shared>, hwnd: isize) -> Sender<Cmd> {
    let (tx, rx) = channel();
    std::thread::spawn(move || Worker::new(shared, hwnd).run(rx));
    tx
}

struct Worker {
    sh: Arc<Shared>,
    hwnd: isize,
    http: Option<Http>,
    cfg: Config,
    token: Option<String>,
    /// Запасные токены: если GitHub отклонил текущий, пробуем следующий.
    tokens: Vec<String>,
    tok_idx: usize,
    cache: HashMap<String, (String, Vec<u8>)>,
    orgs: Vec<(String, String)>,
    orgs_at: i64,
    repo_list: Vec<(String, i64)>,
    repos_org: String,
    repos_at: i64,
    stats_at: i64,
    stats_tries: u32,
    stats_for: Vec<String>,
    runs: HashMap<String, Vec<Run>>,
    commits: HashMap<String, Vec<Commit>>,
    weeks: HashMap<String, Vec<(i64, [u32; 7])>>,
    seen: HashSet<String>,
    states: HashMap<u64, RunState>,
    first: bool,
    avatar_fail: HashSet<String>,
    jobs: HashMap<u64, Vec<Job>>,
    /// Прогоны, чьи job'ы прочитаны уже после завершения — их больше не трогаем.
    jobs_final: HashSet<u64>,
    typical: HashMap<String, (i64, i64)>,
    /// `--demo`: подмешать выдуманный идущий прогон, чтобы посмотреть полосу без настоящего CI.
    demo: Option<i64>,
    me: Option<Profile>,
    me_at: i64,
    my_repos: Vec<MyRepo>,
    my_at: i64,
    contrib: Vec<(i64, [u32; 7])>,
}

impl Worker {
    fn new(sh: Arc<Shared>, hwnd: isize) -> Worker {
        let cfg = sh.cfg.lock().unwrap().clone();
        Worker {
            sh,
            hwnd,
            http: None,
            cfg,
            token: None,
            tokens: Vec::new(),
            tok_idx: 0,
            cache: HashMap::new(),
            orgs: Vec::new(),
            orgs_at: 0,
            repo_list: Vec::new(),
            repos_org: String::new(),
            repos_at: 0,
            stats_at: 0,
            stats_tries: 0,
            stats_for: Vec::new(),
            runs: HashMap::new(),
            commits: HashMap::new(),
            weeks: HashMap::new(),
            seen: HashSet::new(),
            states: HashMap::new(),
            first: true,
            avatar_fail: HashSet::new(),
            jobs: HashMap::new(),
            jobs_final: HashSet::new(),
            typical: HashMap::new(),
            demo: std::env::args().any(|a| a == "--demo").then(|| now() - 140),
            me: None,
            me_at: 0,
            my_repos: Vec::new(),
            my_at: 0,
            contrib: Vec::new(),
        }
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            let active = self.cycle();
            let poll = self.cfg.poll_seconds.max(10) as u64;
            let wait = if self.stats_tries > 0 { 6 } else if active { poll.min(10) } else { poll };
            match rx.recv_timeout(Duration::from_secs(wait)) {
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
        }
    }

    fn json(&mut self, url: &str) -> Result<Option<Value>, String> {
        for _ in 0..6 {
            match self.json_once(url) {
                Err(e) if e == "401" => {
                    // Этот токен не годится — следующий из найденных на компьютере.
                    self.tok_idx += 1;
                    self.token = None;
                    if self.tok_idx >= self.tokens.len() {
                        self.tokens.clear();
                        self.tok_idx = 0;
                        return Err("GitHub не принял ни один найденный токен".into());
                    }
                }
                r => return r,
            }
        }
        Err("GitHub не принял токен".into())
    }

    fn json_once(&mut self, url: &str) -> Result<Option<Value>, String> {
        if self.token.is_none() {
            if self.tokens.is_empty() {
                self.tokens = conf::token_candidates(&self.cfg);
                self.tok_idx = 0;
            }
            self.token = self.tokens.get(self.tok_idx).cloned();
        }
        let token = self.token.clone().ok_or("Нет токена GitHub")?;
        // Токен — только самому GitHub API, никуда больше.
        if !url.starts_with("https://api.github.com/") {
            return Err("адрес не GitHub API".into());
        }
        let etag = self.cache.get(url).map(|(e, _)| e.clone());
        let resp = {
            let http = self.http.as_ref().ok_or("WinHTTP недоступен")?;
            let auth = format!("Bearer {token}");
            let mut h = vec![("Authorization", auth.as_str()), ("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", "2022-11-28")];
            if let Some(e) = etag.as_deref() {
                h.push(("If-None-Match", e));
            }
            http.get(url, &h)?
        };
        let body = match resp.status {
            200 => {
                if let Some(e) = resp.etag {
                    self.cache.insert(url.to_string(), (e, resp.body.clone()));
                }
                resp.body
            }
            304 => self.cache.get(url).map(|(_, b)| b.clone()).unwrap_or_default(),
            202 => return Ok(None),
            // 409 — пустой репозиторий: коммитов и активности просто нет.
            204 | 409 => return Ok(Some(Value::Array(Vec::new()))),
            401 => return Err("401".into()),
            403 | 429 => return Err("GitHub: лимит запросов или нет прав".into()),
            404 => return Err("GitHub: не найдено".into()),
            s => return Err(format!("GitHub ответил {s}")),
        };
        serde_json::from_slice(&body).map(Some).map_err(|_| "Не разобрал ответ GitHub".to_string())
    }

    /// GraphQL GitHub (календарь вкладов есть только там). Тот же токен, только api.github.com.
    fn graphql(&mut self, query: &str) -> Option<Value> {
        let token = self.token.clone()?;
        let http = self.http.as_ref()?;
        let auth = format!("Bearer {token}");
        let body = serde_json::json!({ "query": query }).to_string();
        let r = http.post("https://api.github.com/graphql", &[("Authorization", auth.as_str()), ("Content-Type", "application/json")], body.as_bytes()).ok()?;
        if r.status != 200 {
            return None;
        }
        serde_json::from_slice(&r.body).ok()
    }

    /// Профиль, свои репозитории и календарь вкладов: раз в 10–30 минут, с ETag почти бесплатно.
    fn personal(&mut self, now: i64, err: &mut Option<String>) {
        if self.me_at == 0 || now - self.me_at > 1800 {
            match self.json("https://api.github.com/user") {
                Ok(Some(v)) => {
                    let mut p = Profile {
                        login: s(&v["login"]),
                        name: s(&v["name"]),
                        avatar: s(&v["avatar_url"]),
                        bio: s(&v["bio"]),
                        url: s(&v["html_url"]),
                        repos: v["public_repos"].as_u64().unwrap_or(0) + v["owned_private_repos"].as_u64().unwrap_or(0),
                        followers: v["followers"].as_u64().unwrap_or(0),
                        created: iso(&v["created_at"]),
                        year: 0,
                    };
                    let q = "query{viewer{contributionsCollection{contributionCalendar{totalContributions weeks{firstDay contributionDays{contributionCount weekday}}}}}}";
                    if let Some(g) = self.graphql(q) {
                        let cal = &g["data"]["viewer"]["contributionsCollection"]["contributionCalendar"];
                        p.year = cal["totalContributions"].as_u64().unwrap_or(0);
                        self.contrib = arr(&cal["weeks"])
                            .map(|w| {
                                let mut d = [0u32; 7];
                                for day in arr(&w["contributionDays"]) {
                                    let i = day["weekday"].as_u64().unwrap_or(0).min(6) as usize;
                                    d[i] = day["contributionCount"].as_u64().unwrap_or(0) as u32;
                                }
                                // Начало недели — воскресенье: firstDay минус его день недели.
                                let first = parse_iso(&format!("{}T00:00:00Z", s(&w["firstDay"]))).unwrap_or(0);
                                let wd = arr(&w["contributionDays"]).next().and_then(|d| d["weekday"].as_i64()).unwrap_or(0);
                                (first - wd * 86400, d)
                            })
                            .collect();
                    }
                    self.me = Some(p);
                    self.me_at = now;
                }
                Ok(None) => {}
                Err(e) => {
                    err.get_or_insert(e);
                }
            }
        }
        if self.my_at == 0 || now - self.my_at > 600 {
            match self.json("https://api.github.com/user/repos?affiliation=owner&sort=pushed&per_page=12") {
                Ok(Some(v)) => {
                    let mut list: Vec<MyRepo> = arr(&v)
                        .map(|r| MyRepo {
                            name: s(&r["name"]),
                            full: s(&r["full_name"]),
                            private: r["private"].as_bool().unwrap_or(false),
                            fork: r["fork"].as_bool().unwrap_or(false),
                            lang: s(&r["language"]),
                            stars: r["stargazers_count"].as_u64().unwrap_or(0),
                            pushed: iso(&r["pushed_at"]),
                            url: s(&r["html_url"]),
                            ci: None,
                        })
                        .collect();
                    // Статус последнего прогона у первых шести.
                    for r in list.iter_mut().take(6) {
                        if let Ok(Some(v)) = self.json(&format!("https://api.github.com/repos/{}/actions/runs?per_page=1", r.full)) {
                            r.ci = arr(&v["workflow_runs"]).next().map(state_of);
                        }
                    }
                    self.my_repos = list;
                    self.my_at = now;
                }
                Ok(None) => {}
                Err(e) => {
                    err.get_or_insert(e);
                }
            }
        }
    }

    fn cycle(&mut self) -> bool {
        self.cfg = self.sh.cfg.lock().unwrap().clone();
        // Вкладка CI/CD выключена — GitHub не трогаем вовсе: ни токена, ни запросов.
        if !self.cfg.github() {
            return false;
        }
        if self.http.is_none() {
            self.http = Http::new();
        }
        let now = now();
        let mut err: Option<String> = None;
        let note = |e: String, err: &mut Option<String>| {
            err.get_or_insert(e);
        };

        // Организации, к которым есть доступ.
        if self.orgs_at == 0 || now - self.orgs_at > 3600 {
            match self.json("https://api.github.com/user/orgs?per_page=100") {
                Ok(Some(v)) => {
                    self.orgs = arr(&v).map(|o| (s(&o["login"]), s(&o["avatar_url"]))).collect();
                    self.orgs_at = now;
                }
                Ok(None) => {}
                Err(e) => note(e, &mut err),
            }
        }
        self.personal(now, &mut err);
        let me_login = self.me.as_ref().map(|p| p.login.clone()).unwrap_or_default();
        let mut org = self.cfg.org.clone();
        if org.is_empty() {
            // Нет организаций — показываем свои репозитории.
            if let Some(o) = self.orgs.first().map(|(o, _)| o.clone()).or_else(|| (!me_login.is_empty()).then(|| me_login.clone())) {
                org = o;
                let mut c = self.sh.cfg.lock().unwrap();
                c.org = org.clone();
                conf::save(&c);
            }
        }
        if org.is_empty() {
            self.publish(org, Vec::new(), err.or(Some("Нет организаций GitHub".into())), 0);
            return false;
        }

        // Список репозиториев организации, свежие сверху.
        if org != self.repos_org || now - self.repos_at > 600 {
            if org != self.repos_org {
                self.runs.clear();
                self.commits.clear();
                self.weeks.clear();
                self.states.clear();
                self.seen.clear();
                self.stats_for.clear();
                self.first = true;
            }
            // Свой аккаунт вместо организации: /user/repos видит и приватные репозитории.
            let mut res = if !me_login.is_empty() && org.eq_ignore_ascii_case(&me_login) {
                self.json("https://api.github.com/user/repos?affiliation=owner&sort=pushed&per_page=100")
            } else {
                self.json(&format!("https://api.github.com/orgs/{org}/repos?sort=pushed&per_page=100"))
            };
            if matches!(res, Err(ref e) if e.contains("не найдено")) {
                res = self.json(&format!("https://api.github.com/users/{org}/repos?sort=pushed&per_page=100"));
            }
            match res {
                Ok(Some(v)) => {
                    let mut list: Vec<(String, i64)> = arr(&v).filter(|r| !r["archived"].as_bool().unwrap_or(false)).map(|r| (s(&r["name"]), iso(&r["pushed_at"]))).collect();
                    list.sort_by_key(|(_, p)| -p);
                    self.repo_list = list;
                    self.repos_org = org.clone();
                    self.repos_at = now;
                }
                Ok(None) => {}
                Err(e) => note(e, &mut err),
            }
        }

        let mut tracked: Vec<String> = if !self.cfg.repos.is_empty() {
            self.cfg.repos.clone()
        } else {
            self.repo_list.iter().filter(|(_, p)| now - p < 30 * 86400).take(4).map(|(n, _)| n.clone()).collect()
        };
        if tracked.is_empty() {
            if let Some((n, _)) = self.repo_list.first() {
                tracked.push(n.clone());
            }
        }

        for repo in &tracked {
            match self.json(&format!("https://api.github.com/repos/{org}/{repo}/actions/runs?per_page=8")) {
                Ok(Some(v)) => {
                    self.runs.insert(repo.clone(), parse_runs(&v, repo));
                }
                Ok(None) => {}
                Err(e) => note(e, &mut err),
            }
            match self.json(&format!("https://api.github.com/repos/{org}/{repo}/commits?per_page=8")) {
                Ok(Some(v)) => {
                    self.commits.insert(repo.clone(), parse_commits(&v, repo));
                }
                Ok(None) => {}
                Err(e) => note(e, &mut err),
            }
        }

        // Активность за год: GitHub считает её не сразу (202) — тогда пробуем ещё.
        if self.stats_tries > 0 || now - self.stats_at > 1800 || self.stats_for != tracked {
            let mut pending = false;
            for repo in &tracked {
                match self.json(&format!("https://api.github.com/repos/{org}/{repo}/stats/commit_activity")) {
                    Ok(Some(v)) => {
                        let weeks = arr(&v)
                            .map(|w| {
                                let mut d = [0u32; 7];
                                for (i, x) in arr(&w["days"]).take(7).enumerate() {
                                    d[i] = x.as_u64().unwrap_or(0) as u32;
                                }
                                (w["week"].as_i64().unwrap_or(0), d)
                            })
                            .collect();
                        self.weeks.insert(repo.clone(), weeks);
                    }
                    Ok(None) => pending = true,
                    Err(_) => {}
                }
            }
            self.stats_for = tracked.clone();
            self.stats_at = now;
            self.stats_tries = if pending && self.stats_tries < 10 { self.stats_tries + 1 } else { 0 };
        }

        let mut runs: Vec<Run> = tracked.iter().flat_map(|r| self.runs.get(r).cloned().unwrap_or_default()).collect();
        runs.sort_by_key(|r| -r.created);
        runs.truncate(8);
        let mut commits: Vec<Commit> = tracked.iter().flat_map(|r| self.commits.get(r).cloned().unwrap_or_default()).collect();
        commits.sort_by_key(|c| -c.date);
        commits.truncate(8);

        // События: новый коммит, прогон начался или закончился.
        let mut ev = 0;
        if !self.first {
            if let Some(c) = commits.first() {
                if !self.seen.contains(&c.sha) {
                    ev |= EV_COMMIT;
                }
            }
        }
        for c in &commits {
            self.seen.insert(c.sha.clone());
        }
        for r in &runs {
            match self.states.get(&r.id) {
                Some(prev) if prev.active() && !r.state.active() => ev |= EV_RUN_DONE,
                None if !self.first && r.state.active() => ev |= EV_RUN_START,
                _ => {}
            }
            self.states.insert(r.id, r.state);
        }

        let mut weeks: BTreeMap<i64, [u32; 7]> = BTreeMap::new();
        for repo in &tracked {
            for (wk, d) in self.weeks.get(repo).into_iter().flatten() {
                let e = weeks.entry(*wk).or_default();
                for i in 0..7 {
                    e[i] += d[i];
                }
            }
        }
        let weeks: Vec<(i64, [u32; 7])> = weeks.into_iter().collect();

        // Первый круг: прогоны и коммиты на экран сразу, job'ы и аватары догрузятся следом.
        if self.first {
            {
                let mut sn = self.sh.snap.lock().unwrap();
                sn.orgs = self.org_names();
                sn.org_repos = self.repo_list.iter().map(|(n, _)| n.clone()).collect();
                sn.tracked = tracked.clone();
                sn.runs = runs.clone();
                sn.commits = commits.clone();
                sn.weeks = weeks.clone();
            }
            self.publish(org.clone(), Vec::new(), err.clone(), 0);
        }

        let mut want_jobs: Vec<(String, u64, bool)> = runs.iter().filter(|r| r.state.active()).take(3).map(|r| (r.repo.clone(), r.id, true)).collect();
        want_jobs.extend(runs.iter().filter(|r| !r.state.active() && r.state != RunState::Skipped).take(3).map(|r| (r.repo.clone(), r.id, false)));
        for (repo, id, active) in want_jobs {
            if !active && self.jobs_final.contains(&id) {
                continue;
            }
            match self.json(&format!("https://api.github.com/repos/{org}/{repo}/actions/runs/{id}/jobs?per_page=50")) {
                Ok(Some(v)) => {
                    self.jobs.insert(id, parse_jobs(&v));
                    if !active {
                        self.jobs_final.insert(id);
                    }
                }
                Ok(None) => {}
                Err(e) => note(e, &mut err),
            }
        }
        let mut seen_wf = HashSet::new();
        for r in runs.iter() {
            let key = typical_key(r);
            if r.workflow_id == 0 || !seen_wf.insert(key.clone()) || self.typical.get(&key).is_some_and(|(at, _)| now - at < 1800) {
                continue;
            }
            let url = format!("https://api.github.com/repos/{org}/{}/actions/workflows/{}/runs?status=success&per_page=6", r.repo, r.workflow_id);
            if let Ok(Some(v)) = self.json(&url) {
                let mut d: Vec<i64> = parse_runs(&v, &r.repo).iter().map(|x| x.updated - x.started).filter(|d| *d > 0).collect();
                d.sort();
                self.typical.insert(key, (now, d.get(d.len() / 2).copied().unwrap_or(0)));
            }
        }
        let ids: HashSet<u64> = runs.iter().map(|r| r.id).collect();
        self.jobs.retain(|id, _| ids.contains(id));
        self.jobs_final.retain(|id| ids.contains(id));

        // Аватары — с открытого хоста, без токена.
        let me_avatar = self.me.as_ref().map(|p| p.avatar.clone()).unwrap_or_default();
        let org_avatar = self.orgs.iter().find(|(o, _)| o.eq_ignore_ascii_case(&org)).map(|(_, a)| a.clone()).unwrap_or_else(|| if org.eq_ignore_ascii_case(&me_login) { me_avatar.clone() } else { String::new() });
        let have: HashSet<String> = self.sh.snap.lock().unwrap().avatars.keys().cloned().collect();
        let mut need: Vec<String> = commits.iter().map(|c| c.avatar.clone()).chain(Some(org_avatar.clone())).chain(Some(me_avatar.clone())).filter(|u| u.starts_with("https://") && !have.contains(u) && !self.avatar_fail.contains(u)).collect();
        need.dedup();
        let mut got = Vec::new();
        for url in need.into_iter().take(10) {
            let sized = if url.contains('?') { format!("{url}&s=128") } else { format!("{url}?s=128") };
            match self.http.as_ref().map(|h| h.get(&sized, &[])) {
                Some(Ok(r)) if r.status == 200 && !r.body.is_empty() => got.push((url, r.body)),
                _ => {
                    self.avatar_fail.insert(url);
                }
            }
        }

        let active = runs.iter().any(|r| r.state.active());
        {
            let mut sn = self.sh.snap.lock().unwrap();
            sn.org_avatar = org_avatar;
            sn.orgs = self.org_names();
            sn.org_repos = self.repo_list.iter().map(|(n, _)| n.clone()).collect();
            sn.tracked = tracked.clone();
            sn.runs = runs;
            sn.commits = commits;
            sn.weeks = weeks;
            sn.jobs = self.jobs.clone();
            sn.me = self.me.clone();
            sn.my_repos = self.my_repos.clone();
            sn.contrib = self.contrib.clone();
            sn.typical = self.typical.iter().filter(|(_, (_, d))| *d > 0).map(|(k, (_, d))| (k.clone(), *d)).collect();
            if let Some(start) = self.demo {
                demo_run(&mut sn, start);
            }
            for (u, b) in got {
                sn.avatars.insert(u, Arc::new(b));
            }
        }
        self.publish(org, tracked, err, ev);
        self.first = false;
        active
    }

    /// Организации и ваш собственный аккаунт (его можно выбрать вместо организации).
    fn org_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.orgs.iter().map(|(o, _)| o.clone()).collect();
        if let Some(p) = &self.me {
            if !p.login.is_empty() && !v.iter().any(|o| o.eq_ignore_ascii_case(&p.login)) {
                v.push(p.login.clone());
            }
        }
        v
    }

    fn publish(&mut self, org: String, _tracked: Vec<String>, err: Option<String>, ev: usize) {
        {
            let mut sn = self.sh.snap.lock().unwrap();
            sn.org = org;
            sn.loaded = sn.loaded || err.is_none() || !sn.runs.is_empty();
            sn.error = err;
            sn.updated = now();
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP_DATA, WPARAM(ev), LPARAM(0));
        }
    }
}

fn demo_run(sn: &mut Snapshot, start: i64) {
    let Some(base) = sn.runs.iter().find(|r| r.state == RunState::Success).cloned() else { return };
    let run = Run { id: 1, number: base.number + 1, state: RunState::Running, started: start, created: start - 5, updated: now(), ..base };
    let mk = |name: &str, state, done, total, step: &str, started| Job { name: name.into(), state, done, ok: done, total, step: step.into(), failed_step: String::new(), started, completed: if state == RunState::Success { started + 40 } else { 0 } };
    sn.jobs.insert(1, vec![
        mk("Типы и сборка приложений", RunState::Success, 9, 9, "", start),
        mk("Тесты API на чистой базе", RunState::Running, 4, 11, "bun test", start + 45),
        mk("Docker-образы", RunState::Queued, 0, 7, "", 0),
    ]);
    sn.runs.insert(0, run);
}

fn arr(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().map(|a| a.iter()).into_iter().flatten()
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn iso(v: &Value) -> i64 {
    v.as_str().and_then(parse_iso).unwrap_or(0)
}

fn state_of(v: &Value) -> RunState {
    match v["status"].as_str().unwrap_or("") {
        "completed" => match v["conclusion"].as_str().unwrap_or("") {
            "success" | "neutral" => RunState::Success,
            "failure" | "timed_out" | "startup_failure" => RunState::Failure,
            "cancelled" | "stale" => RunState::Cancelled,
            "skipped" => RunState::Skipped,
            "action_required" => RunState::Queued,
            _ => RunState::Unknown,
        },
        "in_progress" => RunState::Running,
        "queued" | "waiting" | "requested" | "pending" => RunState::Queued,
        _ => RunState::Unknown,
    }
}

fn parse_jobs(v: &Value) -> Vec<Job> {
    arr(&v["jobs"])
        .map(|j| {
            let steps: Vec<&Value> = arr(&j["steps"]).collect();
            let done = steps.iter().filter(|st| st["status"] == "completed").count() as u32;
            let ok = steps.iter().filter(|st| st["conclusion"] == "success").count() as u32;
            let step = steps.iter().find(|st| st["status"] == "in_progress").or_else(|| steps.iter().find(|st| st["status"] == "queued")).map(|st| s(&st["name"])).unwrap_or_default();
            let failed_step = steps.iter().find(|st| st["conclusion"] == "failure").map(|st| s(&st["name"])).unwrap_or_default();
            Job {
                name: s(&j["name"]),
                state: state_of(j),
                done,
                ok,
                total: steps.len() as u32,
                step,
                failed_step,
                started: iso(&j["started_at"]),
                completed: iso(&j["completed_at"]),
            }
        })
        .collect()
}

fn parse_runs(v: &Value, repo: &str) -> Vec<Run> {
    arr(&v["workflow_runs"])
        .map(|r| {
            let state = state_of(r);
            let created = iso(&r["created_at"]);
            let started = iso(&r["run_started_at"]);
            let startup = r["conclusion"] == "startup_failure";
            let mut name = s(&r["name"]);
            if name.is_empty() {
                name = if startup { "Ошибка в файле workflow".into() } else { "Workflow".into() };
            }
            // У прогонов по workflow_run заголовок равен имени — берём сообщение коммита.
            let mut title = first_line(&s(&r["display_title"]));
            if title.is_empty() || title == name {
                title = first_line(&s(&r["head_commit"]["message"]));
            }
            Run {
                id: r["id"].as_u64().unwrap_or(0),
                workflow_id: r["workflow_id"].as_u64().unwrap_or(0),
                repo: repo.to_string(),
                workflow: name,
                number: r["run_number"].as_u64().unwrap_or(0),
                branch: s(&r["head_branch"]),
                title,
                state,
                created,
                started: if started > 0 { started } else { created },
                updated: iso(&r["updated_at"]),
                url: s(&r["html_url"]),
                startup,
            }
        })
        .collect()
}

fn parse_commits(v: &Value, repo: &str) -> Vec<Commit> {
    arr(v)
        .map(|c| {
            let login = s(&c["author"]["login"]);
            Commit {
                sha: s(&c["sha"]),
                repo: repo.to_string(),
                message: first_line(&s(&c["commit"]["message"])),
                author: if login.is_empty() { s(&c["commit"]["author"]["name"]) } else { login },
                avatar: s(&c["author"]["avatar_url"]),
                date: iso(&c["commit"]["committer"]["date"]).max(iso(&c["commit"]["author"]["date"])),
                url: s(&c["html_url"]),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, wf: &str, state: RunState, created: i64, startup: bool) -> Run {
        Run { id, workflow_id: id, repo: "api".into(), workflow: wf.into(), number: id, branch: "main".into(), title: String::new(), state, created, started: created, updated: created, url: String::new(), startup }
    }

    #[test]
    fn old_startup_failure_does_not_turn_red() {
        // Новые сверху: CI прошёл уже после сбоя запуска битого workflow.
        let runs = vec![run(3, "CI", RunState::Success, 300, false), run(2, "Ошибка в файле workflow", RunState::Failure, 200, true)];
        assert_eq!(overall(&runs), RunState::Success);
        assert_eq!(headline(&runs).map(|r| r.id), Some(3));
        // А если после сбоя ничего не запускалось — это свежая проблема, красим.
        let runs = vec![run(2, "Ошибка в файле workflow", RunState::Failure, 300, true), run(1, "CI", RunState::Success, 200, false)];
        assert_eq!(overall(&runs), RunState::Failure);
    }
}
