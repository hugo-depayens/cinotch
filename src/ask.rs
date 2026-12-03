//! «Спросить Claude»: вопрос уходит терминальному Claude Code (`claude -p`), ответ печатается по мере генерации.
//! Процесс «тёплый»: первый вопрос ~3 с, следующие без нового запуска и с памятью разговора;
//! через 10 минут тишины процесс закрывается и не держит память.
use crate::sys::{self, Claude, Window};
use crate::util::now;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_ASK: u32 = 0x8000 + 4;
const IDLE: Duration = Duration::from_secs(600);

/// Вопрос и ответ.
#[derive(Clone, Debug, Default)]
pub struct Turn {
    pub q: String,
    pub a: String,
    pub err: Option<String>,
    pub took: Option<f32>,
}

/// Чат в списке: заголовок — первый вопрос.
#[derive(Clone, Debug)]
pub struct ChatMeta {
    pub id: u64,
    pub title: String,
    pub at: i64,
    pub n: usize,
}

#[derive(Default)]
pub struct Ask {
    pub input: crate::edit::LineEdit,
    pub turns: Vec<Turn>,
    pub running: bool,
    pub started: Option<Instant>,
    /// Прокрутка разговора (DIP) и «держаться низа», пока текст дописывается.
    pub scroll: f32,
    pub follow: bool,
    /// Разговор Claude Code: после перезапуска процесса продолжаем его через `--resume`.
    pub session: Option<String>,
    /// Текущий чат (0 — новый, ещё не сохранён) и список прошлых.
    pub chat: u64,
    pub chats: Vec<ChatMeta>,
    /// Анимации: когда отправили вопрос и когда скопировали ответ.
    pub sent_at: Option<Instant>,
    pub copied: Option<Instant>,
    /// Открыт список чатов.
    pub list: bool,
}

impl Ask {
    /// Текущий (последний) ход разговора.
    pub fn cur(&mut self) -> &mut Turn {
        if self.turns.is_empty() {
            self.turns.push(Turn::default());
        }
        self.turns.last_mut().unwrap()
    }

    /// Последний ответ (для «Копировать»).
    pub fn last_answer(&self) -> String {
        self.turns.iter().rev().find(|t| !t.a.is_empty()).map(|t| crate::md::for_copy(&t.a)).unwrap_or_default()
    }

    /// Весь разговор одним Markdown: вопросы — строками-пузырями `⟦q|…⟧`, ответы как есть.
    pub fn doc(&self) -> String {
        let mut out = String::new();
        for t in &self.turns {
            let q: String = t.q.chars().map(|c| if c == '\n' { ' ' } else { c }).filter(|c| *c != crate::md::TOOL_CLOSE).collect();
            out.push_str(&format!("{}q|{}{}\n\n", crate::md::TOOL_OPEN, q, crate::md::TOOL_CLOSE));
            if !t.a.is_empty() {
                out.push_str(&t.a);
                out.push_str("\n\n");
            }
            if let Some(e) = &t.err {
                out.push_str(&format!("{}err|{}{}\n\n", crate::md::TOOL_OPEN, crate::util::first_line(e), crate::md::TOOL_CLOSE));
            }
        }
        out
    }
}

fn chats_path() -> std::path::PathBuf {
    crate::conf::dir().join("chats.json")
}

fn load_all() -> Vec<Value> {
    std::fs::read(chats_path()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["chats"].as_array().cloned()).unwrap_or_default()
}

fn meta_of(c: &Value) -> Option<ChatMeta> {
    Some(ChatMeta {
        id: c["id"].as_u64()?,
        title: c["title"].as_str().unwrap_or("").to_string(),
        at: c["at"].as_i64().unwrap_or(0),
        n: c["turns"].as_array().map(|a| a.len()).unwrap_or(0),
    })
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    last: Instant,
    model: String,
}

pub struct AskShared {
    pub st: Mutex<Ask>,
    proc_: Mutex<Option<Proc>>,
    hwnd: isize,
}

pub fn new(hwnd: isize) -> Arc<AskShared> {
    let chats = load_all().iter().filter_map(meta_of).collect();
    let input = crate::edit::LineEdit { multiline: true, ..Default::default() };
    Arc::new(AskShared { st: Mutex::new(Ask { follow: true, chats, input, ..Default::default() }), proc_: Mutex::new(None), hwnd })
}

/// Рабочий стол, документы и загрузки (с учётом OneDrive — по настоящим путям Windows).
fn places() -> Vec<(&'static str, std::path::PathBuf)> {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads};
    [("Рабочий стол", &FOLDERID_Desktop), ("Документы", &FOLDERID_Documents), ("Загрузки", &FOLDERID_Downloads)]
        .into_iter()
        .filter_map(|(n, id)| crate::install::known(id).filter(|p| p.is_dir()).map(|p| (n, p)))
        .collect()
}

