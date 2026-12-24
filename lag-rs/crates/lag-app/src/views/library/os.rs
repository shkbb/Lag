//! Showing a clip in its folder, dates in Lag's language.

use chrono::{Datelike, NaiveDate};
use std::path::Path;

pub(super) fn show_in_folder(file_path: &str) {
    if Path::new(file_path).exists() {
        crate::system::show_in_folder(Path::new(file_path));
    }
}

/// Months (short, then as they stand after the day) and days from Sunday, separated by spaces, for every language
/// of Lag: what Windows writes (`names_are_those_of_windows`), here so that Linux writes the same. They follow the
/// APP language, not the system's (C# used CurrentCulture: a German UI on a Ukrainian Windows showed "25 ВЕРЕСНЯ").
#[rustfmt::skip]
const NAMES: [(&str, &str, &str, &str); 17] = [
("en", "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec", "January February March April May June July August September October November December", "Sunday Monday Tuesday Wednesday Thursday Friday Saturday"),
    ("uk", "січ лют бер кві тра чер лип сер вер жов лис гру", "січня лютого березня квітня травня червня липня серпня вересня жовтня листопада грудня", "неділя понеділок вівторок середа четвер п'ятниця субота"),
    ("de", "Jan Feb Mrz Apr Mai Jun Jul Aug Sep Okt Nov Dez", "Januar Februar März April Mai Juni Juli August September Oktober November Dezember", "Sonntag Montag Dienstag Mittwoch Donnerstag Freitag Samstag"),
    ("fr", "janv. févr. mars avr. mai juin juil. août sept. oct. nov. déc.", "janvier février mars avril mai juin juillet août septembre octobre novembre décembre", "dimanche lundi mardi mercredi jeudi vendredi samedi"),
    ("be", "студз лют сак крас май чэрв ліп жн вер кастр ліст снеж", "студзеня лютага сакавіка красавіка мая чэрвеня ліпеня жніўня верасня кастрычніка лістапада снежня", "нядзеля панядзелак аўторак серада чацвер пятніца субота"),
    ("lt", "saus. vas. kov. bal. geg. birž. liep. rugp. rugs. spal. lapkr. gruod.", "sausio vasario kovo balandžio gegužės birželio liepos rugpjūčio rugsėjo spalio lapkričio gruodžio", "sekmadienis pirmadienis antradienis trečiadienis ketvirtadienis penktadienis šeštadienis"),
    ("et", "jaan veebr märts apr mai juuni juuli aug sept okt nov dets", "jaanuar veebruar märts aprill mai juuni juuli august september oktoober november detsember", "pühapäev esmaspäev teisipäev kolmapäev neljapäev reede laupäev"),
    ("lv", "janv. febr. marts apr. maijs jūn. jūl. aug. sept. okt. nov. dec.", "janvāris februāris marts aprīlis maijs jūnijs jūlijs augusts septembris oktobris novembris decembris", "svētdiena pirmdiena otrdiena trešdiena ceturtdiena piektdiena sestdiena"),
    ("fi", "tammik. helmik. maalisk. huhtik. toukok. kesäk. heinäk. elok. syysk. lokak. marrask. jouluk.", "tammikuuta helmikuuta maaliskuuta huhtikuuta toukokuuta kesäkuuta heinäkuuta elokuuta syyskuuta lokakuuta marraskuuta joulukuuta", "sunnuntai maanantai tiistai keskiviikko torstai perjantai lauantai"),
    ("sv", "jan feb mar apr maj jun jul aug sep okt nov dec", "januari februari mars april maj juni juli augusti september oktober november december", "söndag måndag tisdag onsdag torsdag fredag lördag"),
    ("no", "jan. feb. mar. apr. mai jun. jul. aug. sep. okt. nov. des.", "januar februar mars april mai juni juli august september oktober november desember", "søndag mandag tirsdag onsdag torsdag fredag lørdag"),
    ("da", "jan feb mar apr maj jun jul aug sep okt nov dec", "januar februar marts april maj juni juli august september oktober november december", "søndag mandag tirsdag onsdag torsdag fredag lørdag"),
    ("nl", "jan feb mrt apr mei jun jul aug sep okt nov dec", "januari februari maart april mei juni juli augustus september oktober november december", "zondag maandag dinsdag woensdag donderdag vrijdag zaterdag"),
    ("it", "gen feb mar apr mag giu lug ago set ott nov dic", "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre", "domenica lunedì martedì mercoledì giovedì venerdì sabato"),
    ("es", "ene. feb. mar. abr. may. jun. jul. ago. sep. oct. nov. dic.", "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre", "domingo lunes martes miércoles jueves viernes sábado"),
    ("pt", "jan fev mar abr mai jun jul ago set out nov dez", "janeiro fevereiro março abril maio junho julho agosto setembro outubro novembro dezembro", "domingo segunda-feira terça-feira quarta-feira quinta-feira sexta-feira sábado"),
    ("ja", "1 2 3 4 5 6 7 8 9 10 11 12", "1月 2月 3月 4月 5月 6月 7月 8月 9月 10月 11月 12月", "日曜日 月曜日 火曜日 水曜日 木曜日 金曜日 土曜日"),
];

