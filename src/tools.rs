//! Мелкие инструменты: не давать засыпать, микрофон вкл/выкл, порты localhost, пипетка, фильтр буфера обмена.
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HGLOBAL, HWND, POINT};
use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC, CLR_INVALID};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// Не давать засыпать компьютеру и экрану. Действует, пока жив поток окна.
pub fn keep_awake(on: bool) {
    unsafe {
        let flags = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
        SetThreadExecutionState(flags);
    }
}

fn mic_volume() -> Option<IAudioEndpointVolume> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = en.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?;
        dev.Activate(CLSCTX_ALL, None).ok()
    }
}

/// Микрофон по умолчанию выключен? None — микрофона нет.
pub fn mic_muted() -> Option<bool> {
    unsafe { mic_volume()?.GetMute().ok().map(|b| b.as_bool()) }
}

/// Переключить микрофон; возвращает новое состояние (true — выключен).
pub fn mic_toggle() -> Option<bool> {
    unsafe {
        let v = mic_volume()?;
        let now = !v.GetMute().ok()?.as_bool();
        v.SetMute(now, std::ptr::null()).ok()?;
        Some(now)
    }
}

/// Цвет пикселя под курсором: «#A1B2C3» и (r, g, b).
pub fn pick_color() -> Option<(String, (u8, u8, u8))> {
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).ok()?;
        let dc = GetDC(None);
        let c = GetPixel(dc, pt.x, pt.y);
        ReleaseDC(None, dc);
        if c.0 == CLR_INVALID {
            return None;
        }
        let (r, g, b) = ((c.0 & 0xff) as u8, ((c.0 >> 8) & 0xff) as u8, ((c.0 >> 16) & 0xff) as u8);
        Some((format!("#{r:02X}{g:02X}{b:02X}"), (r, g, b)))
    }
}

/// Слушающий порт на этом компьютере.
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub port: u16,
    pub pid: u32,
    pub name: String,
    /// Слушает только этот компьютер (127.0.0.1 / ::1), а не всю сеть.
    pub local: bool,
}

/// Служебные программы Windows: их порты не показываем и остановить не даём.
const SYSTEM: &[&str] = &[
    "system", "svchost.exe", "lsass.exe", "wininit.exe", "services.exe", "spoolsv.exe", "smss.exe", "csrss.exe", "winlogon.exe", "searchindexer.exe", "msmpeng.exe", "nissrv.exe",
    // Фоновые программы, которые держат порты для себя.
    "onedrive.exe", "onedrive.sync.service.exe", "spotify.exe", "spotifylauncher.exe", "steam.exe", "steamwebhelper.exe", "nvcontainer.exe", "nvidia web helper.exe", "dropbox.exe",
];

pub fn exe_name(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..n as usize]).rsplit('\\').next().unwrap_or_default().to_string())
    }
}

fn table(af: u32) -> Vec<u8> {
    unsafe {
        let mut size = 0u32;
        let _ = GetExtendedTcpTable(None, &mut size, false, af, TCP_TABLE_OWNER_PID_LISTENER, 0);
        let mut buf = vec![0u8; size as usize + 1024];
        let mut size = buf.len() as u32;
        if GetExtendedTcpTable(Some(buf.as_mut_ptr() as *mut _), &mut size, false, af, TCP_TABLE_OWNER_PID_LISTENER, 0) != 0 {
            return Vec::new();
        }
        buf
    }
}

/// Кто слушает TCP-порты (без служб Windows), по возрастанию порта.
pub fn ports() -> Vec<Port> {
    let mut out: Vec<Port> = Vec::new();
    let mut add = |port: u16, pid: u32, local: bool| {
        // 49152+ — временные порты Windows, не серверы.
        if pid <= 4 || port >= 49152 || out.iter().any(|p| p.port == port && p.pid == pid) {
            return;
        }
        let Some(name) = exe_name(pid) else { return };
        if SYSTEM.contains(&name.to_lowercase().as_str()) {
            return;
        }
        out.push(Port { port, pid, name, local });
    };
    unsafe {
        let b4 = table(2);
        if b4.len() >= 4 {
            let t = &*(b4.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
            let rows = std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize);
            for r in rows {
                let port = u16::from_be((r.dwLocalPort & 0xffff) as u16);
                add(port, r.dwOwningPid, r.dwLocalAddr == u32::from_ne_bytes([127, 0, 0, 1]));
            }
        }
        let b6 = table(23);
        if b6.len() >= 4 {
            let t = &*(b6.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
            let rows = std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize);
            for r in rows {
                let port = u16::from_be((r.dwLocalPort & 0xffff) as u16);
                let lo = r.ucLocalAddr[..15].iter().all(|b| *b == 0) && r.ucLocalAddr[15] == 1;
                add(port, r.dwOwningPid, lo);
            }
        }
    }
    out.sort_by_key(|p| p.port);
    out
}

/// Остановить программу, которая держит порт (только если это всё ещё она).
pub fn stop(p: &Port) -> bool {
    if exe_name(p.pid).as_deref() != Some(p.name.as_str()) {
        return false;
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, p.pid) else { return false };
        let ok = TerminateProcess(h, 1).is_ok();
        let _ = CloseHandle(h);
        ok
    }
}

/// Менеджеры паролей и сама Windows помечают «секретные» копирования — такие в историю не берём.
/// Буфер должен быть открыт.
unsafe fn clipboard_private() -> bool {
    let has = |name: PCWSTR| {
        let f = RegisterClipboardFormatW(name);
        f != 0 && IsClipboardFormatAvailable(f).is_ok()
    };
    if has(w!("ExcludeClipboardContentFromMonitorProcessing")) || has(w!("Clipboard Viewer Ignore")) {
        return true;
    }
    // «CanIncludeInClipboardHistory» = 0 — не хранить в истории.
    let f = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
    if f != 0 && IsClipboardFormatAvailable(f).is_ok() {
        if let Ok(h) = GetClipboardData(f) {
            let hg = HGLOBAL(h.0);
            let p = GlobalLock(hg) as *const u32;
            let zero = !p.is_null() && *p == 0;
            let _ = GlobalUnlock(hg);
            return zero;
        }
    }
    false
}

/// Текст из буфера для истории: None — не текст, пусто или помечен как секретный.
pub fn clipboard_for_history(hwnd: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let out = if clipboard_private() {
            None
        } else {
            GetClipboardData(13).ok().and_then(|h| {
                let hg = HGLOBAL(h.0);
                let p = GlobalLock(hg) as *const u16;
                if p.is_null() {
                    return None;
                }
                let mut n = 0;
                while *p.add(n) != 0 && n < 65_536 {
                    n += 1;
                }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                let _ = GlobalUnlock(hg);
                Some(s)
            })
        };
        let _ = CloseClipboard();
        out.filter(|s| !s.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_sorted_without_system() {
        let p = ports();
        assert!(p.windows(2).all(|w| w[0].port <= w[1].port));
        assert!(p.iter().all(|x| !SYSTEM.contains(&x.name.to_lowercase().as_str())));
        eprintln!("{:?}", p.iter().map(|x| (x.port, x.name.as_str(), x.local)).collect::<Vec<_>>());
    }

    #[test]
    fn color_under_cursor() {
        let c = pick_color();
        assert!(c.is_none_or(|(hex, _)| hex.len() == 7 && hex.starts_with('#')));
    }
}
