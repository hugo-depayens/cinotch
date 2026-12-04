//! Терминал в чёлке: команда — в PowerShell, папка запоминается между командами,
//! вывод построчно, подсказки из истории, программ в PATH, подкоманд и файлов.
use crate::edit::LineEdit;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_TERM: u32 = 0x8000 + 15;
const KEEP: usize = 2000;
/// Метка в выводе, после которой идёт папка и код возврата (её не показываем).
const MARK: char = '\u{1}';

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Out,
    Err,
    /// Введённая команда.
    Cmd,
    /// Пояснение чёлки (код возврата, «остановлено»).
    Info,
}

#[derive(Default)]
pub struct TermState {
    pub input: LineEdit,
    pub lines: Vec<(String, Kind)>,
    pub cwd: PathBuf,
    pub running: Option<u32>,
    pub started: Option<Instant>,
    pub history: Vec<String>,
    /// Листаем историю стрелками: номер с конца и что было набрано до этого.
    pub hist_pos: Option<(usize, String)>,
    /// Прокрутка: строк от низа (0 — следим за выводом).
    pub scroll: usize,
    /// Программы из PATH (для подсказок); заполняется в фоне.
    pub exes: Arc<Mutex<Vec<String>>>,
}

pub struct Term {
    pub st: Arc<Mutex<TermState>>,
    hwnd: isize,
    child: Arc<Mutex<Option<Child>>>,
}

fn history_path() -> PathBuf {
    crate::conf::dir().join("term-history.txt")
}

impl Term {
    pub fn new(hwnd: isize) -> Term {
        let cwd = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\"));
        let history = if cfg!(test) { Vec::new() } else { std::fs::read_to_string(history_path()).map(|s| s.lines().map(String::from).filter(|l| !l.trim().is_empty()).collect()).unwrap_or_default() };
        let st = TermState { cwd, history, ..Default::default() };
        let exes = st.exes.clone();
        std::thread::spawn(move || {
            *exes.lock().unwrap() = path_exes();
        });
        Term { st: Arc::new(Mutex::new(st)), hwnd, child: Arc::new(Mutex::new(None)) }
    }