/// `date` in the app language: "d MMM", "d MMMM" or "dddd".
pub(crate) fn date_text(date: NaiveDate, pattern: &str) -> String {
    let code = lag_core::i18n::current_language().code;
    let (_, short, full, days) = NAMES.iter().find(|n| n.0 == code).unwrap_or(&NAMES[0]);
    let name = |list: &str, n: u32| list.split(' ').nth(n as usize).unwrap_or_default().to_owned();
    match (code, pattern) {
        (_, "dddd") => name(days, date.weekday().num_days_from_sunday()),
        // Japanese writes month before day with counters: 9月25日, not "25 9月"
        ("ja", _) => format!("{}月{}日", date.month(), date.day()),
        (_, "d MMM") => format!("{} {}", date.day(), name(short, date.month0())),
        _ => format!("{} {}", date.day(), name(full, date.month0())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_all_its_names() {
        for language in lag_core::i18n::LANGUAGES {
            let names = NAMES.iter().find(|n| n.0 == language.code).unwrap_or_else(|| panic!("{}", language.code));
            for (list, count) in [(names.1, 12), (names.2, 12), (names.3, 7)] {
                assert_eq!(list.split(' ').filter(|n| !n.is_empty()).count(), count, "{}: {list}", language.code);
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn names_are_those_of_windows() {
        use windows::core::HSTRING;
        use windows::Win32::{Foundation::SYSTEMTIME, Globalization::GetDateFormatEx};
        let windows = |code: &str, day: NaiveDate, pattern: &str| {
            let time = SYSTEMTIME {
                wYear: day.year() as u16,
                wMonth: day.month() as u16,
                wDay: day.day() as u16,
                ..Default::default()
            };
            let mut text = [0u16; 128];
            let locale = HSTRING::from(if code == "no" { "nb-NO" } else { code });
            let pattern = HSTRING::from(pattern);
            let n =
                unsafe { GetDateFormatEx(&locale, Default::default(), Some(&time), &pattern, Some(&mut text), None) };
            String::from_utf16_lossy(&text[..(n - 1).max(0) as usize])
        };
        for (code, short, full, days) in NAMES {
            for (i, name) in short.split(' ').enumerate() {
                let day = NaiveDate::from_ymd_opt(2026, i as u32 + 1, 25).unwrap();
                assert_eq!(windows(code, day, "d MMM"), format!("25 {name}"), "{code}");
                assert_eq!(windows(code, day, "d MMMM"), format!("25 {}", full.split(' ').nth(i).unwrap()), "{code}");
            }
            for (i, name) in days.split(' ').enumerate() {
                // 1 March 2026 is a Sunday
                let day = NaiveDate::from_ymd_opt(2026, 3, i as u32 + 1).unwrap();
                assert_eq!(windows(code, day, "dddd"), name, "{code}");
            }
        }
    }
}
