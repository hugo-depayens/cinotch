//! Что играет: системные медиа-сессии Windows (Spotify, YouTube в браузере, плееры).
//! То же, что в плашке громкости: название, обложка, позиция, пауза/дальше/назад и перемотка.
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Media::Control::*;
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_MEDIA: u32 = 0x8000 + 3;

#[derive(Clone, Default)]
pub struct Media {
    pub present: bool,
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
    /// Позиция (с) на момент `at`; дальше UI досчитывает сам, пока играет.
    pub pos: f64,
    pub dur: f64,
    pub at: Option<Instant>,
    pub can_seek: bool,
    pub can_next: bool,
    pub can_prev: bool,
    pub art: Option<Arc<Vec<u8>>>,
    /// Меняется с обложкой — ключ кэша картинки.
    pub art_rev: u64,
    /// Повтор плеера: 0 — нет, 1 — трек, 2 — список; None — плеер не умеет.
    pub repeat: Option<u8>,
    /// Наш повтор трека (для плееров без своего): в конце перематываем в начало.
    pub own_repeat: bool,
    /// Перемешивание; None — плеер не умеет.
    pub shuffle: Option<bool>,
    /// Громкость самой программы 0..1 (как в микшере Windows); None — звука от неё не нашли.
    pub vol: Option<f32>,
}

impl Media {
    pub fn position(&self) -> f64 {
        let extra = match (self.playing, self.at) {
            (true, Some(t)) => t.elapsed().as_secs_f64(),
            _ => 0.0,
        };
        let p = self.pos + extra;
        if self.dur > 0.0 {
            p.min(self.dur)
        } else {
            p
        }
    }
}

pub enum Cmd {
    Toggle,
    Next,
    Prev,
    Seek(f64),
    /// По кругу: выкл → список → трек (или наш повтор трека, если плеер не умеет).
    Repeat,
    Shuffle,
    Volume(f32),
}

pub fn spawn(hwnd: isize) -> (Arc<Mutex<Media>>, Sender<Cmd>) {
    let st = Arc::new(Mutex::new(Media::default()));
    let (tx, rx) = channel();
    let s2 = st.clone();
    std::thread::spawn(move || run(s2, rx, hwnd));
    (st, tx)
}

/// Имя приложения по AppUserModelId: «Spotify.exe» → Spotify, «Chrome» → Chrome.
fn app_name(id: &str) -> String {
    let l = id.to_lowercase();
    let known = [
        ("spotify", "Spotify"),
        ("chrome", "Chrome"),
        ("msedge", "Edge"),
        ("firefox", "Firefox"),
        ("308046b0af4a39cb", "Firefox"),
        ("yandex", "Яндекс"),
        ("opera", "Opera"),
        ("brave", "Brave"),
        ("telegram", "Telegram"),
        ("zunemusic", "Медиаплеер"),
        ("vlc", "VLC"),
        ("yandexmusic", "Яндекс Музыка"),
        ("applemusic", "Apple Music"),
    ];
    for (k, v) in known {
        if l.contains(k) {
            return v.to_string();
        }
    }
    let base = id.rsplit(['\\', '!']).next().unwrap_or(id);
    base.trim_end_matches(".exe").trim_end_matches(".EXE").to_string()
}

/// Текущее время в единицах WinRT DateTime (100 нс с 1601 года).
fn winrt_now() -> i64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (d.as_nanos() / 100) as i64 + 116_444_736_000_000_000
}

