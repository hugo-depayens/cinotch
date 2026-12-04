//! Общий буфер обмена между своими компьютерами: RDP-сервер, виртуалка, второй ноутбук.
//! Нужен CiNotch на обеих сторонах и один и тот же код. Текст идёт напрямую по локальной сети,
//! зашифрованный AES-256-GCM (ключ из кода через PBKDF2); старые и чужие пакеты отбрасываются.
use serde_json::json;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Security::Cryptography::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_CLIPSYNC: u32 = 0x8000 + 14;
pub const PORT: u16 = 47821;
const MAGIC: &[u8; 4] = b"CNC1";
const MAX: usize = 512 * 1024;
const SALT: &[u8] = b"CiNotch shared clipboard v1";

pub type Key = [u8; 32];

/// Ключ из кода (одинаковый код на всех своих компьютерах — одинаковый ключ).
pub fn derive(code: &str) -> Option<Key> {
    let code = code.trim();
    if code.len() < 6 {
        return None;
    }
    let mut out = [0u8; 32];
    let st = unsafe { BCryptDeriveKeyPBKDF2(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(code.as_bytes()), Some(SALT), 60_000, &mut out, 0) };
    st.is_ok().then_some(out)
}

/// Код для связки: 3 группы по 4 буквы/цифры без похожих (0/O, 1/l).
pub fn new_code() -> String {
    const ABC: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut r = [0u8; 12];
    unsafe {
        let _ = BCryptGenRandom(None, &mut r, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    let s: String = r.iter().map(|b| ABC[*b as usize % ABC.len()] as char).collect();
    format!("{}-{}-{}", &s[0..4], &s[4..8], &s[8..12])
}

fn key_handle(key: &Key) -> Option<BCRYPT_KEY_HANDLE> {
    let mut k = BCRYPT_KEY_HANDLE::default();
    unsafe { BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut k, None, key, 0) }.is_ok().then_some(k)
}

fn info(nonce: &mut [u8; 12], tag: &mut [u8; 16], aad: &mut [u8; 4]) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: std::mem::size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: 12,
        pbAuthData: aad.as_mut_ptr(),
        cbAuthData: 4,
        pbTag: tag.as_mut_ptr(),
        cbTag: 16,
        ..Default::default()
    }
}

/// Пакет: CNC1 | nonce 12 | tag 16 | длина 4 | шифртекст.
pub fn seal(key: &Key, plain: &[u8]) -> Option<Vec<u8>> {
    let k = key_handle(key)?;
    let (mut nonce, mut tag, mut aad) = ([0u8; 12], [0u8; 16], *MAGIC);
    unsafe {
        let _ = BCryptGenRandom(None, &mut nonce, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    let inf = info(&mut nonce, &mut tag, &mut aad);
    let mut out = vec![0u8; plain.len()];
    let mut n = 0u32;
    let st = unsafe { BCryptEncrypt(k, Some(plain), Some(&inf as *const _ as *const _), None, Some(&mut out), &mut n, BCRYPT_FLAGS(0)) };
    unsafe {
        let _ = BCryptDestroyKey(k);
    }
    if st.is_err() {
        return None;
    }
    let mut f = Vec::with_capacity(36 + out.len());
    f.extend_from_slice(MAGIC);
    f.extend_from_slice(&nonce);
    f.extend_from_slice(&tag);
    f.extend_from_slice(&(out.len() as u32).to_le_bytes());
    f.extend_from_slice(&out[..n as usize]);
    Some(f)
}

/// Расшифровать пакет; None — чужой код, испорчен или не наш формат.
pub fn open(key: &Key, frame: &[u8]) -> Option<Vec<u8>> {
    if frame.len() < 36 || &frame[0..4] != MAGIC {
        return None;
    }
    let mut nonce: [u8; 12] = frame[4..16].try_into().ok()?;
    let mut tag: [u8; 16] = frame[16..32].try_into().ok()?;
    let len = u32::from_le_bytes(frame[32..36].try_into().ok()?) as usize;
    let body = frame.get(36..36 + len)?;
    let mut aad = *MAGIC;
    let k = key_handle(key)?;
    let inf = info(&mut nonce, &mut tag, &mut aad);
    let mut out = vec![0u8; len];
    let mut n = 0u32;
    let st = unsafe { BCryptDecrypt(k, Some(body), Some(&inf as *const _ as *const _), None, Some(&mut out), &mut n, BCRYPT_FLAGS(0)) };
    unsafe {
        let _ = BCryptDestroyKey(k);
    }
    st.is_ok().then(|| {
        out.truncate(n as usize);
        out
    })
}

fn host() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "ПК".into())
}

