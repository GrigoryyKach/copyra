//! Text for times, sizes and counts in the three languages.

use crate::i18n::{plural, Lang};
use crate::store::{Entry, Kind};
use crate::strings;
use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};

pub fn local(ms: i64) -> DateTime<Local> {
    Local.timestamp_millis_opt(ms).single().unwrap_or_else(Local::now)
}

fn month_short(lang: Lang, m: u32) -> &'static str {
    let en = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let ru = ["янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"];
    let uk = ["січ", "лют", "бер", "кві", "тра", "чер", "лип", "сер", "вер", "жов", "лис", "гру"];
    let i = (m as usize).saturating_sub(1).min(11);
    match lang {
        Lang::En => en[i],
        Lang::Ru => ru[i],
        Lang::Uk => uk[i],
    }
}

/// "just now", "5 min ago", "14:05", "yesterday, 14:05", "27 Nov, 14:05" (with the year when it is not this one).
pub fn when(at_ms: i64, now_ms: i64, lang: Lang) -> String {
    let t = strings::TABLE.get(lang);
    let (a, n) = (local(at_ms), local(now_ms));
    let secs = (now_ms - at_ms) / 1000;
    if (0..60).contains(&secs) {
        return t.just_now.to_string();
    }
    if (60..3600).contains(&secs) {
        return t.min_ago.replace("{n}", &(secs / 60).to_string());
    }
    let time = format!("{:02}:{:02}", a.hour(), a.minute());
    match (n.date_naive() - a.date_naive()).num_days() {
        0 => time,
        1 => format!("{}, {time}", t.yesterday),
        _ if a.year() == n.year() => format!("{} {}, {time}", a.day(), month_short(lang, a.month())),
        _ => format!("{} {} {}, {time}", a.day(), month_short(lang, a.month()), a.year()),
    }
}

/// "812 B", "3.4 KB", "1.2 MB".
pub fn bytes(n: u64, lang: Lang) -> String {
    let t = strings::TABLE.get(lang);
    match n {
        0..=1023 => format!("{n} {}", t.unit_b),
        1024..=1_048_575 => format!("{:.1} {}", n as f64 / 1024.0, t.unit_kb),
        _ => format!("{:.1} {}", n as f64 / 1_048_576.0, t.unit_mb),
    }
}

/// The second line of a row: size or dimensions or file count.
pub fn detail(e: &Entry, lang: Lang) -> String {
    let t = strings::TABLE.get(lang);
    match e.kind {
        Kind::Text if e.long => bytes(e.size, lang),
        Kind::Text => plural(lang, e.text.chars().count(), &[t.chars_1, t.chars_2, t.chars_5]),
        Kind::Image => format!("{}  ·  {} × {}  ·  {}", t.kind_image, e.w, e.h, bytes(e.size, lang)),
        Kind::Files => plural(lang, e.files.len(), &[t.files_1, t.files_2, t.files_5]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times_in_three_languages() {
        let now = Local.with_ymd_and_hms(2026, 11, 25, 14, 0, 0).unwrap().timestamp_millis();
        let at = |d: u32, h: u32, m: u32| Local.with_ymd_and_hms(2026, 11, d, h, m, 0).unwrap().timestamp_millis();
        assert_eq!(when(now - 5000, now, Lang::En), "just now");
        assert_eq!(when(now - 5 * 60_000, now, Lang::En), "5 min ago");
        assert_eq!(when(now - 5 * 60_000, now, Lang::Ru), "5 мин назад");
        assert_eq!(when(at(25, 9, 5), now, Lang::En), "09:05");
        assert_eq!(when(at(24, 23, 40), now, Lang::Uk), "учора, 23:40");
        assert_eq!(when(at(20, 10, 0), now, Lang::Ru), "20 ноя, 10:00");
        let old = Local.with_ymd_and_hms(2025, 3, 2, 8, 0, 0).unwrap().timestamp_millis();
        assert_eq!(when(old, now, Lang::En), "2 Mar 2025, 08:00");
    }

    #[test]
    fn sizes_and_details() {
        assert_eq!(bytes(812, Lang::En), "812 B");
        assert_eq!(bytes(3500, Lang::En), "3.4 KB");
        assert_eq!(bytes(5 << 20, Lang::Ru), "5.0 МБ");
        let img = Entry { kind: Kind::Image, w: 1920, h: 1080, size: 2048, ..Default::default() };
        assert_eq!(detail(&img, Lang::En), "Image  ·  1920 × 1080  ·  2.0 KB");
        let files = Entry { kind: Kind::Files, files: vec!["a".into(); 3], ..Default::default() };
        assert_eq!(detail(&files, Lang::Ru), "3 файла");
        let text = Entry { text: "привет".into(), ..Default::default() };
        assert_eq!(detail(&text, Lang::Uk), "6 символів");
    }
}