    fn poke(hwnd: isize) {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_TERM, WPARAM(0), LPARAM(0));
        }
    }

    pub fn clear(&self) {
        let mut s = self.st.lock().unwrap();
        s.lines.clear();
        s.scroll = 0;
    }

    /// Остановить команду вместе с её дочерними процессами.
    pub fn stop(&self) {
        let pid = self.st.lock().unwrap().running;
        if let Some(pid) = pid {
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).creation_flags(0x0800_0000).stdout(Stdio::null()).stderr(Stdio::null()).status();
            push(&self.st, "остановлено".into(), Kind::Info);
        }
    }

    /// Выполнить строку. `cd` без других команд меняет папку сразу, без запуска оболочки.
    pub fn run(&self, line: String) {
        let line = line.trim().to_string();
        let mut s = self.st.lock().unwrap();
        s.hist_pos = None;
        s.scroll = 0;
        if line.is_empty() || s.running.is_some() {
            return;
        }
        s.history.retain(|h| *h != line);
        s.history.push(line.clone());
        let keep = s.history.len().saturating_sub(300);
        s.history.drain(..keep);
        if !cfg!(test) {
            let _ = std::fs::write(history_path(), s.history.join("\n"));
        }
        s.lines.push((line.clone(), Kind::Cmd));
        let low = line.to_lowercase();
        if low == "cls" || low == "clear" {
            s.lines.clear();
            return;
        }
        if let Some(arg) = cd_arg(&line) {
            match resolve_dir(&s.cwd, &arg) {
                Some(p) => s.cwd = p,
                None => s.lines.push((format!("нет такой папки: {arg}"), Kind::Err)),
            }
            return;
        }
        let cwd = s.cwd.clone();
        drop(s);
        let script = format!(
            "$ProgressPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Text.Encoding]::UTF8; \
             Set-Location -LiteralPath '{}'; try {{ & {{ {} }} | Out-String -Stream -Width 180 }} finally {{ [Console]::Out.WriteLine([char]1 + 'CWD ' + (Get-Location).ProviderPath); [Console]::Out.WriteLine([char]1 + 'RC ' + $LASTEXITCODE) }}",
            cwd.display().to_string().replace('\'', "''"),
            line
        );
        let child = Command::new(shell())
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encode(&script)])
            .current_dir(&cwd)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                push(&self.st, format!("не запустилось: {e}"), Kind::Err);
                return;
            }
        };
        {
            let mut s = self.st.lock().unwrap();
            s.running = Some(child.id());
            s.started = Some(Instant::now());
        }
        let out = child.stdout.take();
        let err = child.stderr.take();
        *self.child.lock().unwrap() = Some(child);
        let hwnd = self.hwnd;
        let st = self.st.clone();
        let e_thread = err.map(|e| {
            let st = st.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(e).lines().map_while(Result::ok) {
                    push(&st, clean(&l), Kind::Err);
                    Term::poke(hwnd);
                }
            })
        });
        let child = self.child.clone();
        std::thread::spawn(move || {
            let mut rc: Option<i32> = None;
            if let Some(o) = out {
                for l in BufReader::new(o).lines().map_while(Result::ok) {
                    if let Some(rest) = l.strip_prefix(MARK) {
                        if let Some(p) = rest.strip_prefix("CWD ") {
                            let p = PathBuf::from(p.trim());
                            if p.is_dir() {
                                st.lock().unwrap().cwd = p;
                            }
                        } else if let Some(c) = rest.strip_prefix("RC ") {
                            rc = c.trim().parse().ok();
                        }
                        continue;
                    }
                    push(&st, clean(&l), Kind::Out);
                    Term::poke(hwnd);
                }
            }
            if let Some(t) = e_thread {
                let _ = t.join();
            }
            let status = child.lock().unwrap().take().and_then(|mut c| c.wait().ok());
            let took = st.lock().unwrap().started.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
            let code = rc.filter(|c| *c != 0).or_else(|| status.and_then(|s| s.code()).filter(|c| *c != 0));
            if let Some(c) = code {
                push(&st, format!("код {c}"), Kind::Info);
            } else if took >= 3.0 {
                push(&st, format!("готово за {}", crate::util::dec1(took as f64)), Kind::Info);
            }
            {
                let mut s = st.lock().unwrap();
                s.running = None;
                s.started = None;
            }
            Term::poke(hwnd);
        });
    }

    /// ↑/↓: история. Возвращает, что теперь в поле.
    pub fn history_step(&self, up: bool) {
        let mut s = self.st.lock().unwrap();
        let n = s.history.len();
        if n == 0 {
            return;
        }
        let typed = s.input.text();
        let next = match (s.hist_pos.clone(), up) {
            (None, true) => Some((1, typed)),
            (None, false) => None,
            (Some((k, t)), true) => Some(((k + 1).min(n), t)),
            (Some((1, t)), false) => {
                s.hist_pos = None;
                s.input.set(&t);
                return;
            }
            (Some((k, t)), false) => Some((k - 1, t)),
        };
        if let Some((k, t)) = next {
            let line = s.history[n - k].clone();
            s.input.set(&line);
            s.hist_pos = Some((k, t));
        }
    }
}

fn push(st: &Arc<Mutex<TermState>>, line: String, kind: Kind) {
    let mut s = st.lock().unwrap();
    s.lines.push((line, kind));
    if s.lines.len() > KEEP {
        let d = s.lines.len() - KEEP;
        s.lines.drain(..d);
    }
    if s.scroll > 0 {
        s.scroll += 1;
    }
}

/// pwsh (PowerShell 7), если есть, иначе встроенный PowerShell.
fn shell() -> &'static str {
    static SHELL: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    SHELL.get_or_init(|| if which("pwsh.exe").is_some() { "pwsh" } else { "powershell" })
}

