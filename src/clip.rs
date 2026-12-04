//! История буфера обмена: текст, файлы и картинки — откуда угодно (RDP, виртуалки, программы).
//! Чтение терпеливое: удалённые стороны отдают данные с задержкой, поэтому «занято» — повод повторить.
use std::sync::Arc;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
/// Картинки больше этого в историю не берём (память).
const MAX_IMAGE: usize = 48 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum ClipData {
    Text(String),
    Files(Vec<String>),
    /// BMP-файл целиком (для миниатюры) и размеры.
    Image { bmp: Arc<Vec<u8>>, w: u32, h: u32, id: u64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub data: ClipData,
    pub at: i64,
    /// Откуда: «RDP», «VirtualBox», имя своего компьютера (общий буфер) или пусто.
    pub src: String,
}

impl Clip {
    /// Одна строка для списка и острова.
    pub fn line(&self) -> String {
        match &self.data {
            ClipData::Text(t) => t.split_whitespace().collect::<Vec<_>>().join(" "),
            ClipData::Files(f) => {
                let names: Vec<&str> = f.iter().map(|p| p.rsplit(['\\', '/']).next().unwrap_or(p)).collect();
                if names.len() == 1 {
                    names[0].to_string()
                } else {
                    format!("{} {}: {}", names.len(), crate::util::plural(names.len() as i64, "файл", "файла", "файлов"), names.join(", "))
                }
            }
            ClipData::Image { w, h, .. } => format!("Картинка {w}×{h}"),
        }
    }
}

pub enum ClipRead {
    Got(ClipData, String),
    /// Пусто, секретное или формат, который не храним.
    Skip,
    /// Буфер занят или данные ещё не пришли (RDP, виртуалка) — повторить чуть позже.
    Busy,
}

fn fnv(b: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for x in b.iter().step_by(((b.len() / 65536) + 1).max(1)) {
        h ^= *x as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^ b.len() as u64
}

unsafe fn global_bytes(h: HANDLE, max: usize) -> Option<Vec<u8>> {
    let hg = HGLOBAL(h.0);
    let n = GlobalSize(hg);
    if n == 0 || n > max {
        return None;
    }
    let p = GlobalLock(hg) as *const u8;
    if p.is_null() {
        return None;
    }
    let v = std::slice::from_raw_parts(p, n).to_vec();
    let _ = GlobalUnlock(hg);
    Some(v)
}

/// DIB из буфера → BMP-файл (заголовок 14 байт + DIB).
pub fn dib_to_bmp(dib: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    if dib.len() < 40 {
        return None;
    }
    let rd = |o: usize| u32::from_le_bytes(dib[o..o + 4].try_into().unwrap());
    let size = rd(0) as usize;
    let w = rd(4) as i32;
    let h = rd(8) as i32;
    let bits = u16::from_le_bytes([dib[14], dib[15]]) as u32;
    let comp = rd(16);
    let used = rd(32);
    if w <= 0 || h == 0 || size < 40 || size > dib.len() {
        return None;
    }
    let mut palette = if bits <= 8 { (if used > 0 { used } else { 1 << bits }) as usize * 4 } else { used as usize * 4 };
    if comp == 3 && size == 40 {
        palette += 12;
    }
    let off = 14 + size + palette;
    let mut f = Vec::with_capacity(14 + dib.len());
    f.extend_from_slice(b"BM");
    f.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    f.extend_from_slice(&[0, 0, 0, 0]);
    f.extend_from_slice(&(off as u32).to_le_bytes());
    f.extend_from_slice(dib);
    Some((f, w as u32, h.unsigned_abs()))
}

/// Прочитать буфер (окно `hwnd` — наше). Файлы, потом текст, потом картинка.
pub fn read(hwnd: HWND) -> ClipRead {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return ClipRead::Busy;
        }
        let source = GetClipboardOwner()
            .ok()
            .map(|w| {
                let mut pid = 0u32;
                GetWindowThreadProcessId(w, Some(&mut pid));
                crate::tools::exe_name(pid).map(|e| crate::tools::clip_source(&e).to_string()).unwrap_or_default()
            })
            .unwrap_or_default();
        let has = |f: u32| IsClipboardFormatAvailable(f).is_ok();
        let out = if crate::tools::clipboard_private() {
            ClipRead::Skip
        } else if has(CF_HDROP) {
            match GetClipboardData(CF_HDROP) {
                Ok(h) => {
                    let d = HDROP(h.0);
                    let n = DragQueryFileW(d, u32::MAX, None);
                    let files: Vec<String> = (0..n.min(500))
                        .filter_map(|i| {
                            let mut buf = vec![0u16; 1024];
                            let l = DragQueryFileW(d, i, Some(&mut buf)) as usize;
                            (l > 0).then(|| String::from_utf16_lossy(&buf[..l]))
                        })
                        .collect();
                    if files.is_empty() {
                        ClipRead::Skip
                    } else {
                        ClipRead::Got(ClipData::Files(files), source.clone())
                    }
                }
                Err(_) => ClipRead::Busy,
            }
        } else if has(CF_UNICODETEXT) {
            match GetClipboardData(CF_UNICODETEXT) {
                Ok(h) => {
                    let hg = HGLOBAL(h.0);
                    let p = GlobalLock(hg) as *const u16;
                    if p.is_null() {
                        ClipRead::Busy
                    } else {
                        let max = GlobalSize(hg) / 2;
                        let mut n = 0;
                        while n < max && n < 1 << 20 && *p.add(n) != 0 {
                            n += 1;
                        }
                        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                        let _ = GlobalUnlock(hg);
                        if s.trim().is_empty() {
                            ClipRead::Skip
                        } else {
                            ClipRead::Got(ClipData::Text(s), source.clone())
                        }
                    }
                }
                Err(_) => ClipRead::Busy,
            }
        } else if has(CF_DIB) {
            match GetClipboardData(CF_DIB) {
                Ok(h) => match global_bytes(h, MAX_IMAGE).and_then(|d| dib_to_bmp(&d)) {
                    Some((bmp, w, h)) => {
                        let id = fnv(&bmp);
                        ClipRead::Got(ClipData::Image { bmp: Arc::new(bmp), w, h, id }, source.clone())
                    }
                    None => ClipRead::Skip,
                },
                Err(_) => ClipRead::Busy,
            }
        } else {
            ClipRead::Skip
        };
        let _ = CloseClipboard();
        out
    }
}

