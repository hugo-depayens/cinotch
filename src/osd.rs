//! «Остров» как у iPhone: громкость, звук выкл., смена устройства вывода (с батареей Bluetooth-наушников),
//! яркость, зарядка и низкий заряд. Модуль только собирает события в очередь и будит окно `WM_APP_OSD`;
//! рисует их главное окно. Плюс счётчики сети для скорости (UI считает разницу сам).
#![allow(dead_code)]
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{implement, GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::FunctionDiscovery::{PKEY_Device_ContainerId, PKEY_Device_FriendlyName};
use windows::Win32::Devices::Properties::{DEVPKEY_Device_ContainerId, DEVPROPTYPE};
use windows::Win32::Foundation::{DEVPROPKEY, HANDLE, HWND, LPARAM, NO_ERROR, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::{GetSystemPowerStatus, RegisterPowerSettingNotification, POWERBROADCAST_SETTING, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING};
use windows::Win32::System::Variant::{VT_CLSID, VT_LPWSTR};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE};

pub const WM_APP_OSD: u32 = 0x8000 + 9;

/// «Яркость дисплея» в схеме питания: меняется клавишами и ползунком (автояркость её не трогает).
const GUID_BRIGHTNESS: GUID = GUID::from_u128(0xaded5e82_b909_4619_9949_f5d71dac0bcb);
/// Заряд Bluetooth-устройства, байт 0–100.
const DEVPKEY_BT_BATTERY: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 };
/// Пороги низкого заряда, по убыванию.
const LOW: [u8; 3] = [20, 10, 5];
/// Уведомления громкости сразу после подписки — это начальное состояние, а не нажатие.
const VOL_QUIET: Duration = Duration::from_millis(1000);
/// Одно и то же устройство не объявляем чаще.
const DEV_DEBOUNCE: Duration = Duration::from_millis(1500);
/// Windows шлёт смену устройства пачкой — ждём тишины столько.
const DEV_SETTLE: Duration = Duration::from_millis(300);
/// Яркость, переключившаяся вслед за зарядкой (у схемы свои значения от сети и батареи), — не нажатие.
const BRIGHT_AFTER_AC: Duration = Duration::from_millis(2000);

#[derive(Clone, Debug, PartialEq)]
pub enum Osd {
    /// Громкость устройства по умолчанию изменилась (клавишами или микшером).
    Volume { pct: u8, muted: bool },
    /// Сменилось устройство вывода по умолчанию; заряд, если Windows его знает.
    Device { name: String, battery: Option<u8> },
    /// Яркость встроенного экрана, %.
    Brightness(u8),
    /// Подключили или отключили зарядку.
    Power { charging: bool, pct: u8 },
    /// Заряд упал до 20, 10 или 5 % на батарее (раз за разряд на каждый порог).
    BatteryLow(u8),
}

#[derive(Default)]
pub struct OsdShared {
    /// UI на `WM_APP_OSD` забирает всё разом (`std::mem::take`); лишнее сообщение с пустой очередью безвредно.
    pub queue: Mutex<Vec<Osd>>,
    /// Текущая громкость (%, выкл.) устройства по умолчанию — чтобы рисовать полоску и без события.
    pub volume: Mutex<Option<(u8, bool)>>,
    power: Mutex<PowerState>,
}

/// Кладёт событие в очередь. Громкость и яркость подряд не копим — заменяем последнюю.
/// true — событие добавлено (надо будить окно), false — заменило уже ждущее.
fn push(q: &mut Vec<Osd>, ev: Osd) -> bool {
    let same = matches!(
        (q.last(), &ev),
        (Some(Osd::Volume { .. }), Osd::Volume { .. }) | (Some(Osd::Brightness(_)), Osd::Brightness(_))
    );
    if same {
        *q.last_mut().unwrap() = ev;
        false
    } else {
        q.push(ev);
        true
    }
}

