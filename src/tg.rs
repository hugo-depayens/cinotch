//! Брошенные в «кармашек» файлы — в Telegram Desktop: `Telegram.exe -sendpath файлы` открывает штатное
//! окно «Переслать…» с этими файлами, а кому отправить, человек выбирает сам. Чёлка только выводит
//! Telegram вперёд. Никаких токенов, ботов и автоматических отправок.
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE};

pub const WM_APP_TG: u32 = 0x8000 + 7;
/// Окно «Переслать» открыто — выбирайте, кому.
pub const TG_OPEN: usize = 1;
pub const TG_NONE: usize = 2;
pub const TG_FAIL: usize = 3;

/// Открыть «Переслать» в фоне; итог придёт окну сообщением WM_APP_TG.
pub fn send(hwnd: isize, files: Vec<PathBuf>) {
    std::thread::spawn(move || {
        let r = run(&files);
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_TG, WPARAM(r), LPARAM(0));
        }
    });
}

/// Есть ли Telegram Desktop на компьютере.
pub fn available() -> bool {
    find().is_some()
}

/// Telegram Desktop: запущенный процесс или обычная установка в AppData.
fn find() -> Option<(PathBuf, Option<u32>)> {
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
                if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case("telegram.exe") {
                    if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                        let mut buf = [0u16; 520];
                        let mut len = buf.len() as u32;
                        let path = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok().then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])));
                        let _ = CloseHandle(h);
                        if let Some(p) = path {
                            let _ = CloseHandle(snap);
                            return Some((p, Some(e.th32ProcessID)));
                        }
                    }
                }
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    let p = PathBuf::from(std::env::var_os("APPDATA")?).join("Telegram Desktop").join("Telegram.exe");
    p.exists().then_some((p, None))
}

unsafe extern "system" fn enum_cb(h: HWND, lp: LPARAM) -> BOOL {
    let v = &mut *(lp.0 as *mut (u32, Vec<(i64, HWND)>));
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, Some(&mut pid));
    if pid == v.0 && IsWindowVisible(h).as_bool() {
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r).is_ok() {
            v.1.push((((r.right - r.left) as i64) * ((r.bottom - r.top) as i64), h));
        }
    }
    BOOL(1)
}

/// Главное окно Telegram (самое крупное видимое).
fn main_window(pid: u32) -> Option<HWND> {
    let mut v: (u32, Vec<(i64, HWND)>) = (pid, Vec::new());
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut v as *mut _ as isize));
    }
    v.1.into_iter().max_by_key(|(a, _)| *a).map(|(_, h)| h)
}

fn alt(up: bool) {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_MENU, wScan: 0x38, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

/// Вывести Telegram вперёд. Windows не даёт фоновой программе забирать фокус, но разрешает это
/// сразу после нажатия Alt (известный приём); Alt отпускаем уже в Telegram — там он ничего не делает.
fn bring_front(h: HWND) {
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        alt(false);
        let _ = SetForegroundWindow(h);
        alt(true);
    }
}

fn run(files: &[PathBuf]) -> usize {
    let Some((exe, pid0)) = find() else { return TG_NONE };
    if std::process::Command::new(&exe).arg("-sendpath").args(files).spawn().is_err() {
        return TG_FAIL;
    }
    // Telegram мог только запускаться — ждём его окно (до 20 с), потом выводим вперёд.
    let deadline = Instant::now() + Duration::from_secs(if pid0.is_some() { 3 } else { 20 });
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        if let Some(h) = pid0.or_else(|| find().and_then(|(_, p)| p)).and_then(main_window) {
            bring_front(h);
            return TG_OPEN;
        }
    }
    TG_OPEN
}
