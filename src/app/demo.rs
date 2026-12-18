//! Invented data for screenshots and tests (`--demo` in a private data folder). Every text is made up and the
//! pictures are generated; nothing comes from a real clipboard.

use crate::clip;
use crate::i18n::Lang;
use crate::store::{Kind, NewItem, Store};

fn text(t: &str) -> NewItem {
    NewItem { kind: Kind::Text, text: t.into(), ..Default::default() }
}

/// A generated picture: a diagonal gradient with a few discs, so the thumbnail is recognisable.
pub fn picture(w: u32, h: u32, hue: f32) -> NewItem {
    let mut rgba = vec![255u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let t = (x as f32 / w as f32 + y as f32 / h as f32) / 2.0;
            let (mut r, mut g, mut b) = (40.0 + 150.0 * t, 70.0 + 90.0 * (1.0 - t) + hue * 40.0, 120.0 + 100.0 * (1.0 - t));
            for (cx, cy, rad, c) in [(0.28, 0.45, 0.2, (240.0, 200.0, 120.0)), (0.7, 0.62, 0.14, (250.0, 250.0, 250.0)), (0.55, 0.25, 0.08, (210.0, 110.0, 90.0))] {
                let (dx, dy) = (x as f32 / w as f32 - cx, (y as f32 / w as f32) - cy * h as f32 / w as f32);
                if (dx * dx + dy * dy).sqrt() < rad {
                    (r, g, b) = c;
                }
            }
            let o = ((y * w + x) * 4) as usize;
            rgba[o..o + 3].copy_from_slice(&[r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8]);
        }
    }
    NewItem { kind: Kind::Image, png: clip::encode_png(w, h, &rgba), thumb: clip::thumbnail(w, h, &rgba), w, h, ..Default::default() }
}

/// Fills an empty store: a history of 14 items, three folders and a few saved items.
pub fn fill(store: &mut Store, lang: Lang, now: i64) {
    let min = 60_000;
    let t = |en: &'static str, ru: &'static str, uk: &'static str| lang.pick(en, ru, uk);
    let history: Vec<(i64, NewItem)> = vec![
        (3 * 24 * 60, text(t("Invoice 2026-0412 is paid, the receipt is attached to the thread", "Счёт 2026-0412 оплачен, квитанция во вложении к письму", "Рахунок 2026-0412 оплачено, квитанція у вкладенні до листа"))),
        (200, text("221B Baker Street, London NW1 6XE")),
        (130, NewItem { kind: Kind::Files, files: vec!["C:\\Users\\demo\\Documents\\Quarterly report.pdf".into(), "C:\\Users\\demo\\Documents\\Budget 2027.xlsx".into()], ..Default::default() }),
        (95, text("TRK-4821-9937-AB")),
        (70, picture(1280, 720, 0.2)),
        (55, text("fn main() {\n    println!(\"Hello, clipboard!\");\n}")),
        (41, text(t("Remind me to call the dentist on Friday morning and move the standup to 10:30", "Напомнить позвонить стоматологу в пятницу утром и перенести стендап на 10:30", "Нагадати зателефонувати стоматологу в п'ятницю зранку й перенести стендап на 10:30"))),
        (30, text("https://example.com/docs/getting-started#installation")),
        (22, picture(900, 900, 0.8)),
        (14, NewItem { kind: Kind::Files, files: vec!["C:\\Users\\demo\\Pictures\\holiday.png".into()], ..Default::default() }),
        (9, text(t("Thanks for the quick reply! I will send the updated draft by the end of the day.", "Спасибо за быстрый ответ! Пришлю обновлённый черновик до конца дня.", "Дякую за швидку відповідь! Надішлю оновлений чернетку до кінця дня."))),
        (5, text("+1 (555) 010-4477")),
        (2, picture(1920, 1080, 0.5)),
        (0, text(t("Meeting notes: ship the beta on Thursday, ask Dana about the new icons", "Заметки со встречи: выпустить бету в четверг, спросить Дану про новые иконки", "Нотатки зі зустрічі: випустити бету в четвер, запитати Дану про нові іконки"))),
    ];
    for (ago, item) in history {
        store.add(now - ago * min, item, 1000, 0);
    }
    let Some(general) = store.folder_new(crate::strings::TABLE.get(lang).folder_default) else { return };
    let Some(work) = store.folder_new(t("Work", "Работа", "Робота")) else { return };
    let Some(personal) = store.folder_new(t("Personal", "Личное", "Особисте")) else { return };
    let pick = |store: &Store, needle: &str| store.items.iter().find(|e| e.text.contains(needle) || e.files.iter().any(|f| f.contains(needle))).map(|e| e.id);
    for (needle, folder, name) in [
        ("221B", general, t("Office address", "Адрес офиса", "Адреса офісу")),
        ("TRK-", personal, t("Parcel tracking number", "Номер отслеживания посылки", "Номер відстеження посилки")),
        ("Hello, clipboard", work, t("Rust hello world", "Rust: привет, мир", "Rust: привіт, світе")),
        ("+1 (555)", personal, t("Dentist", "Стоматолог", "Стоматолог")),
        ("example.com", work, t("Install guide", "Руководство по установке", "Посібник зі встановлення")),
        ("Quarterly", work, t("Quarterly files", "Квартальные файлы", "Квартальні файли")),
    ] {
        if let Some(id) = pick(store, needle) {
            store.save_item(id, folder, name);
        }
    }
    if let Some(id) = store.items.iter().find(|e| e.kind == Kind::Image && e.w == 1280).map(|e| e.id) {
        store.save_item(id, general, "");
    }
}
