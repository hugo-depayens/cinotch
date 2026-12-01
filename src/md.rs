//! Разбор ответа Claude (Markdown) на блоки для красивого вывода: абзацы, заголовки, списки,
//! блоки кода, таблицы, цитаты и плашки действий («создал папку», «записал файл»).
//! Только разбор, без рисования — рисует `gfx`.

/// Плашка действия Claude в тексте ответа: строка `⟦ok|…⟧` или `⟦err|…⟧`.
pub const TOOL_OPEN: char = '\u{27E6}';
pub const TOOL_CLOSE: char = '\u{27E7}';

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Para,
    Head(u8),
    /// Пункт списка: уровень вложенности и метка («•» или «2.»).
    Bullet(u8, String),
    Code,
    Table,
    Quote,
    Rule,
    Tool(bool),
    /// Вопрос в разговоре (пузырь справа).
    Question,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    Bold,
    Italic,
    Code,
    Link,
}

/// Оформленный кусок: начало и длина в UTF-16 (так считает DirectWrite).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub start: u32,
    pub len: u32,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    pub text: String,
    pub spans: Vec<Span>,
}

fn block(kind: Kind, src: &str) -> Block {
    let (text, spans) = inline(src);
    Block { kind, text, spans }
}

fn raw(kind: Kind, text: String) -> Block {
    Block { kind, text, spans: Vec::new() }
}

pub fn parse(md: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    let mut table: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            out.push(block(Kind::Para, &para.join("\n")));
            para.clear();
        }
    };
    let flush_table = |table: &mut Vec<&str>, out: &mut Vec<Block>| {
        if !table.is_empty() {
            let rows: Vec<String> = table.iter().filter(|l| !is_table_rule(l)).map(|l| table_row(l)).collect();
            out.push(raw(Kind::Table, rows.join("\n")));
            table.clear();
        }
    };
    for line in md.lines() {
        let t = line.trim();
        if let Some(c) = code.as_mut() {
            if t.starts_with("```") {
                out.push(raw(Kind::Code, c.join("\n")));
                code = None;
            } else {
                c.push(line.trim_end());
            }
            continue;
        }
        if t.starts_with('|') {
            flush(&mut para, &mut out);
            table.push(t);
            continue;
        }
        flush_table(&mut table, &mut out);
        if t.starts_with("```") {
            flush(&mut para, &mut out);
            code = Some(Vec::new());
            continue;
        }
        if t.is_empty() {
            flush(&mut para, &mut out);
            continue;
        }
        if t.starts_with(TOOL_OPEN) {
            flush(&mut para, &mut out);
            let inner = t.trim_start_matches(TOOL_OPEN).trim_end_matches(TOOL_CLOSE);
            match inner.split_once('|') {
                Some(("q", rest)) => out.push(raw(Kind::Question, rest.to_string())),
                Some(("err", rest)) => out.push(raw(Kind::Tool(false), rest.to_string())),
                Some((_, rest)) => out.push(raw(Kind::Tool(true), rest.to_string())),
                None => out.push(raw(Kind::Tool(true), inner.to_string())),
            }
            continue;
        }
        if t == "---" || t == "***" || t == "___" {
            flush(&mut para, &mut out);
            out.push(raw(Kind::Rule, String::new()));
            continue;
        }
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            flush(&mut para, &mut out);
            out.push(block(Kind::Head(hashes as u8), t[hashes..].trim()));
            continue;
        }
        if let Some(rest) = t.strip_prefix('>') {
            flush(&mut para, &mut out);
            out.push(block(Kind::Quote, rest.trim()));
            continue;
        }
        if let Some((marker, rest)) = bullet(t) {
            flush(&mut para, &mut out);
            let indent = (line.len() - line.trim_start().len()) / 2;
            out.push(block(Kind::Bullet(indent.min(3) as u8, marker), rest));
            continue;
        }
        para.push(t);
    }
    if let Some(c) = code {
        out.push(raw(Kind::Code, c.join("\n")));
    }
    flush_table(&mut table, &mut out);
    flush(&mut para, &mut out);
    out
}

