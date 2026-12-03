//! Обновление из релизов GitHub: скачать новую версию, сверить SHA-256, подменить файл, перезапуститься.
use crate::bg::REPO;
use crate::http::Http;
use std::path::{Path, PathBuf};
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

pub fn sha256_hex(data: &[u8]) -> Option<String> {
    let mut out = [0u8; 32];
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    st.is_ok().then(|| out.iter().map(|b| format!("{b:02x}")).collect())
}

/// Скачать версию `ver` и проверить по файлу `.sha256` из того же релиза.
pub fn download(ver: &str) -> Result<Vec<u8>, String> {
    let h = Http::new().ok_or("нет связи")?;
    let base = format!("https://github.com/{REPO}/releases/download/v{ver}/");
    let sum = h.get(&format!("{base}ci-notch.exe.sha256"), &[]).map_err(|e| e.to_string())?;
    if sum.status != 200 {
        return Err("в релизе нет контрольной суммы".into());
    }
    let want: String = String::from_utf8_lossy(&sum.body).chars().filter(|c| c.is_ascii_hexdigit()).take(64).collect::<String>().to_lowercase();
    if want.len() != 64 {
        return Err("контрольная сумма не читается".into());
    }
    let exe = h.get(&format!("{base}ci-notch.exe"), &[]).map_err(|e| e.to_string())?;
    if exe.status != 200 || !exe.body.starts_with(b"MZ") {
        return Err("файл не скачался".into());
    }
    if sha256_hex(&exe.body).as_deref() != Some(want.as_str()) {
        return Err("файл повреждён: сумма не сошлась".into());
    }
    Ok(exe.body)
}

fn old_path(target: &Path) -> PathBuf {
    target.with_file_name("ci-notch.old.exe")
}

/// Положить новую версию на место `target`. Запущенный файл Windows разрешает переименовать —
/// старый уходит в `ci-notch.old.exe` (удалится при следующем запуске).
pub fn swap(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let fresh = target.with_file_name("ci-notch.new.exe");
    std::fs::write(&fresh, bytes).map_err(|e| format!("не записать: {e}"))?;
    let old = old_path(target);
    let _ = std::fs::remove_file(&old);
    if target.exists() {
        std::fs::rename(target, &old).map_err(|e| format!("не подвинуть старую версию: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&fresh, target) {
        let _ = std::fs::rename(&old, target);
        return Err(format!("не поставить новую версию: {e}"));
    }
    Ok(())
}

/// Убрать файл прошлой версии после обновления.
pub fn cleanup(target: &Path) {
    let _ = std::fs::remove_file(old_path(target));
    let _ = std::fs::remove_file(target.with_file_name("ci-notch.new.exe"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash() {
        assert_eq!(sha256_hex(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn swap_files() {
        let dir = std::env::temp_dir().join(format!("cinotch-swap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("ci-notch.exe");
        std::fs::write(&target, b"MZ old").unwrap();
        swap(&target, b"MZ new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"MZ new");
        assert_eq!(std::fs::read(dir.join("ci-notch.old.exe")).unwrap(), b"MZ old");
        // Второе обновление подряд: старый «old» заменяется.
        swap(&target, b"MZ newer").unwrap();
        assert_eq!(std::fs::read(dir.join("ci-notch.old.exe")).unwrap(), b"MZ new");
        cleanup(&target);
        assert!(!dir.join("ci-notch.old.exe").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
