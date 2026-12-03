//! Уведомления других программ на «остров» (если Windows пускает).
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds};

/// Одно уведомление: номер, программа, заголовок, текст.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub body: String,
}

/// Разрешён ли доступ к уведомлениям.
#[cfg_attr(not(test), allow(dead_code))]
pub fn access() -> Result<UserNotificationListenerAccessStatus, String> {
    let l = UserNotificationListener::Current().map_err(|e| e.to_string())?;
    l.GetAccessStatus().map_err(|e| e.to_string())
}

/// Попросить доступ (Windows может показать окно с вопросом). true — разрешено.
pub fn request() -> Result<bool, String> {
    let l = UserNotificationListener::Current().map_err(|e| e.to_string())?;
    if l.GetAccessStatus().map_err(|e| e.to_string())? == UserNotificationListenerAccessStatus::Allowed {
        return Ok(true);
    }
    let st = l.RequestAccessAsync().and_then(|op| op.join()).map_err(|e| e.to_string())?;
    Ok(st == UserNotificationListenerAccessStatus::Allowed)
}

/// Уведомления, что сейчас лежат в центре уведомлений.
pub fn current() -> Result<Vec<Note>, String> {
    let l = UserNotificationListener::Current().map_err(|e| e.to_string())?;
    let list = l.GetNotificationsAsync(NotificationKinds::Toast).and_then(|op| op.join()).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for n in list {
        let id = n.Id().unwrap_or(0);
        let app = n.AppInfo().and_then(|a| a.DisplayInfo()).and_then(|d| d.DisplayName()).map(|s| s.to_string()).unwrap_or_default();
        let mut texts = Vec::new();
        if let Ok(binding) = n.Notification().and_then(|t| t.Visual()).and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric()?)) {
            if let Ok(els) = binding.GetTextElements() {
                for e in els {
                    if let Ok(t) = e.Text() {
                        texts.push(t.to_string());
                    }
                }
            }
        }
        let title = texts.first().cloned().unwrap_or_default();
        let body = texts.get(1..).map(|r| r.join(" ")).unwrap_or_default();
        out.push(Note { id, app, title, body });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn probe_access() {
        eprintln!("notifications access: {:?}", super::access().map(|s| s.0));
        // Только количество: содержимое уведомлений — личное.
        eprintln!("notifications now: {:?}", super::current().map(|v| v.len()));
    }
}
