//! All interface text, in English, Russian and Ukrainian. One row per string: `key: en, ru, uk;`.
//! Style: sentence case, no emoji, no trailing periods on labels, no exclamation marks.
//! Plural forms are three rows (`_1` one, `_2` few, `_5` many) used with `i18n::plural`.

use crate::i18n::Table;

macro_rules! strings {
    (
        text { $( $name:ident : $en:expr, $ru:expr, $uk:expr; )* }
    ) => {
        #[allow(dead_code)]
        pub struct S {
            $( pub $name: &'static str, )*
        }
        impl S {
            /// Every string with its key, for the completeness tests.
            #[cfg(test)]
            pub fn rows(&self) -> Vec<(&'static str, &'static str)> {
                vec![ $( (stringify!($name), self.$name), )* ]
            }
        }
        const EN: S = S { $( $name: $en, )* };
        const RU: S = S { $( $name: $ru, )* };
        const UK: S = S { $( $name: $uk, )* };
        pub static TABLE: Table<S> = Table { en: &EN, ru: &RU, uk: &UK };
    };
}

strings! {
    text {
        // Daemon and tray
        folder_default: "General", "Общее", "Загальне";
        notice_corrupt: "The file {name} could not be read and was set aside. That list starts empty.", "Файл {name} не удалось прочитать, он отложен в сторону. Этот список начат заново.", "Файл {name} не вдалося прочитати, його відкладено. Цей список починається заново.";
        notice_unreadable: "The file {name} could not be read (locked by another program?). Copyra will not change it in this run; restart it later.", "Файл {name} не удалось прочитать (занят другой программой?). В этом запуске Copyra его не меняет; перезапустите позже.", "Файл {name} не вдалося прочитати (зайнятий іншою програмою?). У цьому запуску Copyra його не змінює; перезапустіть пізніше.";
        err_save: "The change was not saved: the item is gone, or the disk is full or the file is locked", "Изменение не сохранено: записи уже нет, диск полон или файл занят", "Зміну не збережено: запису вже немає, диск заповнений або файл зайнятий";
        notice_newer: "The file {name} comes from a newer Copyra and was set aside.", "Файл {name} создан более новой версией Copyra и отложен в сторону.", "Файл {name} створено новішою версією Copyra, його відкладено.";
        notice_config_corrupt: "The settings file was broken and was set aside as {name}. Defaults are used.", "Файл настроек был повреждён и сохранён как {name}. Используются настройки по умолчанию.", "Файл налаштувань було пошкоджено, його збережено як {name}. Використано типові налаштування.";
        tray_open: "Open Copyra", "Открыть Copyra", "Відкрити Copyra";
        tray_pause: "Pause recording", "Приостановить запись", "Призупинити запис";
        pause_15: "15 minutes", "15 минут", "15 хвилин";
        pause_60: "1 hour", "1 час", "1 година";
        pause_inf: "Until resumed", "Пока не возобновлю", "Доки не відновлю";
        tray_resume: "Resume recording", "Возобновить запись", "Відновити запис";
        tray_clear: "Clear history…", "Очистить историю…", "Очистити історію…";
        tray_settings: "Settings", "Настройки", "Налаштування";
        tray_exit: "Exit", "Выход", "Вихід";
        tip_paused: "recording paused", "запись приостановлена", "запис призупинено";

        // Window: top bar and tabs
        search_hint: "Search the clipboard", "Поиск по буферу обмена", "Пошук у буфері обміну";
        tab_history: "History", "История", "Історія";
        tab_saved: "Saved", "Сохранённое", "Збережене";
        tip_pause: "Pause recording", "Приостановить запись", "Призупинити запис";
        tip_resume: "Resume recording", "Возобновить запись", "Відновити запис";
        tip_settings: "Settings", "Настройки", "Налаштування";
        tip_back: "Back", "Назад", "Назад";

        // Rows
        row_save: "Save to folder", "Сохранить в папку", "Зберегти в папку";
        row_delete: "Delete", "Удалить", "Видалити";
        row_rename: "Rename", "Переименовать", "Перейменувати";
        row_move: "Move to folder", "Переместить в папку", "Перемістити в папку";
        chars_1: "{n} character", "{n} символ", "{n} символ";
        chars_2: "{n} characters", "{n} символа", "{n} символи";
        chars_5: "{n} characters", "{n} символов", "{n} символів";
        files_1: "{n} file", "{n} файл", "{n} файл";
        files_2: "{n} files", "{n} файла", "{n} файли";
        files_5: "{n} files", "{n} файлов", "{n} файлів";
        items_1: "{n} item", "{n} запись", "{n} запис";
        items_2: "{n} items", "{n} записи", "{n} записи";
        items_5: "{n} items", "{n} записей", "{n} записів";
        just_now: "just now", "только что", "щойно";
        min_ago: "{n} min ago", "{n} мин назад", "{n} хв тому";
        yesterday: "yesterday", "вчера", "учора";
        kind_image: "Image", "Изображение", "Зображення";
        unit_b: "B", "Б", "Б";
        unit_kb: "KB", "КБ", "КБ";
        unit_mb: "MB", "МБ", "МБ";
        group_saved: "Saved", "Сохранённое", "Збережене";
        group_history: "History", "История", "Історія";

        // Empty states
        empty_history: "Nothing copied yet", "Пока ничего не скопировано", "Поки що нічого не скопійовано";
        empty_history_hint: "Copy something and it will show up here", "Скопируйте что-нибудь, и это появится здесь", "Скопіюйте щось, і воно з'явиться тут";
        empty_search: "Nothing found", "Ничего не найдено", "Нічого не знайдено";
        empty_search_hint: "Try fewer or other words", "Попробуйте другие слова или меньше слов", "Спробуйте інші слова або менше слів";
        empty_saved: "No saved items yet", "Пока нет сохранённого", "Поки немає збереженого";
        empty_saved_hint: "Use «Save to folder» on any item of the history", "Нажмите «Сохранить в папку» у любой записи истории", "Натисніть «Зберегти в папку» біля будь-якого запису історії";
        empty_paused: "Recording is paused", "Запись приостановлена", "Запис призупинено";
        empty_paused_hint: "Nothing you copy is stored until you resume", "Скопированное не сохраняется, пока вы не возобновите запись", "Скопійоване не зберігається, доки ви не відновите запис";
        resume_btn: "Resume", "Возобновить", "Відновити";
        paused_banner: "Recording is paused", "Запись приостановлена", "Запис призупинено";

        // Folders and dialogs
        folders_title: "Folders", "Папки", "Папки";
        all_folders: "All", "Все", "Усі";
        new_folder: "New folder", "Новая папка", "Нова папка";
        folder_name_hint: "Folder name", "Название папки", "Назва папки";
        save_title: "Save to folder", "Сохранить в папку", "Зберегти в папку";
        save_name_hint: "Name (optional)", "Название (необязательно)", "Назва (необов'язково)";
        save_btn: "Save", "Сохранить", "Зберегти";
        cancel: "Cancel", "Отмена", "Скасувати";
        create_btn: "Create", "Создать", "Створити";
        rename_title: "Rename", "Переименовать", "Перейменувати";
        rename_folder_title: "Rename folder", "Переименовать папку", "Перейменувати папку";
        move_title: "Move to folder", "Переместить в папку", "Перемістити в папку";
        move_btn: "Move", "Переместить", "Перемістити";
        delete_btn: "Delete", "Удалить", "Видалити";
        confirm_delete_saved: "Delete this saved item?", "Удалить это сохранённое?", "Видалити це збережене?";
        confirm_delete_saved_hint: "This can't be undone.", "Отменить это нельзя.", "Скасувати це не можна.";
        confirm_folder_empty: "Delete the folder «{name}»?", "Удалить папку «{name}»?", "Видалити папку «{name}»?";
        confirm_folder_1: "Delete the folder «{name}» and its {n} saved item?", "Удалить папку «{name}» и {n} сохранённую запись в ней?", "Видалити папку «{name}» і {n} збережений запис у ній?";
        confirm_folder_2: "Delete the folder «{name}» and its {n} saved items?", "Удалить папку «{name}» и {n} сохранённые записи в ней?", "Видалити папку «{name}» і {n} збережені записи в ній?";
        confirm_folder_5: "Delete the folder «{name}» and its {n} saved items?", "Удалить папку «{name}» и {n} сохранённых записей в ней?", "Видалити папку «{name}» і {n} збережених записів у ній?";
        confirm_clear: "Clear the history?", "Очистить историю?", "Очистити історію?";
        confirm_clear_1: "{n} item will be removed. Saved items stay.", "Будет удалена {n} запись. Сохранённое останется.", "Буде видалено {n} запис. Збережене залишиться.";
        confirm_clear_2: "{n} items will be removed. Saved items stay.", "Будут удалены {n} записи. Сохранённое останется.", "Буде видалено {n} записи. Збережене залишиться.";
        confirm_clear_5: "{n} items will be removed. Saved items stay.", "Будет удалено {n} записей. Сохранённое останется.", "Буде видалено {n} записів. Збережене залишиться.";
        clear_btn: "Clear", "Очистить", "Очистити";
        lower_limit_title: "Remove older items?", "Удалить старые записи?", "Видалити старі записи?";
        lower_limit_1: "This limit removes {n} item from the history now. Saved items stay.", "С этим пределом сейчас будет удалена {n} запись истории. Сохранённое останется.", "З цим обмеженням зараз буде видалено {n} запис історії. Збережене залишиться.";
        lower_limit_2: "This limit removes {n} items from the history now. Saved items stay.", "С этим пределом сейчас будут удалены {n} записи истории. Сохранённое останется.", "З цим обмеженням зараз буде видалено {n} записи історії. Збережене залишиться.";
        lower_limit_5: "This limit removes {n} items from the history now. Saved items stay.", "С этим пределом сейчас будет удалено {n} записей истории. Сохранённое останется.", "З цим обмеженням зараз буде видалено {n} записів історії. Збережене залишиться.";
        apply_btn: "Apply", "Применить", "Застосувати";

        // Footer hints
        key_copy: "copy", "копировать", "копіювати";
        key_plain: "as text", "как текст", "як текст";
        key_save: "save", "сохранить", "зберегти";
        key_close: "close", "закрыть", "закрити";

        // Errors
        err_missing: "Some of these files no longer exist", "Некоторых из этих файлов больше нет", "Деяких із цих файлів уже немає";
        err_busy: "The clipboard is busy, try again", "Буфер обмена занят, попробуйте ещё раз", "Буфер обміну зайнятий, спробуйте ще раз";
        err_failed: "Could not copy this item", "Не удалось скопировать запись", "Не вдалося скопіювати запис";
        err_gone: "This item is gone", "Этой записи уже нет", "Цього запису вже немає";
        err_daemon: "Copyra is not running in the background", "Copyra не запущена в фоне", "Copyra не запущено у фоні";
        err_watch_wayland: "Install wl-clipboard so Copyra can see what you copy on Wayland", "Установите wl-clipboard, чтобы Copyra видела копирование в Wayland", "Встановіть wl-clipboard, щоб Copyra бачила копіювання у Wayland";

        // First run
        first_run_win: "{hk} opens Copyra while it is running. Windows settings are not changed: quit Copyra and Win+V is back to normal.", "{hk} открывает Copyra, пока она запущена. Настройки Windows не меняются: закройте Copyra, и Win+V снова работает как раньше.", "{hk} відкриває Copyra, поки вона запущена. Налаштування Windows не змінюються: закрийте Copyra, і Win+V знову працює як раніше.";
        first_run_other: "{hk} opens Copyra from anywhere while it is running.", "{hk} открывает Copyra из любого места, пока она запущена.", "{hk} відкриває Copyra звідусіль, поки вона запущена.";
        got_it: "Got it", "Понятно", "Зрозуміло";
        change_shortcut: "Change shortcut", "Сменить сочетание", "Змінити скорочення";

        // Settings
        settings_title: "Settings", "Настройки", "Налаштування";
        group_general: "General", "Основные", "Основні";
        hotkey: "Shortcut", "Сочетание клавиш", "Скорочення";
        hotkey_hint: "Opens Copyra from anywhere", "Открывает Copyra из любого места", "Відкриває Copyra звідусіль";
        hotkey_hint_win: "Win+V takes the place of the Windows panel only while Copyra runs; nothing in Windows is changed", "Win+V заменяет панель Windows, только пока Copyra запущена; в Windows ничего не меняется", "Win+V замінює панель Windows, лише поки Copyra запущена; у Windows нічого не змінюється";
        hotkey_hook: "Win+V is taken over with a keyboard hook that looks at the V key only while Win is held. No other key is read or stored.", "Win+V перехватывается клавиатурным хуком, который смотрит только на клавишу V, пока нажата Win. Другие клавиши не читаются и не сохраняются.", "Win+V перехоплюється клавіатурним хуком, який дивиться лише на клавішу V, поки натиснуто Win. Інші клавіші не читаються й не зберігаються.";
        hotkey_admin: "While a program running as administrator is in front, Windows does not show its keys to Copyra, and Win+V opens the Windows panel. Choose another shortcut if you work in such programs.", "Пока впереди программа, запущенная от администратора, Windows не показывает Copyra её клавиши, и Win+V открывает панель Windows. Выберите другое сочетание, если работаете в таких программах.", "Поки попереду програма, запущена від адміністратора, Windows не показує Copyra її клавіші, і Win+V відкриває панель Windows. Виберіть інше скорочення, якщо працюєте в таких програмах.";
        hotkey_change: "Change", "Изменить", "Змінити";
        hotkey_recording: "Press the new shortcut", "Нажмите новое сочетание", "Натисніть нове скорочення";
        hotkey_cancel_hint: "Esc cancels", "Esc отменяет", "Esc скасовує";
        hotkey_reset: "Reset", "Сбросить", "Скинути";
        hotkey_saved: "Shortcut saved", "Сочетание сохранено", "Скорочення збережено";
        hotkey_taken: "{hk} is taken by another program. Still using {old}.", "{hk} занято другой программой. Остаётся {old}.", "{hk} зайнято іншою програмою. Лишається {old}.";
        hotkey_down: "The shortcut is taken by another program. Choose another one.", "Сочетание занято другой программой. Выберите другое.", "Скорочення зайняте іншою програмою. Виберіть інше.";
        hotkey_wayland: "Wayland does not let programs grab keys. Bind this command to a shortcut in your system settings:", "Wayland не позволяет программам перехватывать клавиши. Назначьте эту команду на сочетание в системных настройках:", "Wayland не дозволяє програмам перехоплювати клавіші. Призначте цю команду на скорочення в системних налаштуваннях:";
        hotkey_x11_taken: "Another program has this key. Choose another shortcut.", "Эту клавишу занимает другая программа. Выберите другое сочетание.", "Цю клавішу займає інша програма. Виберіть інше скорочення.";
        copy_btn: "Copy", "Копировать", "Копіювати";
        max_items: "Items to keep", "Сколько записей хранить", "Скільки записів зберігати";
        max_items_hint: "When a new item arrives, the oldest one over the limit is removed. Saved items are never removed.", "Когда появляется новая запись, самая старая сверх предела удаляется. Сохранённое не удаляется никогда.", "Коли з'являється новий запис, найстаріший понад межу видаляється. Збережене не видаляється ніколи.";
        max_age: "Remove items older than", "Удалять записи старше", "Видаляти записи старші за";
        age_never: "Never", "Никогда", "Ніколи";
        age_1: "{n} day", "{n} день", "{n} день";
        age_2: "{n} days", "{n} дня", "{n} дні";
        age_5: "{n} days", "{n} дней", "{n} днів";
        record_images: "Record images", "Записывать изображения", "Записувати зображення";
        record_images_hint: "Pictures you copy go to the history too", "Скопированные картинки тоже попадают в историю", "Скопійовані картинки теж потрапляють в історію";
        storage: "Stored history", "Занято историей", "Зайнято історією";
        clear_history: "Clear history…", "Очистить историю…", "Очистити історію…";
        autostart: "Start with Windows", "Запускать вместе с Windows", "Запускати разом із Windows";
        autostart_os: "Start with the system", "Запускать вместе с системой", "Запускати разом із системою";
        autostart_hint: "Copyra waits in the tray and opens on the shortcut", "Copyra ждёт в трее и открывается по сочетанию клавиш", "Copyra чекає в треї й відкривається за скороченням";
        autostart_failed: "Could not change the startup entry", "Не удалось изменить запись автозапуска", "Не вдалося змінити запис автозапуску";
        about: "About", "О программе", "Про програму";
        version: "Version", "Версия", "Версія";
        privacy_note: "The history stays on this computer. Copyra sends nothing anywhere and never records copies that programs mark as private, such as passwords from a password manager.", "История остаётся на этом компьютере. Copyra ничего никуда не отправляет и не записывает копии, которые программы помечают как приватные, например пароли из менеджера паролей.", "Історія залишається на цьому комп'ютері. Copyra нічого нікуди не надсилає й не записує копії, які програми позначають як приватні, наприклад паролі з менеджера паролів.";
        privacy_files_win: "The files are encrypted for your Windows account.", "Файлы зашифрованы для вашей учётной записи Windows.", "Файли зашифровано для вашого облікового запису Windows.";
        privacy_files_linux: "The files can be read by your user only.", "Файлы доступны для чтения только вашему пользователю.", "Файли доступні для читання лише вашому користувачу.";
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{plural, Lang};

    fn placeholders(s: &str) -> Vec<String> {
        let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split('}').next()).map(str::to_string).collect();
        v.sort();
        v
    }

    #[test]
    fn every_string_is_filled_in_every_language_with_the_same_placeholders() {
        let (en, ru, uk) = (TABLE.get(Lang::En).rows(), TABLE.get(Lang::Ru).rows(), TABLE.get(Lang::Uk).rows());
        assert!(en.len() > 120);
        for i in 0..en.len() {
            let key = en[i].0;
            for (lang, rows) in [("en", &en), ("ru", &ru), ("uk", &uk)] {
                assert!(!rows[i].1.trim().is_empty(), "{key} is empty in {lang}");
                assert_eq!(placeholders(rows[i].1), placeholders(en[i].1), "{key}: placeholders differ in {lang}");
            }
            if key != "unit_b" && key != "unit_kb" && key != "unit_mb" && !key.starts_with("chars_") && !key.starts_with("files_") && !key.starts_with("age_") && !key.starts_with("min_ago") {
                // Russian and Ukrainian must be translated, not copied from English (Latin-only names aside).
                let has_cyr = |s: &str| s.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c));
                assert!(has_cyr(ru[i].1) || ru[i].1.chars().all(|c| !c.is_alphabetic() || c.is_ascii()) && en[i].1 == ru[i].1, "{key} is not translated to ru");
                assert!(has_cyr(uk[i].1), "{key} is not translated to uk");
            }
        }
    }

    #[test]
    fn plural_forms_read_right_in_all_languages() {
        let forms = |l: Lang| {
            let t = TABLE.get(l);
            [t.files_1, t.files_2, t.files_5]
        };
        assert_eq!(plural(Lang::En, 1, &forms(Lang::En)), "1 file");
        assert_eq!(plural(Lang::En, 3, &forms(Lang::En)), "3 files");
        assert_eq!(plural(Lang::Ru, 1, &forms(Lang::Ru)), "1 файл");
        assert_eq!(plural(Lang::Ru, 3, &forms(Lang::Ru)), "3 файла");
        assert_eq!(plural(Lang::Ru, 5, &forms(Lang::Ru)), "5 файлов");
        assert_eq!(plural(Lang::Ru, 11, &forms(Lang::Ru)), "11 файлов");
        assert_eq!(plural(Lang::Ru, 21, &forms(Lang::Ru)), "21 файл");
        assert_eq!(plural(Lang::Uk, 2, &forms(Lang::Uk)), "2 файли");
        assert_eq!(plural(Lang::Uk, 12, &forms(Lang::Uk)), "12 файлів");
        assert_eq!(plural(Lang::Uk, 101, &forms(Lang::Uk)), "101 файл");
        let chars = |l: Lang| {
            let t = TABLE.get(l);
            [t.chars_1, t.chars_2, t.chars_5]
        };
        assert_eq!(plural(Lang::Ru, 22, &chars(Lang::Ru)), "22 символа");
        assert_eq!(plural(Lang::En, 1, &chars(Lang::En)), "1 character");
        let clear = TABLE.get(Lang::Ru);
        assert!(plural(Lang::Ru, 2, &[clear.confirm_clear_1, clear.confirm_clear_2, clear.confirm_clear_5]).starts_with("Будут удалены 2 записи"));
    }
}
