//! «Карман»: полка (файлы, текст, ссылки, которые бросили в чёлку) и задачи. Всё хранится локально
//! в %APPDATA%\CiNotch\pocket.json; файлы на полке — ссылки на место, сами файлы не копируются.
use crate::util::now;
use serde_json::{json, Value};

pub const SHELF_MAX: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub text: String,
    pub done: bool,
    pub at: i64,
    /// Когда отметили сделанной (сделанные исчезают через сутки).
    pub done_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    File,
    Text,
    Link,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    /// Путь, текст или адрес.
    pub value: String,
    pub at: i64,
}

impl Item {
    pub fn title(&self) -> String {
        match self.kind {
            Kind::File => std::path::Path::new(&self.value).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| self.value.clone()),
            Kind::Link => crate::health::name_of(&self.value),
            Kind::Text => crate::util::first_line(&self.value),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pocket {
    pub tasks: Vec<Task>,
    pub shelf: Vec<Item>,
}

fn path() -> std::path::PathBuf {
    crate::conf::dir().join("pocket.json")
}

/// Текст или ссылка: ссылка — если одно «слово» и начинается с http(s)://.
pub fn classify(text: &str) -> Kind {
    let t = text.trim();
    if (t.starts_with("http://") || t.starts_with("https://")) && !t.contains(char::is_whitespace) {
        Kind::Link
    } else {
        Kind::Text
    }
}

impl Pocket {
    pub fn load() -> Pocket {
        let v: Value = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let t = now();
        let tasks = v["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| {
                Some(Task {
                    text: x["text"].as_str()?.to_string(),
                    done: x["done"].as_bool().unwrap_or(false),
                    at: x["at"].as_i64().unwrap_or(t),
                    done_at: x["done_at"].as_i64().unwrap_or(0),
                })
            })
            .filter(|x| !x.done || t - x.done_at < 86400)
            .collect();
        let shelf = v["shelf"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| {
                let kind = match x["kind"].as_str()? {
                    "file" => Kind::File,
                    "link" => Kind::Link,
                    _ => Kind::Text,
                };
                Some(Item { kind, value: x["value"].as_str()?.to_string(), at: x["at"].as_i64().unwrap_or(t) })
            })
            .take(SHELF_MAX)
            .collect();
        Pocket { tasks, shelf }
    }

    pub fn save(&self) {
        let kind = |k: Kind| match k {
            Kind::File => "file",
            Kind::Link => "link",
            Kind::Text => "text",
        };
        let v = json!({
            "tasks": self.tasks.iter().map(|t| json!({ "text": t.text, "done": t.done, "at": t.at, "done_at": t.done_at })).collect::<Vec<_>>(),
            "shelf": self.shelf.iter().map(|i| json!({ "kind": kind(i.kind), "value": i.value, "at": i.at })).collect::<Vec<_>>(),
        });
        let _ = std::fs::create_dir_all(crate::conf::dir());
        if let Ok(s) = serde_json::to_string_pretty(&v) {
            let _ = std::fs::write(path(), s);
        }
    }

    /// Положить на полку (свежее — первым; повтор поднимается наверх).
    pub fn put(&mut self, kind: Kind, value: String) {
        let value = if kind == Kind::File { value } else { value.trim().to_string() };
        if value.is_empty() {
            return;
        }
        self.shelf.retain(|i| i.value != value);
        self.shelf.insert(0, Item { kind, value, at: now() });
        self.shelf.truncate(SHELF_MAX);
    }

    pub fn add_task(&mut self, text: &str) {
        let t = text.trim();
        if !t.is_empty() {
            self.tasks.insert(0, Task { text: t.to_string(), done: false, at: now(), done_at: 0 });
        }
    }

    pub fn toggle_task(&mut self, i: usize) {
        if let Some(t) = self.tasks.get_mut(i) {
            t.done = !t.done;
            t.done_at = if t.done { now() } else { 0 };
        }
        // Открытые — сверху, сделанные — вниз.
        self.tasks.sort_by_key(|t| t.done);
    }

    pub fn open_tasks(&self) -> usize {
        self.tasks.iter().filter(|t| !t.done).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_and_tasks() {
        let mut p = Pocket::default();
        p.put(Kind::Text, " привет ".into());
        p.put(Kind::Link, "https://example.com/a".into());
        p.put(Kind::Text, "привет".into());
        assert_eq!(p.shelf.len(), 2);
        assert_eq!(p.shelf[0].value, "привет");
        assert_eq!(p.shelf[1].title(), "example.com");
        for i in 0..20 {
            p.put(Kind::Text, format!("{i}"));
        }
        assert_eq!(p.shelf.len(), SHELF_MAX);
        p.add_task("купить бумагу");
        p.add_task("позвонить");
        p.toggle_task(0);
        assert_eq!(p.tasks[0].text, "купить бумагу");
        assert_eq!(p.open_tasks(), 1);
        assert_eq!(classify("https://x.y/z"), Kind::Link);
        assert_eq!(classify("see https://x.y"), Kind::Text);
    }
}
