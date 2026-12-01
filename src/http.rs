//! Мини-клиент HTTPS на WinHTTP: системные сертификаты и прокси, без лишних зависимостей.
use crate::util::{wide, wide_z};
use std::ffi::c_void;
use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

pub struct Http {
    session: *mut c_void,
}

// Сессия WinHTTP живёт в одном рабочем потоке.
unsafe impl Send for Http {}

pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
    pub etag: Option<String>,
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

impl Http {
    pub fn new() -> Option<Http> {
        unsafe {
            let agent = w!("CiNotch/0.1");
            let mut s = WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            if s.is_null() {
                s = WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
            }
            if s.is_null() {
                return None;
            }
            let _ = WinHttpSetTimeouts(s, 10_000, 10_000, 15_000, 20_000);
            Some(Http { session: s })
        }
    }

    pub fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Resp, String> {
        self.request("GET", url, headers, &[])
    }

    pub fn post(&self, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<Resp, String> {
        self.request("POST", url, headers, body)
    }

    fn request(&self, method: &str, url: &str, headers: &[(&str, &str)], data: &[u8]) -> Result<Resp, String> {
        // https — как обычно; http — только для проверок «Пульса» (токены туда не ходят).
        let (rest, secure) = match url.strip_prefix("https://") {
            Some(r) => (r, true),
            None => (url.strip_prefix("http://").ok_or("нужен http(s)")?, false),
        };
        let (host, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = match host.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h, p.parse::<u16>().unwrap_or(443)),
            _ => (host, if secure { 443 } else { 80 }),
        };
        let net = |_| "нет связи".to_string();
        unsafe {
            let host_w = wide_z(host);
            let conn = WinHttpConnect(self.session, PCWSTR(host_w.as_ptr()), port, 0);
            if conn.is_null() {
                return Err("нет связи".into());
            }
            let _conn = Handle(conn);
            let path_w = wide_z(path);
            let method_w = wide_z(method);
            let req = WinHttpOpenRequest(conn, PCWSTR(method_w.as_ptr()), PCWSTR(path_w.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) });
            if req.is_null() {
                return Err("нет связи".into());
            }
            let _req = Handle(req);
            let mut hdr = String::new();
            for (k, v) in headers {
                hdr.push_str(&format!("{k}: {v}\r\n"));
            }
            if !hdr.is_empty() {
                WinHttpAddRequestHeaders(req, &wide(&hdr), WINHTTP_ADDREQ_FLAG_ADD).map_err(net)?;
            }
            let (ptr, n) = if data.is_empty() { (None, 0) } else { (Some(data.as_ptr() as *const c_void), data.len() as u32) };
            WinHttpSendRequest(req, None, ptr, n, n, 0).map_err(net)?;
            WinHttpReceiveResponse(req, std::ptr::null_mut()).map_err(net)?;

            let mut status: u32 = 0;
            let mut len = 4u32;
            WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut len,
                std::ptr::null_mut(),
            )
            .map_err(net)?;
            let etag = header(req, WINHTTP_QUERY_ETAG);

            let mut body = Vec::new();
            loop {
                let mut avail = 0u32;
                WinHttpQueryDataAvailable(req, &mut avail).map_err(net)?;
                if avail == 0 {
                    break;
                }
                let start = body.len();
                body.resize(start + avail as usize, 0);
                let mut read = 0u32;
                WinHttpReadData(req, body[start..].as_mut_ptr() as *mut c_void, avail, &mut read).map_err(net)?;
                body.truncate(start + read as usize);
                if read == 0 {
                    break;
                }
            }
            Ok(Resp { status: status as u16, body, etag })
        }
    }
}

unsafe fn header(req: *mut c_void, level: u32) -> Option<String> {
    let mut len = 0u32;
    let _ = WinHttpQueryHeaders(req, level, PCWSTR::null(), None, &mut len, std::ptr::null_mut());
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize / 2 + 1];
    WinHttpQueryHeaders(req, level, PCWSTR::null(), Some(buf.as_mut_ptr() as *mut c_void), &mut len, std::ptr::null_mut()).ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize / 2]))
}

impl Drop for Http {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.session);
        }
    }
}