/// Плашка действия Claude одной строкой: «Папка: ~\Desktop\Проект».
fn tool_line(name: &str, input: &Value) -> String {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let short = |p: &str| -> String {
        let p = p.replace('/', "\\");
        if !home.is_empty() && p.to_lowercase().starts_with(&home.to_lowercase()) {
            format!("~{}", &p[home.len()..])
        } else {
            p
        }
    };
    let path = input["file_path"].as_str().or(input["path"].as_str()).unwrap_or("");
    match name {
        "Write" => format!("Файл: {}", short(path)),
        "Edit" | "MultiEdit" => format!("Правка: {}", short(path)),
        "Read" => format!("Прочитал: {}", short(path)),
        "Glob" | "Grep" => format!("Поиск: {}", input["pattern"].as_str().unwrap_or("")),
        "Bash" => {
            let c = input["command"].as_str().unwrap_or("").trim();
            match c.strip_prefix("mkdir -p ").or(c.strip_prefix("mkdir ")) {
                Some(dir) => format!("Папка: {}", short(dir.trim().trim_matches(|ch| ch == '"' || ch == '\''))),
                None => format!("Команда: {}", crate::util::first_line(c)),
            }
        }
        "WebSearch" | "WebFetch" => format!("Интернет: {}", input["query"].as_str().or(input["url"].as_str()).unwrap_or("")),
        "TodoWrite" => "План шагов".into(),
        other => other.to_string(),
    }
}

/// Добавить плашку действия в ответ отдельной строкой.
fn push_tool(answer: &mut String, ok: bool, text: &str) {
    if !answer.is_empty() && !answer.ends_with('\n') {
        answer.push('\n');
    }
    let text: String = text.chars().filter(|c| *c != crate::md::TOOL_CLOSE && *c != '\n').take(160).collect();
    answer.push_str(&format!("{}{}|{}{}\n", crate::md::TOOL_OPEN, if ok { "ok" } else { "err" }, text, crate::md::TOOL_CLOSE));
}

fn notify(hwnd: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_ASK, WPARAM(0), LPARAM(0));
    }
}

impl AskShared {
    /// Отправить вопрос: в живой процесс, а если его нет — запустить.
    pub fn send(self: &Arc<Self>, text: String, model: &str) {
        {
            let mut s = self.st.lock().unwrap();
            if s.running || text.trim().is_empty() {
                return;
            }
            s.turns.push(Turn { q: text.trim().to_string(), ..Default::default() });
            s.running = true;
            s.started = Some(Instant::now());
            s.sent_at = s.started;
            s.follow = true;
            s.list = false;
            s.input.clear();
            if s.chat == 0 {
                s.chat = (crate::util::now() as u64) * 1000 + (std::process::id() as u64 % 1000);
            }
        }
        notify(self.hwnd);
        let line = json!({ "type": "user", "message": { "role": "user", "content": text.trim() } }).to_string() + "\n";
        let mut guard = self.proc_.lock().unwrap();
        // Другая модель — перезапуск процесса с продолжением того же разговора.
        let alive = guard.as_mut().is_some_and(|p| p.model == model && matches!(p.child.try_wait(), Ok(None)));
        if !alive {
            if let Some(mut p) = guard.take() {
                let _ = p.child.kill();
            }
            let resume = self.st.lock().unwrap().session.clone();
            match self.spawn(model, resume) {
                Ok(p) => *guard = Some(p),
                Err(e) => {
                    drop(guard);
                    self.fail(e);
                    return;
                }
            }
        }
        if let Some(p) = guard.as_mut() {
            p.last = Instant::now();
            if p.stdin.write_all(line.as_bytes()).and_then(|_| p.stdin.flush()).is_err() {
                *guard = None;
                drop(guard);
                self.fail("Claude Code закрылся — спросите ещё раз".into());
            }
        }
    }

