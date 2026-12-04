//! Громкость одной программы (как в «Микшере громкости» Windows): плеер, браузер с YouTube.
use windows::core::Interface;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

/// По AppUserModelId медиа-сессии — части имени программы (без «.exe»), чей звук это.
pub fn exe_hints(aumid: &str) -> Vec<String> {
    let l = aumid.to_lowercase();
    let known: [(&str, &[&str]); 13] = [
        ("yandexmusic", &["yandex music", "yandexmusic"]),
        ("spotify", &["spotify"]),
        ("chrome", &["chrome"]),
        ("msedge", &["msedge"]),
        ("308046b0af4a39cb", &["firefox"]),
        ("firefox", &["firefox"]),
        ("yandex", &["browser"]),
        ("opera", &["opera"]),
        ("brave", &["brave"]),
        ("telegram", &["telegram"]),
        ("zunemusic", &["microsoft.media.player", "music.ui"]),
        ("vlc", &["vlc"]),
        ("applemusic", &["applemusic", "amplibraryagent"]),
    ];
    for (k, v) in known {
        if l.contains(k) {
            return v.iter().map(|s| s.to_string()).collect();
        }
    }
    let base = l.rsplit(['\\', '!']).next().unwrap_or(&l).trim_end_matches(".exe").to_string();
    if base.is_empty() {
        Vec::new()
    } else {
        vec![base]
    }
}

fn matches(pid: u32, hints: &[String]) -> bool {
    let Some(exe) = crate::tools::exe_name(pid) else { return false };
    let e = exe.to_lowercase();
    let e = e.trim_end_matches(".exe");
    hints.iter().any(|h| e == h || e.contains(h.as_str()))
}

/// Громкости всех звуковых сессий этой программы на устройстве вывода по умолчанию.
fn volumes(hints: &[String]) -> Vec<ISimpleAudioVolume> {
    let mut out = Vec::new();
    if hints.is_empty() {
        return out;
    }
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return out };
        let Ok(dev) = en.GetDefaultAudioEndpoint(eRender, eMultimedia) else { return out };
        let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return out };
        let Ok(list) = mgr.GetSessionEnumerator() else { return out };
        let n = list.GetCount().unwrap_or(0);
        for i in 0..n {
            let Ok(ctl) = list.GetSession(i) else { continue };
            let Ok(c2) = ctl.cast::<IAudioSessionControl2>() else { continue };
            let pid = c2.GetProcessId().unwrap_or(0);
            if pid == 0 || !matches(pid, hints) {
                continue;
            }
            if let Ok(v) = ctl.cast::<ISimpleAudioVolume>() {
                out.push(v);
            }
        }
    }
    out
}

/// Громкость программы 0..1 (самая громкая из её сессий); None — звука от неё не нашли.
pub fn get(hints: &[String]) -> Option<f32> {
    volumes(hints).iter().filter_map(|v| unsafe { v.GetMasterVolume() }.ok()).reduce(f32::max)
}

pub fn set(hints: &[String], level: f32) -> bool {
    let list = volumes(hints);
    for v in &list {
        unsafe {
            let _ = v.SetMasterVolume(level.clamp(0.0, 1.0), std::ptr::null());
        }
    }
    !list.is_empty()
}

#[cfg(test)]
mod tests {
    #[test]
    fn hints() {
        assert_eq!(super::exe_hints("Spotify.exe"), vec!["spotify"]);
        assert_eq!(super::exe_hints("308046B0AF4A39CB"), vec!["firefox"]);
        assert_eq!(super::exe_hints("C:\\Apps\\foobar2000.exe"), vec!["foobar2000"]);
        assert!(super::exe_hints("").is_empty());
    }
}