unsafe fn put(fmt: u32, bytes: &[u8]) {
    if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) {
        let p = GlobalLock(h) as *mut u8;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(h);
            let _ = SetClipboardData(fmt, Some(HANDLE(h.0)));
        }
    }
}

/// Положить в буфер снова (текст, файлы — как «Копировать» в проводнике, картинку).
pub fn write(hwnd: HWND, d: &ClipData) {
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        match d {
            ClipData::Text(t) => {
                let w: Vec<u8> = t.encode_utf16().chain(Some(0)).flat_map(|u| u.to_le_bytes()).collect();
                put(CF_UNICODETEXT, &w);
            }
            ClipData::Files(files) => {
                // DROPFILES: смещение списка 20, точка, «не клиентская», широкие строки.
                let mut b: Vec<u8> = Vec::new();
                b.extend_from_slice(&20u32.to_le_bytes());
                b.extend_from_slice(&[0u8; 8]);
                b.extend_from_slice(&0u32.to_le_bytes());
                b.extend_from_slice(&1u32.to_le_bytes());
                for f in files {
                    b.extend(f.encode_utf16().chain(Some(0)).flat_map(|u| u.to_le_bytes()));
                }
                b.extend_from_slice(&[0, 0]);
                put(CF_HDROP, &b);
            }
            ClipData::Image { bmp, .. } => {
                if bmp.len() > 14 {
                    put(CF_DIB, &bmp[14..]);
                }
            }
        }
        let _ = CloseClipboard();
    }
}

/// Вставить в окно, где работали до открытия чёлки: вернуть ему фокус и нажать Ctrl+V.
pub fn paste_into(fg: isize) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    if fg == 0 {
        return;
    }
    unsafe {
        let _ = SetForegroundWindow(HWND(fg as *mut _));
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(90));
        let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
        };
        let seq = [key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)];
        unsafe {
            SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn bmp_header() {
        // DIB 2×1, 32 бита, без палитры.
        let mut dib = vec![0u8; 40 + 8];
        dib[0] = 40;
        dib[4] = 2;
        dib[8] = 1;
        dib[12] = 1;
        dib[14] = 32;
        let (bmp, w, h) = super::dib_to_bmp(&dib).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert!(super::dib_to_bmp(&[0u8; 10]).is_none());
    }

    #[test]
    fn line_for_files() {
        let c = super::Clip { data: super::ClipData::Files(vec![r"C:\a\отчёт.pdf".into(), r"C:\a\b.png".into()]), at: 0, src: String::new() };
        assert!(c.line().contains("отчёт.pdf, b.png"));
    }
}