    fn spawn(self: &Arc<Self>, model: &str, resume: Option<String>) -> Result<Proc, String> {
        let dir = crate::conf::dir().join("ask");
        let _ = std::fs::create_dir_all(&dir);
        let mut cmd = sys::claude_command(&dir);
        // Доступ: читать и создавать файлы и папки на рабочем столе, в документах и загрузках.
        // Правки файлов принимаются сами (acceptEdits), из команд разрешён только mkdir — удалять и запускать нечего.
        let places = places();
        let mut prompt = String::from(
            "Ты отвечаешь в маленькой панели CiNotch под камерой ноутбука с Windows. Отвечай коротко и по делу, на языке вопроса. \
             Можно Markdown: **жирный**, `код`, списки, блоки кода. ",
        );
        if !places.is_empty() {
            prompt.push_str("Тебе открыты папки: ");
            prompt.push_str(&places.iter().map(|(n, p)| format!("{n} — {}", p.display())).collect::<Vec<_>>().join("; "));
            prompt.push_str(
                ". В них можно создавать папки (mkdir -p) и файлы (Write) и править файлы. Ничего не удаляй и не запускай. \
                 Когда просят «на рабочем столе» — это первая папка. После действия коротко скажи, что сделал, с полным путём.",
            );
            cmd.arg("--add-dir");
            for (_, p) in &places {
                cmd.arg(p);
            }
            cmd.args(["--permission-mode", "acceptEdits", "--allowedTools", "Bash(mkdir:*)", "Bash(mkdir -p:*)"]);
        }
        cmd.args(["--append-system-prompt", &prompt]);
        cmd.args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            // Без MCP-серверов и навыков — заметно быстрее старт.
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--model",
            model,
        ]);
        if let Some(id) = &resume {
            cmd.args(["--resume", id]);
        }
        cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("не запустился claude: {e}"))?;
        let stdin = child.stdin.take().ok_or("нет stdin")?;
        let stdout = child.stdout.take().ok_or("нет stdout")?;
        let mut stderr = child.stderr.take();
        let me = self.clone();
        std::thread::spawn(move || {
            me.read(stdout);
            // Поток закончился — процесс вышел; если шёл ответ, покажем, почему.
            let mut err = String::new();
            if let Some(e) = stderr.as_mut() {
                let _ = e.take(4000).read_to_string(&mut err);
            }
            let running = me.st.lock().unwrap().running;
            if running {
                let msg = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Claude Code завершился без ответа").trim().to_string();
                me.fail(msg);
            }
        });
        Ok(Proc { child, stdin, last: Instant::now(), model: model.to_string() })
    }

    fn read(&self, stdout: impl std::io::Read) {
        let mut last_post = Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now);
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let mut post = false;
            match v["type"].as_str().unwrap_or("") {
                "stream_event" => {
                    let ev = &v["event"];
                    // Новый текстовый кусок после действия — с новой строки.
                    if ev["type"] == "content_block_start" && ev["content_block"]["type"] == "text" {
                        let mut s = self.st.lock().unwrap();
                        let a = &mut s.cur().a;
                        if !a.is_empty() && !a.ends_with("\n\n") {
                            let nl = if a.ends_with('\n') { "\n" } else { "\n\n" };
                            a.push_str(nl);
                        }
                    }
                    if ev["type"] == "content_block_delta" {
                        if let Some(t) = ev["delta"]["text"].as_str() {
                            self.st.lock().unwrap().cur().a.push_str(t);
                            post = last_post.elapsed() >= Duration::from_millis(40);
                        }
                    }
                }
                "assistant" => {
                    // Если частичных кусков не было — берём целое сообщение.
                    let full: String = v["message"]["content"].as_array().map(|a| a.iter().filter_map(|c| c["text"].as_str()).collect()).unwrap_or_default();
                    let mut s = self.st.lock().unwrap();
                    if s.cur().a.is_empty() && !full.is_empty() {
                        s.cur().a = full;
                        post = true;
                    }
                    // Действия Claude (папка, файл, поиск) — плашками в ответе.
                    for c in v["message"]["content"].as_array().into_iter().flatten() {
                        if c["type"] == "tool_use" {
                            let line = tool_line(c["name"].as_str().unwrap_or(""), &c["input"]);
                            push_tool(&mut s.cur().a, true, &line);
                            post = true;
                        }
                    }
                }
                "user" => {
                    // Отказ или ошибка действия — красной плашкой.
                    for c in v["message"]["content"].as_array().into_iter().flatten() {
                        if c["type"] == "tool_result" && c["is_error"].as_bool().unwrap_or(false) {
                            let text = match &c["content"] {
                                Value::String(t) => t.clone(),
                                Value::Array(a) => a.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join(" "),
                                _ => String::new(),
                            };
                            let short = crate::util::first_line(&text);
                            let mut s = self.st.lock().unwrap();
                            push_tool(&mut s.cur().a, false, if short.is_empty() { "не вышло" } else { &short });
                            post = true;
                        }
                    }
                }
                "rate_limit_event" => limits(&v["rate_limit_info"]),
                "result" => {
                    let mut s = self.st.lock().unwrap();
                    if let Some(id) = v["session_id"].as_str() {
                        s.session = Some(id.to_string());
                    }
                    if s.cur().a.is_empty() {
                        s.cur().a = v["result"].as_str().unwrap_or("").to_string();
                    }
                    if v["is_error"].as_bool().unwrap_or(false) {
                        s.cur().err = Some(v["result"].as_str().unwrap_or("ошибка Claude Code").to_string());
                    }
                    s.running = false;
                    let took = s.started.map(|t| t.elapsed().as_secs_f32());
                    s.cur().took = took;
                    save(&mut s);
                    post = true;
                }
                _ => {}
            }
            if post {
                last_post = Instant::now();
                notify(self.hwnd);
            }
        }
        notify(self.hwnd);
    }

    fn fail(&self, e: String) {
        let mut s = self.st.lock().unwrap();
        s.running = false;
        s.cur().err = Some(e);
        let took = s.started.map(|t| t.elapsed().as_secs_f32());
        s.cur().took = took;
        save(&mut s);
        drop(s);
        notify(self.hwnd);
    }

    /// Остановить ответ (процесс закрываем — следующий вопрос начнёт новый разговор).
    pub fn stop(&self) {
        if let Some(mut p) = self.proc_.lock().unwrap().take() {
            let _ = p.child.kill();
        }
        let mut s = self.st.lock().unwrap();
        if s.running {
            s.running = false;
            let took = s.started.map(|t| t.elapsed().as_secs_f32());
            s.cur().took = took;
            save(&mut s);
        }
    }

    /// Новый чат: текущий уже сохранён в списке, контекст начинается заново.
    pub fn reset(&self) {
        self.stop();
        let mut s = self.st.lock().unwrap();
        s.turns.clear();
        s.scroll = 0.0;
        s.follow = true;
        s.session = None;
        s.chat = 0;
        s.list = false;
    }

    /// Открыть прошлый чат: его вопросы и ответы, следующий вопрос продолжит его в Claude Code (`--resume`).
    pub fn open(&self, id: u64) {
        self.stop();
        let all = load_all();
        let Some(c) = all.iter().find(|c| c["id"].as_u64() == Some(id)) else { return };
        let mut s = self.st.lock().unwrap();
        s.turns = c["turns"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| Turn {
                q: t["q"].as_str().unwrap_or("").to_string(),
                a: t["a"].as_str().unwrap_or("").to_string(),
                err: t["err"].as_str().map(String::from),
                took: t["took"].as_f64().map(|x| x as f32),
            })
            .collect();
        s.session = c["session"].as_str().map(String::from);
        s.chat = id;
        s.list = false;
        s.follow = true;
    }

    /// Удалить чат из списка.
    pub fn delete(&self, id: u64) {
        let mut all = load_all();
        all.retain(|c| c["id"].as_u64() != Some(id));
        write_all(&all);
        let mut s = self.st.lock().unwrap();
        s.chats.retain(|c| c.id != id);
        if s.chat == id {
            s.chat = 0;
            s.session = None;
            s.turns.clear();
        }
    }

    /// Раз в секунду из UI: тихий процесс через 10 минут закрываем.
    pub fn idle_check(&self) {
        let mut g = self.proc_.lock().unwrap();
        if let Some(p) = g.as_mut() {
            let running = self.st.lock().unwrap().running;
            if !running && p.last.elapsed() > IDLE {
                let _ = p.child.kill();
                *g = None;
            }
        }
    }

}