pub fn shell_name() -> &'static str {
    if shell() == "pwsh" {
        "PowerShell 7"
    } else {
        "PowerShell"
    }
}

fn which(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|f| f.is_file()))
}

/// UTF-16LE → base64 для -EncodedCommand (так не нужно экранировать кавычки).
fn encode(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for ch in bytes.chunks(3) {
        let b = [ch[0], *ch.get(1).unwrap_or(&0), *ch.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if ch.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if ch.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Убрать цвета ANSI и табы.
fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.peek() == Some(&'[') {
                it.next();
                for d in it.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\t' {
            out.push_str("    ");
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

/// «cd папка», «cd ..», «Set-Location x» — без других команд в строке.
fn cd_arg(line: &str) -> Option<String> {
    if line.contains(';') || line.contains('|') || line.contains('&') {
        return None;
    }
    let mut it = line.splitn(2, char::is_whitespace);
    let cmd = it.next()?.to_lowercase();
    if !["cd", "chdir", "sl", "set-location"].contains(&cmd.as_str()) {
        return None;
    }
    let arg = it.next().unwrap_or("").trim().trim_matches(['"', '\'']).to_string();
    Some(if arg.is_empty() { "~".into() } else { arg })
}

fn resolve_dir(cwd: &Path, arg: &str) -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let p = if arg == "~" {
        home
    } else if let Some(rest) = arg.strip_prefix("~\\").or_else(|| arg.strip_prefix("~/")) {
        home.join(rest)
    } else if arg == "-" {
        return None;
    } else {
        cwd.join(arg)
    };
    let p = std::fs::canonicalize(&p).ok()?;
    // canonicalize даёт «\\?\C:\…» — для показа и запуска убираем приставку.
    let s = p.display().to_string();
    let p = PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s));
    p.is_dir().then_some(p)
}

/// Программы из PATH (без расширения, маленькими буквами).
fn path_exes() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(p) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&p) {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_lowercase();
                for ext in [".exe", ".cmd", ".bat", ".ps1"] {
                    if let Some(base) = name.strip_suffix(ext) {
                        out.push(base.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Частые команды PowerShell и подкоманды с короткими пояснениями.
const BUILTIN: [(&str, &str); 24] = [
    ("ls", "список файлов"),
    ("cd", "перейти в папку"),
    ("cd ..", "на папку выше"),
    ("mkdir", "создать папку"),
    ("cat", "показать файл"),
    ("cls", "очистить экран"),
    ("ipconfig", "адреса сети"),
    ("ping", "проверить связь"),
    ("tracert", "путь до адреса"),
    ("nslookup", "узнать IP по имени"),
    ("Get-Process", "запущенные программы"),
    ("Stop-Process -Name", "закрыть программу"),
    ("Get-Service", "службы Windows"),
    ("Test-NetConnection", "проверить порт"),
    ("Get-ChildItem -Recurse -Filter", "найти файлы"),
    ("Get-Content -Tail 50 -Wait", "следить за логом"),
    ("Copy-Item", "копировать"),
    ("Move-Item", "переместить"),
    ("Remove-Item", "удалить"),
    ("explorer .", "открыть папку в проводнике"),
    ("code .", "открыть папку в VS Code"),
    ("winget upgrade --all", "обновить все программы"),
    ("systeminfo", "сведения о системе"),
    ("whoami", "кто я в системе"),
];

const SUBS: [(&str, &[(&str, &str)]); 7] = [
    (
        "git",
        &[
            ("status", "что изменено"),
            ("add .", "добавить всё"),
            ("commit -m \"\"", "сохранить изменения"),
            ("push", "отправить на сервер"),
            ("pull", "забрать с сервера"),
            ("log --oneline -15", "последние коммиты"),
            ("diff", "что поменялось"),
            ("switch", "перейти на ветку"),
            ("checkout -b", "новая ветка"),
            ("stash", "убрать изменения в сторону"),
            ("clone", "скачать репозиторий"),
            ("branch", "ветки"),
        ],
    ),
    ("npm", &[("install", "поставить зависимости"), ("run", "запустить скрипт"), ("start", "запустить"), ("test", "тесты"), ("run dev", "сервер разработки"), ("run build", "собрать")]),
    ("cargo", &[("build", "собрать"), ("run", "собрать и запустить"), ("test", "тесты"), ("check", "проверить"), ("clippy", "советы по коду"), ("build --release", "сборка для выпуска")]),
    ("docker", &[("ps", "что запущено"), ("compose up -d", "поднять проект"), ("compose down", "остановить проект"), ("logs -f", "логи контейнера"), ("images", "образы"), ("exec -it", "войти в контейнер")]),
    ("winget", &[("search", "найти программу"), ("install", "поставить"), ("upgrade --all", "обновить всё"), ("list", "что установлено"), ("uninstall", "удалить")]),
    ("python", &[("-m venv .venv", "виртуальное окружение"), ("-m pip install -r requirements.txt", "зависимости"), ("-m http.server", "раздать папку по сети")]),
    ("ssh", &[("-L 8080:localhost:80", "проброс порта")]),
];

/// Подсказка: что дописать серым (полная строка) и варианты для щелчка (строка, пояснение).
pub fn suggest(input: &str, cwd: &Path, history: &[String], exes: &[String]) -> (Option<String>, Vec<(String, String)>) {
    let mut chips: Vec<(String, String)> = Vec::new();
    let add = |chips: &mut Vec<(String, String)>, s: String, d: &str| {
        if chips.len() < 6 && !chips.iter().any(|c| c.0 == s) && s != input {
            chips.push((s, d.to_string()));
        }
    };
    let low = input.to_lowercase();
    // 1. История — самое свежее, что начинается так же.
    let mut ghost = None;
    if !input.trim().is_empty() {
        for h in history.iter().rev() {
            if h.to_lowercase().starts_with(&low) && h.len() > input.len() {
                if ghost.is_none() {
                    ghost = Some(h.clone());
                }
                add(&mut chips, h.clone(), "из истории");
            }
        }
    }
    let words: Vec<&str> = input.split(' ').collect();
    let last = *words.last().unwrap_or(&"");
    let head = &input[..input.len() - last.len()];
    if words.len() <= 1 {
        if input.is_empty() {
            for (c, d) in BUILTIN.iter().take(6) {
                add(&mut chips, c.to_string(), d);
            }
            return (None, chips);
        }
        for (c, d) in BUILTIN.iter() {
            if c.to_lowercase().starts_with(&low) {
                add(&mut chips, c.to_string(), d);
            }
        }
        for e in exes.iter().filter(|e| e.starts_with(&low)).take(8) {
            add(&mut chips, e.clone(), "программа");
        }
    } else {
        let cmd = words[0].to_lowercase();
        let cmd = cmd.trim_end_matches(".exe");
        // npm run — скрипты из package.json этой папки.
        if cmd == "npm" && words.len() >= 3 && words[1] == "run" {
            for s in npm_scripts(cwd).into_iter().filter(|s| s.starts_with(last)) {
                add(&mut chips, format!("{head}{s}"), "скрипт package.json");
            }
        }
        if let Some((_, subs)) = SUBS.iter().find(|(c, _)| *c == cmd) {
            let rest = input[words[0].len()..].trim_start().to_lowercase();
            for (s, d) in subs.iter() {
                if s.starts_with(&rest) {
                    add(&mut chips, format!("{} {s}", words[0]), d);
                }
            }
        }
        // Файлы и папки.
        for f in files(cwd, last) {
            add(&mut chips, format!("{head}{f}"), "файл");
        }
    }
    if ghost.is_none() {
        ghost = chips.iter().map(|c| c.0.clone()).find(|c| c.to_lowercase().starts_with(&low) && c.len() > input.len());
    }
    (ghost, chips)
}

fn npm_scripts(cwd: &Path) -> Vec<String> {
    let Ok(t) = std::fs::read_to_string(cwd.join("package.json")) else { return Vec::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) else { return Vec::new() };
    v["scripts"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

/// Дописать путь: «sr» → «src\», «src\ma» → «src\main.rs».
fn files(cwd: &Path, part: &str) -> Vec<String> {
    let part = part.trim_matches('"');
    let (dir, name) = match part.rfind(['\\', '/']) {
        Some(i) => (&part[..=i], &part[i + 1..]),
        None => ("", part),
    };
    let base = if dir.is_empty() { cwd.to_path_buf() } else { cwd.join(dir) };
    let Ok(rd) = std::fs::read_dir(&base) else { return Vec::new() };
    let lname = name.to_lowercase();
    let mut out: Vec<(bool, String)> = rd
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            if !n.to_lowercase().starts_with(&lname) || (lname.is_empty() && n.starts_with('.')) {
                return None;
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let full = format!("{dir}{n}{}", if is_dir { "\\" } else { "" });
            Some((!is_dir, if full.contains(' ') { format!("\"{full}\"") } else { full }))
        })
        .collect();
    out.sort();
    out.into_iter().map(|x| x.1).take(6).collect()
}

/// Путь для заголовка: домашняя папка — «~».
pub fn short_cwd(p: &Path) -> String {
    let s = p.display().to_string();
    match std::env::var("USERPROFILE") {
        Ok(h) if s.to_lowercase().starts_with(&h.to_lowercase()) => format!("~{}", &s[h.len()..]),
        _ => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64() {
        // «a» в UTF-16LE — 61 00.
        assert_eq!(encode("a"), "YQA=");
        assert_eq!(encode("ab"), "YQBiAA==");
    }

    #[test]
    fn cd_parse() {
        assert_eq!(cd_arg("cd .."), Some("..".into()));
        assert_eq!(cd_arg("cd"), Some("~".into()));
        assert_eq!(cd_arg("cd \"Program Files\""), Some("Program Files".into()));
        assert_eq!(cd_arg("cd x; ls"), None);
        assert_eq!(cd_arg("cargo build"), None);
    }

    #[test]
    fn ansi() {
        assert_eq!(clean("\u{1b}[32mok\u{1b}[0m\tx\r"), "ok    x");
    }

    #[test]
    fn suggestions() {
        let cwd = std::env::current_dir().unwrap();
        let hist = vec!["git status".to_string(), "cargo build --release".to_string()];
        let (g, _) = suggest("car", &cwd, &hist, &[]);
        assert_eq!(g.as_deref(), Some("cargo build --release"));
        let (_, c) = suggest("git ", &cwd, &[], &[]);
        assert!(c.iter().any(|x| x.0 == "git status"));
        let (_, c) = suggest("cat sr", &cwd, &[], &[]);
        assert!(c.iter().any(|x| x.0 == "cat src\\"), "{c:?}");
        let (g, _) = suggest("ipc", &cwd, &[], &[]);
        assert_eq!(g.as_deref(), Some("ipconfig"));
    }

    #[test]
    fn runs_and_keeps_cwd() {
        let t = Term::new(0);
        let dir = std::env::temp_dir();
        t.st.lock().unwrap().cwd = dir.clone();
        t.run("cd ..; Write-Output 'привет'".into());
        for _ in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if t.st.lock().unwrap().running.is_none() && t.st.lock().unwrap().lines.len() > 1 {
                break;
            }
        }
        let s = t.st.lock().unwrap();
        assert!(s.lines.iter().any(|(l, k)| l == "привет" && *k == Kind::Out), "{:?}", s.lines);
        // Временная папка бывает задана коротким именем (RUNNER~1) — сравниваем полные пути.
        let full = |p: &std::path::Path| std::fs::canonicalize(p).unwrap();
        assert_eq!(full(&s.cwd), full(dir.parent().unwrap()));
    }
}