fn emit(sh: &OsdShared, hwnd: isize, ev: Osd) {
    let added = {
        let mut q = sh.queue.lock().unwrap();
        // UI не забирает — не растём бесконечно
        if q.len() > 32 {
            q.remove(0);
        }
        push(&mut q, ev)
    };
    if added {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_OSD, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn spawn(hwnd: isize) -> Arc<OsdShared> {
    let sh = Arc::new(OsdShared::default());
    let s2 = sh.clone();
    std::thread::spawn(move || audio(s2, hwnd));
    sh
}

// ---------- звук ----------

#[implement(IAudioEndpointVolumeCallback)]
struct VolCb {
    sh: Arc<OsdShared>,
    hwnd: isize,
    since: Instant,
}

impl IAudioEndpointVolumeCallback_Impl for VolCb_Impl {
    fn OnNotify(&self, p: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        let Some(d) = (unsafe { p.as_ref() }) else { return Ok(()) };
        let v = (vol_pct(d.fMasterVolume), d.bMuted.as_bool());
        *self.sh.volume.lock().unwrap() = Some(v);
        if self.since.elapsed() >= VOL_QUIET {
            emit(&self.sh, self.hwnd, Osd::Volume { pct: v.0, muted: v.1 });
        }
        Ok(())
    }
}

fn vol_pct(f: f32) -> u8 {
    (f * 100.0).round().clamp(0.0, 100.0) as u8
}

/// Ловит смену устройства по умолчанию и передаёт id в поток звука: в самом колбэке COM дёргать нельзя.
#[implement(IMMNotificationClient)]
struct DevCb {
    tx: Sender<String>,
}

impl IMMNotificationClient_Impl for DevCb_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _st: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, id: &PCWSTR) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole && !id.is_null() {
            let _ = self.tx.send(unsafe { id.to_string() }.unwrap_or_default());
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Не чаще раза в `win` на одно устройство.
struct Debounce {
    win: Duration,
    seen: Vec<(String, Instant)>,
}

impl Debounce {
    fn new(win: Duration) -> Self {
        Debounce { win, seen: Vec::new() }
    }

    fn allow(&mut self, id: &str, now: Instant) -> bool {
        let win = self.win;
        self.seen.retain(|(_, t)| now.saturating_duration_since(*t) < win);
        if self.seen.iter().any(|(d, _)| d == id) {
            return false;
        }
        self.seen.push((id.to_string(), now));
        true
    }
}

/// Подписка громкости на одно устройство; снимается при смене.
struct Attached {
    vol: IAudioEndpointVolume,
    cb: IAudioEndpointVolumeCallback,
}

impl Drop for Attached {
    fn drop(&mut self) {
        unsafe {
            let _ = self.vol.UnregisterControlChangeNotify(&self.cb);
        }
    }
}

fn attach(dev: &IMMDevice, sh: &Arc<OsdShared>, hwnd: isize) -> Option<Attached> {
    unsafe {
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
        let cur = (vol_pct(vol.GetMasterVolumeLevelScalar().ok()?), vol.GetMute().map(|b| b.as_bool()).unwrap_or(false));
        *sh.volume.lock().unwrap() = Some(cur);
        let cb: IAudioEndpointVolumeCallback = VolCb { sh: sh.clone(), hwnd, since: Instant::now() }.into();
        vol.RegisterControlChangeNotify(&cb).ok()?;
        Some(Attached { vol, cb })
    }
}

fn device_id(dev: &IMMDevice) -> String {
    unsafe {
        let Ok(p) = dev.GetId() else { return String::new() };
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Поток звука: держит COM-объекты всё время жизни программы. Любой сбой — тихо выходим.
fn audio(sh: Arc<OsdShared>, hwnd: isize) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(en) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }) else { return };
    let (tx, rx) = channel::<String>();
    let client: IMMNotificationClient = DevCb { tx }.into();
    if unsafe { en.RegisterEndpointNotificationCallback(&client) }.is_err() {
        return;
    }
    let mut cur_id = String::new();
    let mut att = None;
    if let Ok(dev) = unsafe { en.GetDefaultAudioEndpoint(eRender, eConsole) } {
        cur_id = device_id(&dev);
        att = attach(&dev, &sh, hwnd);
    }
    let mut deb = Debounce::new(DEV_DEBOUNCE);
    while let Ok(mut id) = rx.recv() {
        while let Ok(n) = rx.recv_timeout(DEV_SETTLE) {
            id = n;
        }
        let Ok(dev) = (unsafe { en.GetDevice(&windows::core::HSTRING::from(id.as_str())) }) else { continue };
        // старую подписку снимаем до новой
        drop(att.take());
        att = attach(&dev, &sh, hwnd);
        if id == cur_id {
            continue;
        }
        cur_id = id.clone();
        if deb.allow(&id, Instant::now()) {
            let (name, battery) = device_info(&dev);
            emit(&sh, hwnd, Osd::Device { name, battery });
        }
    }
    let _ = unsafe { en.UnregisterEndpointNotificationCallback(&client) };
}

/// Имя устройства вывода и заряд, если это Bluetooth-наушники, отдающие его Windows.
fn device_info(dev: &IMMDevice) -> (String, Option<u8>) {
    unsafe {
        let Ok(store) = dev.OpenPropertyStore(STGM_READ) else { return (String::new(), None) };
        let name = prop_string(&store, &PKEY_Device_FriendlyName).unwrap_or_default();
        let battery = prop_guid(&store, &PKEY_Device_ContainerId).and_then(bt_battery);
        (name, battery)
    }
}

unsafe fn prop_string(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    let mut pv = store.GetValue(key).ok()?;
    let inner = &pv.Anonymous.Anonymous;
    let out = if inner.vt == VT_LPWSTR { inner.Anonymous.pwszVal.to_string().ok() } else { None };
    let _ = PropVariantClear(&mut pv);
    out
}

unsafe fn prop_guid(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<GUID> {
    let mut pv = store.GetValue(key).ok()?;
    let inner = &pv.Anonymous.Anonymous;
    let p = inner.Anonymous.puuid;
    let out = if inner.vt == VT_CLSID && !p.is_null() { Some(*p) } else { None };
    let _ = PropVariantClear(&mut pv);
    out
}

/// Ищет среди устройств того же «контейнера» (одна физическая гарнитура) свойство заряда Bluetooth.
fn bt_battery(container: GUID) -> Option<u8> {
    // нулевой и «системный» контейнер (всё встроенное в ноутбук) — точно не наушники
    if container == GUID::zeroed() || container == GUID::from_u128(0x00000000_0000_0000_ffff_ffffffffffff) {
        return None;
    }
    unsafe {
        let set = SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_ALLCLASSES | DIGCF_PRESENT).ok()?;
        let mut out = None;
        for i in 0.. {
            let mut d = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInfo(set, i, &mut d).is_err() {
                break;
            }
            let mut g = [0u8; 16];
            if !dev_prop(set, &d, &DEVPKEY_Device_ContainerId, &mut g) || GUID::from_u128(u128::from_be_bytes(guid_be(g))) != container {
                continue;
            }
            let mut b = [0u8; 1];
            if dev_prop(set, &d, &DEVPKEY_BT_BATTERY, &mut b) {
                out = Some(b[0].min(100));
                break;
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
        out
    }
}

unsafe fn dev_prop(set: HDEVINFO, d: &SP_DEVINFO_DATA, key: &DEVPROPKEY, buf: &mut [u8]) -> bool {
    let mut ty = DEVPROPTYPE::default();
    let mut need = 0u32;
    SetupDiGetDevicePropertyW(set, d, key, &mut ty, Some(buf), Some(&mut need), 0).is_ok() && need as usize == buf.len()
}

/// GUID в памяти (Data1–3 little-endian) → порядок байт для `u128::from_be_bytes`.
fn guid_be(m: [u8; 16]) -> [u8; 16] {
    let mut b = m;
    b[0..4].reverse();
    b[4..6].reverse();
    b[6..8].reverse();
    b
}

// ---------- питание и яркость ----------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Setting {
    Brightness,
    Ac,
    Percent,
}

/// Состояние питания; первое значение каждого параметра после подписки только запоминаем.
#[derive(Debug)]
struct PowerState {
    bright: Option<u8>,
    ac: Option<bool>,
    pct: Option<u8>,
    /// Самый низкий порог, о котором уже сказали в этом разряде (`u8::MAX` — ни о каком).
    low: u8,
    ac_at: Option<Instant>,
}

impl Default for PowerState {
    fn default() -> Self {
        PowerState { bright: None, ac: None, pct: None, low: u8::MAX, ac_at: None }
    }
}

/// Самый низкий из порогов, до которого заряд уже дошёл.
fn low_level(pct: u8) -> u8 {
    LOW.iter().copied().filter(|&t| pct <= t).min().unwrap_or(u8::MAX)
}

impl PowerState {
    /// `sys` — свежий (заряд, от сети) из GetSystemPowerStatus, если батарея есть.
    fn feed(&mut self, s: Setting, v: u32, sys: Option<(u8, bool)>, now: Instant) -> Option<Osd> {
        let v = v.min(100) as u8;
        match s {
            Setting::Brightness => {
                let prev = self.bright.replace(v)?;
                let after_ac = self.ac_at.is_some_and(|t| now.saturating_duration_since(t) < BRIGHT_AFTER_AC);
                (prev != v && !after_ac).then_some(Osd::Brightness(v))
            }
            Setting::Ac => {
                // 0 — сеть, 1 — батарея, 2 — ИБП
                let ac = v == 0;
                let prev = self.ac.replace(ac);
                let pct = sys.map(|s| s.0).or(self.pct).unwrap_or(0);
                // на сети пороги сбрасываем; отключили — считаем от текущего заряда, без «догоняющего» предупреждения
                self.low = if ac { u8::MAX } else { low_level(pct) };
                if prev? == ac {
                    return None;
                }
                self.ac_at = Some(now);
                Some(Osd::Power { charging: ac, pct })
            }
            Setting::Percent => {
                let first = self.pct.replace(v).is_none();
                let ac = self.ac.or(sys.map(|s| s.1)).unwrap_or(false);
                if ac {
                    self.low = u8::MAX;
                    return None;
                }
                let lvl = low_level(v);
                if lvl < self.low {
                    self.low = lvl;
                    if !first {
                        return Some(Osd::BatteryLow(v));
                    }
                }
                None
            }
        }
    }
}

pub fn register_power(hwnd: isize) {
    for g in [GUID_BRIGHTNESS, GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING] {
        // хэндлы живут до конца программы — не снимаем
        unsafe {
            let _ = RegisterPowerSettingNotification(HANDLE(hwnd as *mut _), &g, DEVICE_NOTIFY_WINDOW_HANDLE);
        }
    }
}

pub fn on_power(sh: &OsdShared, hwnd: isize, wparam: usize, lparam: isize) -> bool {
    if wparam != PBT_POWERSETTINGCHANGE as usize || lparam == 0 {
        return false;
    }
    let ps = unsafe { &*(lparam as *const POWERBROADCAST_SETTING) };
    let s = match ps.PowerSetting {
        g if g == GUID_BRIGHTNESS => Setting::Brightness,
        g if g == GUID_ACDC_POWER_SOURCE => Setting::Ac,
        g if g == GUID_BATTERY_PERCENTAGE_REMAINING => Setting::Percent,
        _ => return false,
    };
    if ps.DataLength < 4 {
        return false;
    }
    let v = unsafe { std::ptr::read_unaligned(ps.Data.as_ptr() as *const u32) };
    let ev = sh.power.lock().unwrap().feed(s, v, battery(), Instant::now());
    if let Some(ev) = ev {
        emit(sh, hwnd, ev);
    }
    true
}

pub fn battery() -> Option<(u8, bool)> {
    let mut st = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut st).ok()? };
    // 128 — батареи нет, 255 — неизвестно
    if st.BatteryFlag & 128 != 0 || st.BatteryFlag == 255 || st.BatteryLifePercent > 100 {
        return None;
    }
    Some((st.BatteryLifePercent, st.ACLineStatus == 1))
}

