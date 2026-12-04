//! Подробная аналитика железа по выбору: диски, ядра, тяжёлые программы, антивирус.
use crate::util::parse_iso;
use serde_json::Value;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Performance::*;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

#[derive(Clone, Debug, Default)]
pub struct Disk {
    /// «C:».
    pub root: String,
    pub free: u64,
    pub total: u64,
}

/// Локальные диски (и флешки) с местом.
pub fn disks() -> Vec<Disk> {
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let root = format!("{}:\\", (b'A' + i as u8) as char);
        let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
        let kind = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        // 2 — съёмный, 3 — встроенный; сетевые и дисководы не трогаем (могут зависнуть).
        if kind != 2 && kind != 3 {
            continue;
        }
        let (mut free, mut total) = (0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), Some(&mut total), None) }.is_ok() && total > 0 {
            out.push(Disk { root: root.trim_end_matches('\\').to_string(), free, total });
        }
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proc {
    /// Имя без «.exe»; несколько процессов одной программы сложены.
    pub name: String,
    /// Доля всего процессора, 0..100.
    pub cpu: f32,
    pub mem: u64,
    pub count: u32,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// Считает загрузку по программам между двумя замерами.
pub struct ProcSampler {
    prev: HashMap<u32, u64>,
    at: Option<Instant>,
    ncpu: f32,
}

impl Default for ProcSampler {
    fn default() -> Self {
        ProcSampler { prev: HashMap::new(), at: None, ncpu: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f32 }
    }
}

impl ProcSampler {
    /// Все программы, самые нагружающие процессор — первыми (при равенстве — по памяти).
    pub fn sample(&mut self) -> Vec<Proc> {
        let now = Instant::now();
        let wall = self.at.map(|a| now.duration_since(a).as_secs_f32()).unwrap_or(0.0);
        self.at = Some(now);
        let mut next = HashMap::new();
        let mut by: HashMap<String, Proc> = HashMap::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Vec::new() };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                let pid = e.th32ProcessID;
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
                let exe = String::from_utf16_lossy(&e.szExeFile[..n]);
                ok = Process32NextW(snap, &mut e).is_ok();
                if pid <= 4 {
                    continue;
                }
                let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { continue };
                let (mut c, mut x, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                let busy = if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u).is_ok() { ft(k) + ft(u) } else { 0 };
                let mut m = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
                let mem = if K32GetProcessMemoryInfo(h, &mut m, m.cb).as_bool() { m.WorkingSetSize as u64 } else { 0 };
                let _ = CloseHandle(h);
                next.insert(pid, busy);
                let d = self.prev.get(&pid).map(|p| busy.saturating_sub(*p)).unwrap_or(0);
                let cpu = if wall > 0.0 { d as f32 / 1e7 / wall / self.ncpu * 100.0 } else { 0.0 };
                let name = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(&exe).to_string();
                let p = by.entry(name.to_lowercase()).or_insert_with(|| Proc { name, ..Default::default() });
                p.cpu += cpu;
                p.mem += mem;
                p.count += 1;
            }
            let _ = CloseHandle(snap);
        }
        self.prev = next;
        let mut v: Vec<Proc> = by.into_values().filter(|p| !p.name.eq_ignore_ascii_case("idle")).collect();
        for p in v.iter_mut() {
            p.cpu = p.cpu.min(100.0);
        }
        v.sort_by(|a, b| b.cpu.partial_cmp(&a.cpu).unwrap_or(std::cmp::Ordering::Equal).then(b.mem.cmp(&a.mem)));
        v
    }
}

