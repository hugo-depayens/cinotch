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

#[derive(Default)]
pub struct Ask {
    /// Строка ввода (символы — чтобы курсор ходил по буквам, а не по байтам).
    pub input: Vec<char>,
    pub caret: usize,
    pub question: String,
    pub answer: String,
    pub running: bool,
    pub error: Option<String>,
    pub started: Option<Instant>,
    pub took: Option<f32>,
    /// Прокрутка ответа (DIP) и «держаться низа», пока текст дописывается.
    pub scroll: f32,
    pub follow: bool,
    pub turns: u32,
    /// Разговор Claude Code: после перезапуска процесса продолжаем его через `--resume`.
    pub session: Option<String>,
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
    Arc::new(AskShared { st: Mutex::new(Ask { follow: true, ..Default::default() }), proc_: Mutex::new(None), hwnd })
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
            s.question = text.trim().to_string();
            s.answer.clear();
            s.error = None;
            s.running = true;
            s.started = Some(Instant::now());
            s.took = None;
            s.scroll = 0.0;
            s.follow = true;
            s.input.clear();
            s.caret = 0;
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
        let mut last_post = Instant::now() - Duration::from_secs(1);
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let mut post = false;
            match v["type"].as_str().unwrap_or("") {
                "stream_event" => {
                    let ev = &v["event"];
                    if ev["type"] == "content_block_delta" {
                        if let Some(t) = ev["delta"]["text"].as_str() {
                            self.st.lock().unwrap().answer.push_str(t);
                            post = last_post.elapsed() >= Duration::from_millis(40);
                        }
                    }
                }
                "assistant" => {
                    // Если частичных кусков не было — берём целое сообщение.
                    let full: String = v["message"]["content"].as_array().map(|a| a.iter().filter_map(|c| c["text"].as_str()).collect()).unwrap_or_default();
                    let mut s = self.st.lock().unwrap();
                    if s.answer.is_empty() && !full.is_empty() {
                        s.answer = full;
                        post = true;
                    }
                }
                "rate_limit_event" => limits(&v["rate_limit_info"]),
                "result" => {
                    let mut s = self.st.lock().unwrap();
                    if let Some(id) = v["session_id"].as_str() {
                        s.session = Some(id.to_string());
                    }
                    if s.answer.is_empty() {
                        s.answer = v["result"].as_str().unwrap_or("").to_string();
                    }
                    if v["is_error"].as_bool().unwrap_or(false) {
                        s.error = Some(v["result"].as_str().unwrap_or("ошибка Claude Code").to_string());
                    }
                    s.running = false;
                    s.took = s.started.map(|t| t.elapsed().as_secs_f32());
                    s.turns += 1;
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
        s.error = Some(e);
        s.took = s.started.map(|t| t.elapsed().as_secs_f32());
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
            s.took = s.started.map(|t| t.elapsed().as_secs_f32());
        }
    }

    /// Новый разговор: забыть контекст.
    pub fn reset(&self) {
        self.stop();
        let mut s = self.st.lock().unwrap();
        s.question.clear();
        s.answer.clear();
        s.error = None;
        s.turns = 0;
        s.scroll = 0.0;
        s.session = None;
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