// ---------- сеть ----------

/// Считаем только настоящие адаптеры: без петли, фильтров (WFP/QoS дублируют счётчики) и виртуальных (VPN поверх Wi-Fi).
fn counted(up: bool, if_type: u32, flags: u8) -> bool {
    const HARDWARE: u8 = 1;
    const FILTER: u8 = 2;
    up && if_type != IF_TYPE_SOFTWARE_LOOPBACK && flags & HARDWARE != 0 && flags & FILTER == 0
}

pub fn net_bytes() -> (u64, u64) {
    let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut t) != NO_ERROR || t.is_null() {
            return (0, 0);
        }
        let rows = std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize);
        let (mut rx, mut tx) = (0u64, 0u64);
        for r in rows {
            if counted(r.OperStatus == IfOperStatusUp, r.Type, r.InterfaceAndOperStatusFlags._bitfield) {
                rx += r.InOctets;
                tx += r.OutOctets;
            }
        }
        FreeMibTable(t as *const _);
        (rx, tx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_volume_and_brightness() {
        let mut q = Vec::new();
        assert!(push(&mut q, Osd::Volume { pct: 10, muted: false }));
        assert!(!push(&mut q, Osd::Volume { pct: 12, muted: false }));
        assert_eq!(q, vec![Osd::Volume { pct: 12, muted: false }]);
        assert!(push(&mut q, Osd::Brightness(40)));
        assert!(!push(&mut q, Osd::Brightness(50)));
        assert!(push(&mut q, Osd::Volume { pct: 0, muted: true }));
        assert!(push(&mut q, Osd::BatteryLow(5)));
        assert!(push(&mut q, Osd::BatteryLow(5)));
        assert_eq!(q.len(), 5);
        assert_eq!(q[1], Osd::Brightness(50));
    }

    #[test]
    fn debounce_per_device() {
        let t = Instant::now();
        let mut d = Debounce::new(Duration::from_millis(1500));
        assert!(d.allow("a", t));
        assert!(!d.allow("a", t + Duration::from_millis(500)));
        assert!(d.allow("b", t + Duration::from_millis(600)));
        assert!(!d.allow("a", t + Duration::from_millis(1400)));
        assert!(d.allow("a", t + Duration::from_millis(1600)));
        assert!(!d.allow("b", t + Duration::from_millis(2000)));
        assert!(d.allow("b", t + Duration::from_millis(2200)));
    }

    #[test]
    fn brightness_first_is_state() {
        let t = Instant::now();
        let mut p = PowerState::default();
        assert_eq!(p.feed(Setting::Brightness, 60, None, t), None);
        assert_eq!(p.feed(Setting::Brightness, 60, None, t), None);
        assert_eq!(p.feed(Setting::Brightness, 70, None, t), Some(Osd::Brightness(70)));
        assert_eq!(p.feed(Setting::Brightness, 250, None, t), Some(Osd::Brightness(100)));
    }

    #[test]
    fn ac_change_and_brightness_follow() {
        let t = Instant::now();
        let mut p = PowerState::default();
        p.feed(Setting::Brightness, 50, None, t);
        assert_eq!(p.feed(Setting::Ac, 1, Some((80, false)), t), None);
        assert_eq!(p.feed(Setting::Ac, 1, Some((80, false)), t), None);
        assert_eq!(p.feed(Setting::Ac, 0, Some((81, true)), t), Some(Osd::Power { charging: true, pct: 81 }));
        // схема сама переключила яркость на «от сети» — молчим
        assert_eq!(p.feed(Setting::Brightness, 100, None, t + Duration::from_millis(300)), None);
        assert_eq!(p.feed(Setting::Brightness, 90, None, t + Duration::from_secs(3)), Some(Osd::Brightness(90)));
        assert_eq!(p.feed(Setting::Ac, 1, Some((81, false)), t + Duration::from_secs(4)), Some(Osd::Power { charging: false, pct: 81 }));
    }

    #[test]
    fn battery_low_thresholds_once_per_discharge() {
        let t = Instant::now();
        let mut p = PowerState::default();
        p.feed(Setting::Ac, 1, Some((30, false)), t);
        assert_eq!(p.feed(Setting::Percent, 30, None, t), None);
        assert_eq!(p.feed(Setting::Percent, 21, None, t), None);
        assert_eq!(p.feed(Setting::Percent, 20, None, t), Some(Osd::BatteryLow(20)));
        assert_eq!(p.feed(Setting::Percent, 19, None, t), None);
        // колебание вокруг порога не повторяет
        assert_eq!(p.feed(Setting::Percent, 21, None, t), None);
        assert_eq!(p.feed(Setting::Percent, 20, None, t), None);
        // сразу через два порога — одно событие
        assert_eq!(p.feed(Setting::Percent, 4, None, t), Some(Osd::BatteryLow(4)));
        assert_eq!(p.feed(Setting::Percent, 3, None, t), None);
        // зарядили и снова разряжаемся — пороги заново
        p.feed(Setting::Ac, 0, Some((3, true)), t);
        assert_eq!(p.feed(Setting::Percent, 50, None, t), None);
        p.feed(Setting::Ac, 1, Some((50, false)), t);
        assert_eq!(p.feed(Setting::Percent, 10, None, t), Some(Osd::BatteryLow(10)));
    }

    #[test]
    fn battery_low_no_alarm_on_start_or_unplug() {
        let t = Instant::now();
        // стартовали на батарее с 15% — о 20% не говорим, о 10% скажем
        let mut p = PowerState::default();
        assert_eq!(p.feed(Setting::Percent, 15, Some((15, false)), t), None);
        assert_eq!(p.feed(Setting::Percent, 14, Some((14, false)), t), None);
        assert_eq!(p.feed(Setting::Percent, 10, Some((10, false)), t), Some(Osd::BatteryLow(10)));
        // отключили зарядку на 16% — не догоняем порог 20
        let mut p = PowerState::default();
        p.feed(Setting::Ac, 0, Some((16, true)), t);
        p.feed(Setting::Percent, 16, Some((16, true)), t);
        assert_eq!(p.feed(Setting::Ac, 1, Some((16, false)), t), Some(Osd::Power { charging: false, pct: 16 }));
        assert_eq!(p.feed(Setting::Percent, 15, Some((15, false)), t), None);
        assert_eq!(p.feed(Setting::Percent, 5, Some((5, false)), t), Some(Osd::BatteryLow(5)));
        // на сети молчим
        let mut p = PowerState::default();
        p.feed(Setting::Ac, 0, Some((30, true)), t);
        p.feed(Setting::Percent, 30, None, t);
        assert_eq!(p.feed(Setting::Percent, 5, None, t), None);
    }

    #[test]
    fn net_filter_and_guid_bytes() {
        assert!(counted(true, 71, 1));
        assert!(!counted(false, 71, 1));
        assert!(!counted(true, IF_TYPE_SOFTWARE_LOOPBACK, 1));
        assert!(!counted(true, 6, 1 | 2));
        assert!(!counted(true, 53, 0));
        let g = GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5);
        let mem: [u8; 16] = unsafe { std::mem::transmute(g) };
        assert_eq!(GUID::from_u128(u128::from_be_bytes(guid_be(mem))), g);
        assert_eq!(vol_pct(0.555), 56);
        assert_eq!(vol_pct(1.2), 100);
    }

    /// Ручная проверка на этой машине: `cargo test --release osd::tests::show_current -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn show_current() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).unwrap();
            let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).unwrap();
            println!("device: {:?}", device_info(&dev));
            println!("volume: {}% muted={}", vol_pct(vol.GetMasterVolumeLevelScalar().unwrap()), vol.GetMute().unwrap().as_bool());
        }
        println!("battery: {:?}", battery());
        let a = net_bytes();
        std::thread::sleep(Duration::from_secs(1));
        let b = net_bytes();
        println!("net total: {a:?}, per 1 s: rx {} B tx {} B", b.0.saturating_sub(a.0), b.1.saturating_sub(a.1));
    }
}
