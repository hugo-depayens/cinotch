use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// «2026-11-30T08:54:11Z» → секунды Unix.
pub fn parse_iso(s: &str) -> Option<i64> {
    let n = |a: usize, l: usize| -> Option<i64> { s.get(a..a + l)?.parse().ok() };
    let (y, mo, d) = (n(0, 4)?, n(5, 2)?, n(8, 2)?);
    let (h, mi, se) = (n(11, 2)?, n(14, 2)?, n(17, 2)?);
    let mut off = 0;
    let rest = s.get(19..).unwrap_or("").trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if rest.len() >= 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        off = sign * (rest.get(1..3)?.parse::<i64>().ok()? * 3600 + rest.get(4..6)?.parse::<i64>().ok()? * 60);
    }
    Some(days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + se - off)
}

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// День от эпохи → (год, месяц 1..12, число).
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

/// Сдвиг местного времени от UTC, секунды.
pub fn tz_offset() -> i64 {
    unsafe {
        let (l, u) = (GetLocalTime(), GetSystemTime());
        let secs = |t: windows::Win32::Foundation::SYSTEMTIME| days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86400 + t.wHour as i64 * 3600 + t.wMinute as i64 * 60;
        secs(l) - secs(u)
    }
}

/// «18:40», а если не сегодня — «пн 09:00» (по местному времени).
pub fn clock(unix: i64, now: i64, off: i64) -> String {
    let (t, n) = (unix + off, now + off);
    let hm = format!("{:02}:{:02}", t.rem_euclid(86400) / 3600, t.rem_euclid(86400) % 3600 / 60);
    if t.div_euclid(86400) == n.div_euclid(86400) {
        hm
    } else {
        let wd = (t.div_euclid(86400) + 3).rem_euclid(7) as usize;
        format!("{} {hm}", ["пн", "вт", "ср", "чт", "пт", "сб", "вс"][wd])
    }
}

/// 18.42 → «18,4».
pub fn dec1(x: f64) -> String {
    let s = format!("{x:.1}");
    if crate::i18n::en() { s } else { s.replace('.', ",") }
}

pub const MONTHS: [&str; 12] = ["янв", "фев", "мар", "апр", "май", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"];

pub fn plural<'a>(n: i64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    if crate::i18n::en() {
        return if n.abs() == 1 { one } else { many };
    }
    let (n10, n100) = (n.abs() % 10, n.abs() % 100);
    if n10 == 1 && n100 != 11 {
        one
    } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
        few
    } else {
        many
    }
}

/// Короткое «сколько прошло»: сейчас, 5 мин, 3 ч, 2 дн.
pub fn ago(secs: i64) -> String {
    let s = secs.max(0);
    if s < 45 {
        "сейчас".into()
    } else if s < 3600 {
        format!("{} мин", ((s + 30) / 60).max(1))
    } else if s < 86400 {
        format!("{} ч", s / 3600)
    } else {
        format!("{} дн", s / 86400)
    }
}

/// Длительность прогона: 0:42, 12:05, 1:02:03.
pub fn dur(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// 12345 → «12 345» (узкий неразрывный пробел).
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{202F}');
        }
        out.push(ch);
    }
    out
}

pub fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_and_back() {
        let t = parse_iso("2026-11-30T08:54:11Z").unwrap();
        assert_eq!(civil_from_days(t / 86400), (2026, 11, 30));
        assert_eq!(t % 86400, 8 * 3600 + 54 * 60 + 11);
        assert_eq!(parse_iso("2026-11-30T13:54:11+05:00"), Some(t));
    }

    #[test]
    fn words() {
        assert_eq!(plural(1, "день", "дня", "дней"), "день");
        assert_eq!(plural(3, "день", "дня", "дней"), "дня");
        assert_eq!(plural(11, "день", "дня", "дней"), "дней");
        assert_eq!(group(1234567), "1\u{202F}234\u{202F}567");
        assert_eq!(dur(102), "1:42");
        assert_eq!(ago(10), "сейчас");
    }
}

/// «34 МБ», «1,2 ГБ».
pub fn bytes(n: u64) -> String {
    let f = n as f64;
    if f >= 1_073_741_824.0 {
        format!("{} ГБ", dec1(f / 1_073_741_824.0))
    } else if f >= 1_048_576.0 {
        format!("{} МБ", (f / 1_048_576.0).round())
    } else {
        format!("{} КБ", (f / 1024.0).round().max(1.0))
    }
}