/// Загрузка каждого логического ядра (счётчик Windows, без прав администратора).
pub struct Cores {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

// Дескрипторы PDH используются только в потоке телеметрии.
unsafe impl Send for Cores {}

impl Cores {
    pub fn new() -> Option<Cores> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut counter = PDH_HCOUNTER::default();
            if PdhAddEnglishCounterW(query, w!("\\Processor(*)\\% Processor Time"), 0, &mut counter) != 0 {
                return None;
            }
            let _ = PdhCollectQueryData(query);
            Some(Cores { query, counter })
        }
    }

    pub fn read(&self) -> Vec<f32> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return Vec::new();
            }
            let (mut size, mut count) = (0u32, 0u32);
            let r = PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
            if r != PDH_MORE_DATA || size == 0 {
                return Vec::new();
            }
            let mut buf = vec![0u64; size as usize / 8 + 1];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) != 0 {
                return Vec::new();
            }
            let vals = std::slice::from_raw_parts(items, count as usize);
            let mut v: Vec<(u32, f32)> = vals
                .iter()
                .filter_map(|i| {
                    let name = i.szName.to_string().ok()?;
                    Some((name.parse::<u32>().ok()?, i.FmtValue.Anonymous.doubleValue.clamp(0.0, 100.0) as f32))
                })
                .collect();
            v.sort_by_key(|(n, _)| *n);
            v.into_iter().map(|(_, x)| x).collect()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Threat {
    pub id: String,
    pub name: String,
    /// 1 — низкая, 2 — средняя, 4 — высокая, 5 — серьёзная.
    pub severity: u32,
    pub at: i64,
    /// Файл, где нашли (только имя, без папок).
    pub file: String,
    /// Антивирус справился (удалил или поместил в карантин).
    pub done: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Av {
    /// Установленные антивирусы: (название, включён).
    pub products: Vec<(String, bool)>,
    /// Защита в реальном времени Microsoft Defender.
    pub realtime: Option<bool>,
    /// Возраст баз Defender в днях.
    pub sig_age: Option<u32>,
    /// Последние находки Defender, свежие первыми.
    pub threats: Vec<Threat>,
}

const AV_PS: &str = r#"$ErrorActionPreference='SilentlyContinue'
$p=@(Get-CimInstance -Namespace root/SecurityCenter2 -ClassName AntivirusProduct | ForEach-Object { @{n=[string]$_.displayName; s=[int]$_.productState} })
$st=Get-MpComputerStatus
$names=@{}; Get-MpThreat | ForEach-Object { $names[[string]$_.ThreatID]=@{n=[string]$_.ThreatName; s=[int]$_.SeverityID} }
$t=@(Get-MpThreatDetection | Sort-Object InitialDetectionTime -Descending | Select-Object -First 12 | ForEach-Object {
  $k=$names[[string]$_.ThreatID]
  @{id=[string]$_.DetectionID; name=$(if($k){$k.n}else{''}); sev=$(if($k){$k.s}else{0}); at=$_.InitialDetectionTime.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ'); ok=[bool]$_.ActionSuccess; res=[string](@($_.Resources)[0])} })
@{products=$p; rtp=$st.RealTimeProtectionEnabled; sig=$st.AntivirusSignatureAge; threats=$t} | ConvertTo-Json -Depth 4 -Compress"#;

/// Спрашивает Windows о защите. Без окна, 1–3 секунды; вызывать из фонового потока.
pub fn av_scan() -> Option<Av> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", AV_PS])
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    Some(parse_av(&v))
}

fn as_list(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        x => vec![x.clone()],
    }
}

pub fn parse_av(v: &Value) -> Av {
    let products = as_list(&v["products"])
        .iter()
        .map(|p| {
            // productState: биты 12–15 — состояние движка (1 — включён).
            let s = p["s"].as_i64().unwrap_or(0);
            (p["n"].as_str().unwrap_or("").to_string(), (s >> 12) & 0xF == 1)
        })
        .filter(|(n, _)| !n.is_empty())
        .collect();
    let threats = as_list(&v["threats"])
        .iter()
        .map(|t| Threat {
            id: t["id"].as_str().unwrap_or("").to_string(),
            name: t["name"].as_str().unwrap_or("").to_string(),
            severity: t["sev"].as_u64().unwrap_or(0) as u32,
            at: t["at"].as_str().and_then(parse_iso).unwrap_or(0),
            file: t["res"].as_str().unwrap_or("").rsplit(['\\', '/']).next().unwrap_or("").trim_end_matches('"').to_string(),
            done: t["ok"].as_bool().unwrap_or(false),
        })
        .filter(|t| !t.id.is_empty())
        .collect();
    Av {
        products,
        realtime: v["rtp"].as_bool(),
        sig_age: v["sig"].as_u64().map(|x| x as u32),
        threats,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn av_json() {
        let v = json!({"products": {"n": "Windows Defender", "s": 397568}, "rtp": true, "sig": 0,
            "threats": [{"id": "{A}", "name": "Trojan:Win32/Wacatac", "sev": 5, "at": "2026-12-04T10:00:00Z", "ok": true, "res": "file:_C:\\Users\\x\\Downloads\\a.exe"}]});
        let a = super::parse_av(&v);
        assert_eq!(a.products, vec![("Windows Defender".to_string(), true)]);
        assert_eq!(a.realtime, Some(true));
        assert_eq!(a.threats.len(), 1);
        assert_eq!(a.threats[0].file, "a.exe");
        assert!(a.threats[0].at > 0);
        let empty = super::parse_av(&json!({"products": null, "threats": null}));
        assert!(empty.products.is_empty() && empty.threats.is_empty());
    }

    #[test]
    fn live_hw() {
        assert!(!super::disks().is_empty());
        let mut s = super::ProcSampler::default();
        assert!(!s.sample().is_empty());
    }

    #[test]
    #[ignore]
    fn av_probe() {
        match super::av_scan() {
            Some(a) => eprintln!("products {} rtp {:?} sig {:?} threats {}", a.products.len(), a.realtime, a.sig_age, a.threats.len()),
            None => eprintln!("av scan failed"),
        }
        std::thread::sleep(std::time::Duration::from_millis(1100));
        if let Some(c) = super::Cores::new() {
            std::thread::sleep(std::time::Duration::from_millis(500));
            eprintln!("cores {}", c.read().len());
        }
    }
}