/// Пришло с другого компьютера: (имя компьютера, текст).
pub type Inbox = Arc<Mutex<Vec<(String, String)>>>;

/// Приём: слушает порт, пока включено. Пакеты с другим кодом или старше 2 минут — мимо.
pub struct Sync {
    alive: Arc<AtomicBool>,
    pub key: Key,
    pub inbox: Inbox,
}

impl Drop for Sync {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

/// Слушать все сети (Windows спросит разрешение брандмауэра при первом включении).
pub fn start(key: Key, hwnd: isize) -> Result<Sync, String> {
    start_on("0.0.0.0", key, hwnd)
}

fn start_on(bind: &str, key: Key, hwnd: isize) -> Result<Sync, String> {
    let l = TcpListener::bind((bind, PORT)).map_err(|e| format!("порт {PORT} занят: {e}"))?;
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    let alive = Arc::new(AtomicBool::new(true));
    let inbox: Inbox = Arc::new(Mutex::new(Vec::new()));
    let (a2, i2) = (alive.clone(), inbox.clone());
    std::thread::spawn(move || {
        while a2.load(Ordering::Relaxed) {
            match l.accept() {
                Ok((s, _)) => {
                    if let Some(got) = receive(s, &key) {
                        i2.lock().unwrap().push(got);
                        unsafe {
                            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_CLIPSYNC, WPARAM(0), LPARAM(0));
                        }
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(150)),
            }
        }
    });
    Ok(Sync { alive, key, inbox })
}

fn receive(mut s: TcpStream, key: &Key) -> Option<(String, String)> {
    s.set_nonblocking(false).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut head = [0u8; 36];
    s.read_exact(&mut head).ok()?;
    let len = u32::from_le_bytes(head[32..36].try_into().ok()?) as usize;
    if &head[0..4] != MAGIC || len > MAX {
        return None;
    }
    let mut frame = head.to_vec();
    frame.resize(36 + len, 0);
    s.read_exact(&mut frame[36..]).ok()?;
    let plain = open(key, &frame)?;
    let v: serde_json::Value = serde_json::from_slice(&plain).ok()?;
    let ts = v["ts"].as_i64()?;
    if (crate::util::now() - ts).abs() > 120 {
        return None;
    }
    let text = v["text"].as_str()?.to_string();
    let from = v["from"].as_str().unwrap_or("").chars().take(40).collect();
    (!text.is_empty()).then_some((from, text))
}

/// «host» или «host:port» → адрес.
fn addr(peer: &str) -> Option<SocketAddr> {
    let p = peer.trim();
    let full = if p.contains(':') && !p.starts_with('[') && p.matches(':').count() == 1 { p.to_string() } else { format!("{p}:{PORT}") };
    full.to_socket_addrs().ok()?.next()
}

/// Отправить текст своим компьютерам (в фоне). Ответ — сколько дошло — придёт в `done`.
pub fn send(key: Key, peers: Vec<String>, text: String, done: impl FnOnce(usize, usize) + Send + 'static) {
    std::thread::spawn(move || {
        let body = json!({"from": host(), "ts": crate::util::now(), "text": text}).to_string();
        let Some(frame) = seal(&key, body.as_bytes()) else { return done(0, peers.len()) };
        let mut ok = 0;
        for p in &peers {
            let Some(a) = addr(p) else { continue };
            if let Ok(mut s) = TcpStream::connect_timeout(&a, Duration::from_millis(1500)) {
                let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
                if s.write_all(&frame).is_ok() {
                    ok += 1;
                }
            }
        }
        done(ok, peers.len());
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip() {
        let k = super::derive("abcd-efgh-jkmn").unwrap();
        let f = super::seal(&k, "привет, сервер".as_bytes()).unwrap();
        assert_eq!(super::open(&k, &f).unwrap(), "привет, сервер".as_bytes());
        let other = super::derive("abcd-efgh-jkmz").unwrap();
        assert!(super::open(&other, &f).is_none());
        let mut bad = f.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(super::open(&k, &bad).is_none());
        assert!(super::derive("123").is_none());
        let c = super::new_code();
        assert_eq!(c.len(), 14);
    }

    #[test]
    fn loopback() {
        let k = super::derive("test-code-1234").unwrap();
        // Только петля: тест не должен вызывать окно брандмауэра.
        let s = super::start_on("127.0.0.1", k, 0).expect("listen");
        let (tx, rx) = std::sync::mpsc::channel();
        super::send(k, vec!["127.0.0.1".into()], "из виртуалки".into(), move |ok, n| tx.send((ok, n)).unwrap());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), (1, 1));
        for _ in 0..30 {
            if !s.inbox.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let got = s.inbox.lock().unwrap().pop().expect("received");
        assert_eq!(got.1, "из виртуалки");
    }
}