fn write_all(all: &[Value]) {
    let _ = std::fs::create_dir_all(crate::conf::dir());
    if let Ok(t) = serde_json::to_string(&json!({ "chats": all })) {
        let _ = std::fs::write(chats_path(), t);
    }
}

/// Сохранить текущий чат (свежие — первыми, не больше 30; длинные ответы обрезаются).
fn save(s: &mut Ask) {
    if s.chat == 0 || s.turns.is_empty() {
        return;
    }
    let title: String = s.turns[0].q.chars().take(60).collect();
    let turns: Vec<Value> = s
        .turns
        .iter()
        .map(|t| json!({ "q": t.q, "a": t.a.chars().take(30_000).collect::<String>(), "err": t.err, "took": t.took }))
        .collect();
    let me = json!({ "id": s.chat, "title": title, "at": now(), "session": s.session, "turns": turns });
    let mut all = load_all();
    all.retain(|c| c["id"].as_u64() != Some(s.chat));
    all.insert(0, me);
    all.truncate(30);
    write_all(&all);
    s.chats = all.iter().filter_map(meta_of).collect();
}

impl Drop for AskShared {
    fn drop(&mut self) {
        if let Some(mut p) = self.proc_.lock().unwrap().take() {
            let _ = p.child.kill();
        }
    }
}

/// Лимиты из потока Claude Code (доля 0..1) — сразу в файл, кольцо обновится само.
fn limits(info: &Value) {
    let w = &info["unifiedWindows"];
    let win = |k: &str| -> Option<Window> {
        let x = &w[k];
        Some(Window { pct: (x["utilization"].as_f64()? * 100.0) as f32, resets_at: x["resetsAt"].as_i64().unwrap_or(0) })
    };
    let c = Claude { five: win("five_hour"), week: win("seven_day"), captured_at: now() };
    if c.five.is_some() || c.week.is_some() {
        sys::save_claude(&c, "ask");
    }
}
