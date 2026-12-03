//! Установка без установщика: exe сам копирует себя в %LOCALAPPDATA%\Programs\CiNotch,
//! делает ярлыки на рабочем столе и в «Пуске» и включает автозапуск. `--uninstall` всё убирает.
use crate::util::wide_z;
use std::path::{Path, PathBuf};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{IShellLinkW, SHGetKnownFolderPath, ShellLink, FOLDERID_Desktop, FOLDERID_Programs, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO};

pub fn home_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    base.join("Programs").join("CiNotch")
}

pub fn installed_exe() -> PathBuf {
    home_dir().join("ci-notch.exe")
}

/// Запущены ли мы уже из места установки.
pub fn is_installed_copy() -> bool {
    let me = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let there = installed_exe().canonicalize().ok();
    me.is_some() && me == there
}

pub fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn shortcut(at: &Path, target: &Path) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target.as_os_str()))?;
        if let Some(dir) = target.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
        }
        link.SetIconLocation(&HSTRING::from(target.as_os_str()), 0)?;
        link.SetDescription(w!("CiNotch — CI/CD, музыка и Claude под камерой"))?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(at.as_os_str()), true)
    }
}

fn shortcut_paths() -> Vec<PathBuf> {
    [known(&FOLDERID_Desktop), known(&FOLDERID_Programs)].into_iter().flatten().map(|d| d.join("CiNotch.lnk")).collect()
}

/// Скопировать себя на место, ярлыки, автозапуск. Возвращает путь установленной копии.
pub fn install() -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dst = installed_exe();
    std::fs::create_dir_all(home_dir()).map_err(|e| format!("папка: {e}"))?;
    if !is_installed_copy() {
        // Старая копия может работать — её exe можно переименовать, но не перезаписать.
        if dst.exists() {
            let old = dst.with_extension("old.exe");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&dst, &old);
        }
        std::fs::copy(&me, &dst).map_err(|e| format!("копирование: {e}"))?;
    }
    for lnk in shortcut_paths() {
        let _ = shortcut(&lnk, &dst);
    }
    let (mut cfg, _) = crate::conf::load();
    cfg.autostart = true;
    crate::conf::save(&cfg);
    crate::conf::set_autostart_path(&dst, true);
    Ok(dst)
}

pub fn uninstall() {
    crate::conf::set_autostart_path(&installed_exe(), false);
    // Хуки Claude Code (если подключали) — убрать, чужие настройки не трогаются.
    let _ = crate::hooks::uninstall_at(&crate::hooks::settings_path());
    for lnk in shortcut_paths() {
        let _ = std::fs::remove_file(lnk);
    }
    let _ = std::fs::remove_dir_all(crate::conf::dir());
    // Свой exe удалить нельзя, пока он работает, — поручаем это cmd после выхода.
    let dir = home_dir();
    let cmd = format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
    let _ = std::process::Command::new("cmd").args(["/c", &cmd]).spawn_hidden();
    message("CiNotch удалён: программа, ярлыки, автозапуск и настройки.", false);
}

trait SpawnHidden {
    fn spawn_hidden(&mut self) -> std::io::Result<std::process::Child>;
}

impl SpawnHidden for std::process::Command {
    fn spawn_hidden(&mut self) -> std::io::Result<std::process::Child> {
        use std::os::windows::process::CommandExt;
        self.creation_flags(0x0800_0000).spawn()
    }
}

pub fn message(text: &str, ask: bool) -> bool {
    let t = wide_z(&crate::i18n::tr(text));
    unsafe {
        let style = if ask { MB_YESNO | MB_ICONQUESTION } else { MB_OK | MB_ICONINFORMATION };
        MessageBoxW(None, PCWSTR(t.as_ptr()), w!("CiNotch"), style) == IDYES
    }
}

/// Первый запуск не из места установки: предложить установиться. true — установились и запустили установленную копию.
pub fn offer() -> bool {
    if is_installed_copy() || installed_exe().exists() {
        return false;
    }
    let q = "Установить CiNotch?\n\nПрограмма скопируется в вашу папку программ, появятся ярлыки на рабочем столе и в «Пуске», включится запуск вместе с Windows.\n\n«Нет» — просто запустить отсюда.";
    if !message(q, true) {
        return false;
    }
    match install() {
        Ok(dst) => std::process::Command::new(dst).spawn().is_ok(),
        Err(e) => {
            message(&format!("Не получилось установить: {e}"), false);
            false
        }
    }
}