fn bullet(t: &str) -> Option<(String, &str)> {
    for m in ["- ", "* ", "• ", "+ "] {
        if let Some(rest) = t.strip_prefix(m) {
            return Some(("•".into(), rest));
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 4 {
        let rest = &t[digits..];
        if rest.starts_with(". ") || rest.starts_with(") ") {
            return Some((format!("{}.", &t[..digits]), &rest[2..]));
        }
    }
    None
}

fn is_table_rule(l: &str) -> bool {
    l.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn table_row(l: &str) -> String {
    let cells: Vec<String> = l.trim_matches('|').split('|').map(|c| inline(c.trim()).0).collect();
    cells.join("  │  ")
}

/// Ищет закрывающий разделитель `pat` в `chars` начиная с `from`.
fn find(chars: &[char], from: usize, pat: &[char]) -> Option<usize> {
    (from..chars.len().saturating_sub(pat.len() - 1)).find(|&i| chars[i..i + pat.len()] == *pat)
}

fn push_inner(inner: &str, style: Style, out: &mut String, spans: &mut Vec<Span>, pos: &mut u32) {
    let (t, sub) = if style == Style::Code { (inner.to_string(), Vec::new()) } else { inline(inner) };
    let start = *pos;
    for sp in sub {
        spans.push(Span { start: start + sp.start, ..sp });
    }
    let len: u32 = t.encode_utf16().count() as u32;
    out.push_str(&t);
    *pos += len;
    spans.push(Span { start, len, style });
}

/// Строка с пометками → чистый текст и оформленные куски.
pub fn inline(s: &str) -> (String, Vec<Span>) {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut spans = Vec::new();
    let mut pos: u32 = 0;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            if let Some(j) = find(&chars, i + 1, &['`']) {
                let inner: String = chars[i + 1..j].iter().collect();
                push_inner(&inner, Style::Code, &mut out, &mut spans, &mut pos);
                i = j + 1;
                continue;
            }
        }
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            if let Some(j) = find(&chars, i + 2, &['*', '*']) {
                if j > i + 2 {
                    let inner: String = chars[i + 2..j].iter().collect();
                    push_inner(&inner, Style::Bold, &mut out, &mut spans, &mut pos);
                    i = j + 2;
                    continue;
                }
            }
        }
        if c == '*' && chars.get(i + 1).is_some_and(|n| !n.is_whitespace() && *n != '*') {
            if let Some(j) = find(&chars, i + 1, &['*']) {
                let inner: String = chars[i + 1..j].iter().collect();
                push_inner(&inner, Style::Italic, &mut out, &mut spans, &mut pos);
                i = j + 1;
                continue;
            }
        }
        if c == '[' {
            if let Some(j) = find(&chars, i + 1, &[']', '(']) {
                if let Some(k) = find(&chars, j + 2, &[')']) {
                    let inner: String = chars[i + 1..j].iter().collect();
                    push_inner(&inner, Style::Link, &mut out, &mut spans, &mut pos);
                    i = k + 1;
                    continue;
                }
            }
        }
        out.push(c);
        pos += c.len_utf16() as u32;
        i += 1;
    }
    (out, spans)
}

/// Текст ответа для «Копировать»: без служебных скобок у плашек действий.
pub fn for_copy(md: &str) -> String {
    md.lines()
        .map(|l| {
            let t = l.trim();
            if t.starts_with(TOOL_OPEN) {
                let inner = t.trim_start_matches(TOOL_OPEN).trim_end_matches(TOOL_CLOSE);
                match inner.split_once('|') {
                    Some(("err", r)) => format!("✗ {r}"),
                    Some((_, r)) => format!("✓ {r}"),
                    None => inner.to_string(),
                }
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_styles() {
        let (t, s) = inline("Это **жирный** и `код`, а *тут* [ссылка](https://x.y).");
        assert_eq!(t, "Это жирный и код, а тут ссылка.");
        assert_eq!(s.iter().map(|x| x.style).collect::<Vec<_>>(), vec![Style::Bold, Style::Code, Style::Italic, Style::Link]);
        assert_eq!(s[0], Span { start: 4, len: 6, style: Style::Bold });
    }

    #[test]
    fn blocks() {
        let b = parse("# Заголовок\nтекст\nещё\n\n- раз\n  - два\n1. три\n```rust\nlet x = 1;\n```\n⟦ok|Папка: ~/Desktop/a⟧\n| a | b |\n|---|---|\n| 1 | 2 |");
        let kinds: Vec<Kind> = b.iter().map(|x| x.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![Kind::Head(1), Kind::Para, Kind::Bullet(0, "•".into()), Kind::Bullet(1, "•".into()), Kind::Bullet(0, "1.".into()), Kind::Code, Kind::Tool(true), Kind::Table]
        );
        assert_eq!(b[1].text, "текст\nещё");
        assert_eq!(b[5].text, "let x = 1;");
        assert_eq!(b[7].text, "a  │  b\n1  │  2");
    }

    #[test]
    fn unclosed_markers_stay() {
        let (t, s) = inline("2 * 3 = 6, a_b и **не закрыто");
        assert_eq!(t, "2 * 3 = 6, a_b и **не закрыто");
        assert!(s.is_empty());
    }
}