fn read_art(props: &GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<Vec<u8>> {
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 || size > 8 << 20 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    reader.LoadAsync(size).ok()?.join().ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

fn run(st: Arc<Mutex<Media>>, rx: Receiver<Cmd>, hwnd: isize) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let notify = || unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_MEDIA, WPARAM(0), LPARAM(0));
    };
    let mgr = loop {
        match GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.join()) {
            Ok(m) => break m,
            Err(_) => std::thread::sleep(Duration::from_secs(10)),
        }
    };
    let mut last_key = String::new();
    let mut last_props = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
    let mut rev = 0u64;
    let mut own_repeat = false;
    let mut vol_at = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
    loop {
        let session = mgr.GetCurrentSession().ok();
        let aumid = session.as_ref().and_then(|s| s.SourceAppUserModelId().ok()).map(|h| h.to_string()).unwrap_or_default();
        let hints = crate::appvol::exe_hints(&aumid);
        // Команды из чёлки; громкость при перетаскивании приходит пачкой — берём последнюю.
        let mut got = rx.recv_timeout(Duration::from_millis(500));
        if let Ok(Cmd::Volume(_)) = got {
            while let Ok(next) = rx.try_recv() {
                match next {
                    Cmd::Volume(v) => got = Ok(Cmd::Volume(v)),
                    other => {
                        got = Ok(other);
                        break;
                    }
                }
            }
        }
        match got {
            Ok(Cmd::Volume(v)) => {
                crate::appvol::set(&hints, v);
                st.lock().unwrap().vol = Some(v);
                vol_at = Instant::now();
                notify();
            }
            Ok(Cmd::Repeat) => {
                if let Some(s) = &session {
                    let info = s.GetPlaybackInfo().ok();
                    let native = info.as_ref().and_then(|i| i.Controls().ok()).and_then(|c| c.IsRepeatEnabled().ok()).unwrap_or(false);
                    if native {
                        let cur = info.as_ref().and_then(|i| i.AutoRepeatMode().ok()).and_then(|r| r.Value().ok()).unwrap_or(windows::Media::MediaPlaybackAutoRepeatMode::None);
                        use windows::Media::MediaPlaybackAutoRepeatMode as R;
                        let next = if cur == R::None { R::List } else if cur == R::List { R::Track } else { R::None };
                        let _ = s.TryChangeAutoRepeatModeAsync(next).and_then(|o| o.join());
                    } else {
                        own_repeat = !own_repeat;
                        st.lock().unwrap().own_repeat = own_repeat;
                        notify();
                    }
                    last_props = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
                }
            }
            Ok(Cmd::Shuffle) => {
                if let Some(s) = &session {
                    let on = s.GetPlaybackInfo().ok().and_then(|i| i.IsShuffleActive().ok()).and_then(|r| r.Value().ok()).unwrap_or(false);
                    let _ = s.TryChangeShuffleActiveAsync(!on).and_then(|o| o.join());
                }
            }
            Ok(cmd) => {
                if let Some(s) = &session {
                    let _ = match cmd {
                        Cmd::Toggle => s.TryTogglePlayPauseAsync().and_then(|o| o.join()),
                        Cmd::Next => s.TrySkipNextAsync().and_then(|o| o.join()),
                        Cmd::Prev => s.TrySkipPreviousAsync().and_then(|o| o.join()),
                        Cmd::Repeat | Cmd::Shuffle | Cmd::Volume(_) => Ok(false),
                        Cmd::Seek(sec) => {
                            let start = s.GetTimelineProperties().and_then(|t| t.StartTime()).map(|t| t.Duration).unwrap_or(0);
                            let mut m = st.lock().unwrap();
                            m.pos = sec;
                            m.at = Some(Instant::now());
                            drop(m);
                            s.TryChangePlaybackPositionAsync(start + (sec * 1e7) as i64).and_then(|o| o.join())
                        }
                    };
                    last_props = Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now);
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let Some(s) = session else {
            let mut m = st.lock().unwrap();
            if m.present {
                *m = Media { own_repeat, ..Media::default() };
                drop(m);
                last_key.clear();
                notify();
            }
            continue;
        };

        let info = s.GetPlaybackInfo().ok();
        let playing = info.as_ref().and_then(|i| i.PlaybackStatus().ok()) == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
        let ctl = info.as_ref().and_then(|i| i.Controls().ok());
        let flag = |f: fn(&GlobalSystemMediaTransportControlsSessionPlaybackControls) -> windows::core::Result<bool>| ctl.as_ref().and_then(|c| f(c).ok()).unwrap_or(false);
        let (can_seek, can_next, can_prev) = (
            flag(GlobalSystemMediaTransportControlsSessionPlaybackControls::IsPlaybackPositionEnabled),
            flag(GlobalSystemMediaTransportControlsSessionPlaybackControls::IsNextEnabled),
            flag(GlobalSystemMediaTransportControlsSessionPlaybackControls::IsPreviousEnabled),
        );
        let (pos, dur) = match s.GetTimelineProperties() {
            Ok(t) => {
                let start = t.StartTime().map(|x| x.Duration).unwrap_or(0);
                let end = t.EndTime().map(|x| x.Duration).unwrap_or(0);
                let mut p = t.Position().map(|x| x.Duration).unwrap_or(0) - start;
                // Позиция — на момент LastUpdatedTime; если играет, добавляем прошедшее.
                if playing {
                    if let Ok(u) = t.LastUpdatedTime() {
                        if u.UniversalTime > 0 {
                            p += (winrt_now() - u.UniversalTime).max(0);
                        }
                    }
                }
                (p.max(0) as f64 / 1e7, (end - start).max(0) as f64 / 1e7)
            }
            Err(_) => (0.0, 0.0),
        };

        // Свойства трека (межпроцессный вызов) — раз в 1,5 с.
        let mut changed = false;
        let mut new_props = None;
        if last_props.elapsed() >= Duration::from_millis(1500) {
            last_props = Instant::now();
            if let Ok(p) = s.TryGetMediaPropertiesAsync().and_then(|o| o.join()) {
                let title = p.Title().map(|h| h.to_string()).unwrap_or_default();
                let artist = p.Artist().map(|h| h.to_string()).unwrap_or_default();
                let key = format!("{title}\u{1}{artist}");
                let art = if key != last_key { read_art(&p) } else { None };
                new_props = Some((title, artist, key, art));
            }
        }
        let app = app_name(&aumid);
        let repeat = if flag(GlobalSystemMediaTransportControlsSessionPlaybackControls::IsRepeatEnabled) {
            use windows::Media::MediaPlaybackAutoRepeatMode as R;
            let r = info.as_ref().and_then(|i| i.AutoRepeatMode().ok()).and_then(|r| r.Value().ok()).unwrap_or(R::None);
            Some(if r == R::Track { 1 } else if r == R::List { 2 } else { 0 })
        } else {
            None
        };
        let shuffle = flag(GlobalSystemMediaTransportControlsSessionPlaybackControls::IsShuffleEnabled)
            .then(|| info.as_ref().and_then(|i| i.IsShuffleActive().ok()).and_then(|r| r.Value().ok()).unwrap_or(false));
        // Громкость программы — раз в 2 с (её могли поменять в микшере).
        let vol = (vol_at.elapsed() >= Duration::from_secs(2)).then(|| {
            vol_at = Instant::now();
            crate::appvol::get(&hints)
        });
        // Наш повтор трека: за секунду до конца — в начало (плеер сам перешёл бы к следующему).
        if own_repeat && repeat.is_none() && playing && can_seek && dur > 3.0 && pos >= dur - 1.2 {
            let start = s.GetTimelineProperties().and_then(|t| t.StartTime()).map(|t| t.Duration).unwrap_or(0);
            let _ = s.TryChangePlaybackPositionAsync(start).and_then(|o| o.join());
            let mut m = st.lock().unwrap();
            m.pos = 0.0;
            m.at = Some(Instant::now());
            continue;
        }

        {
            let mut m = st.lock().unwrap();
            if !m.present || m.playing != playing || m.app != app || m.repeat != repeat || m.shuffle != shuffle {
                changed = true;
            }
            m.repeat = repeat;
            m.shuffle = shuffle;
            m.own_repeat = own_repeat;
            if let Some(v) = vol {
                if m.vol != v {
                    changed = true;
                }
                m.vol = v;
            }
            m.present = true;
            m.playing = playing;
            m.app = app;
            m.can_seek = can_seek && dur > 0.0;
            m.can_next = can_next;
            m.can_prev = can_prev;
            m.dur = dur;
            // Если позиция почти совпадает с расчётной, не дёргаем (иначе бегунок скачет).
            if (m.position() - pos).abs() > 1.5 || !playing {
                m.pos = pos;
                m.at = Some(Instant::now());
            }
            if let Some((title, artist, key, art)) = new_props {
                if key != last_key {
                    last_key = key;
                    rev += 1;
                    m.art_rev = rev;
                    m.art = art.map(Arc::new);
                    changed = true;
                }
                m.title = title;
                m.artist = artist;
            }
        }
        if changed {
            notify();
        }
    }
}
