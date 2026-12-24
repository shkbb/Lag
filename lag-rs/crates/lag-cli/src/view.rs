//! The picture of the interface: from the `Model` alone, so that the tests see what the user sees.
use crate::{
    clips::Clip,
    config::{self, Hardware, Item},
    paint::{fit, width, wrap, Screen, Style},
    session::{filled, Notice, Phase, Tone},
    theme::{self, Theme},
};
use lag_core::{
    i18n::tr,
    presets::{self, RecordingIntent},
    settings::SettingsData,
};
use lag_service::stats::clock;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Library,
    Settings,
    Statistics,
}
pub const PAGES: [(Page, &str); 3] =
    [(Page::Library, "Library_Title"), (Page::Settings, "Settings_Title"), (Page::Statistics, "Cli_Statistics")];

/// One line of the settings page.
#[derive(Clone, Copy)]
pub enum Row {
    Group(&'static str),
    Preset(RecordingIntent, &'static str, &'static str),
    Item(&'static Item),
}
pub fn rows() -> Vec<Row> {
    let mut rows = vec![
        Row::Group("Preset_SectionTitle"),
        Row::Preset(RecordingIntent::Performance, "Preset_Performance", "Preset_PerformanceDesc"),
        Row::Preset(RecordingIntent::Balanced, "Preset_Balanced", "Preset_BalancedDesc"),
        Row::Preset(RecordingIntent::Quality, "Preset_Quality", "Preset_QualityDesc"),
    ];
    for (group, items) in config::GROUPS {
        rows.push(Row::Group(group));
        rows.extend(items.iter().map(Row::Item));
    }
    rows
}

/// A question in the last lines.
pub struct Prompt {
    pub label: String,
    /// None: yes or no.
    pub text: Option<String>,
}

/// All there is to see.
pub struct Model {
    pub theme: Theme,
    pub page: Page,
    pub help: bool,
    pub phase: Phase,
    pub status: String,
    pub target: Option<String>,
    pub buffered: f64,
    pub length: i32,
    pub mic_off: bool,
    pub settings: SettingsData,
    pub hardware: Hardware,
    pub clips: Vec<Clip>,
    pub clips_known: bool,
    /// The clips that match the search, and which of them is selected.
    pub shown: Vec<usize>,
    pub at: usize,
    pub marked: Vec<PathBuf>,
    pub search: String,
    pub setting: usize,
    pub free: String,
    pub statistics: Vec<(&'static str, String)>,
    pub notice: Option<Notice>,
    /// Work that goes on: percent.
    pub progress: Option<f64>,
    pub prompt: Option<Prompt>,
    pub tick: u64,
}
impl Model {
    pub fn new(theme: Theme, settings: SettingsData) -> Self {
        Self {
            theme,
            page: Page::Library,
            help: false,
            phase: Phase::Idle,
            status: String::new(),
            target: None,
            buffered: 0.,
            length: 0,
            mic_off: false,
            settings,
            hardware: Hardware::default(),
            clips: Vec::new(),
            clips_known: false,
            shown: Vec::new(),
            at: 0,
            marked: Vec::new(),
            search: String::new(),
            setting: 1,
            free: String::new(),
            statistics: Vec::new(),
            notice: None,
            progress: None,
            prompt: None,
            tick: 0,
        }
    }
    pub fn selected(&self) -> Option<&Clip> {
        self.shown.get(self.at).and_then(|i| self.clips.get(*i))
    }
    /// After other clips or another search.
    pub fn filter(&mut self) {
        let selected = self.selected().map(|c| c.path.clone());
        self.shown = (0..self.clips.len()).filter(|i| self.clips[*i].matches(&self.search)).collect();
        let same = self.shown.iter().position(|i| Some(&self.clips[*i].path) == selected.as_ref());
        self.at = same.unwrap_or(self.at).min(self.shown.len().saturating_sub(1));
        self.marked.retain(|m| self.clips.iter().any(|c| c.path == *m));
    }
    /// The clips on the screen, for `height` lines of the window.
    pub fn visible(&self, height: usize) -> std::ops::Range<usize> {
        let room = height.saturating_sub(LIST_TOP + FOOT).max(1);
        window(self.at, self.shown.len(), room)
    }
}
/// The lines above the library's list, and those below every page.
const LIST_TOP: usize = 8;
const FOOT: usize = 4;
pub const SMALLEST: (usize, usize) = (44, 15);

/// Which `room` of `count` lines are seen: the selected one stays in the middle.
fn window(at: usize, count: usize, room: usize) -> std::ops::Range<usize> {
    let first = at.saturating_sub(room / 2).min(count.saturating_sub(room));
    first..(first + room).min(count)
}

pub fn draw(m: &Model, size: (usize, usize), screen: &mut Screen) {
    let t = &m.theme;
    screen.clear(size, t.background);
    let (columns, lines) = size;
    if columns < SMALLEST.0 || lines < SMALLEST.1 {
        for (y, line) in wrap(tr("Cli_TooSmall"), columns.max(1)).iter().enumerate() {
            screen.put(0, y, columns, line, t.text());
        }
        return;
    }
    // a wide window: a column in its middle
    let wide = columns.min(112);
    let left = (columns - wide) / 2 + 2;
    let right = left + wide - 4;
    head(m, screen, left, right);
    let bottom = lines - FOOT;
    if m.help {
        help(m, screen, left, right, bottom);
    } else {
        match m.page {
            Page::Library => library(m, screen, left, right, lines),
            Page::Settings => settings(m, screen, left, right, bottom),
            Page::Statistics => statistics(m, screen, left, right),
        }
    }
    foot(m, screen, left, right, lines);
    if t.snow {
        for (x, y, flake) in theme::snow(columns, lines, m.tick) {
            screen.sprinkle(x, y, flake, t.dim);
        }
    }
}
fn rule(m: &Model, screen: &mut Screen, left: usize, right: usize, y: usize) {
    screen.put(left, y, right, &m.theme.rule.to_string().repeat(right - left), m.theme.ink(m.theme.line));
}
fn head(m: &Model, screen: &mut Screen, left: usize, right: usize) {
    let t = &m.theme;
    let mut x = screen.put(left, 1, right, "Lag", t.accent().bold());
    for (i, (page, name)) in PAGES.iter().enumerate() {
        let here = *page == m.page && !m.help;
        x = screen.put(x + 3, 1, right, &format!("{}", i + 1), t.dim());
        x = screen.put(x + 1, 1, right, tr(name), if here { t.text().bold() } else { t.dim() });
    }
    let last = [("?", tr("Cli_Help")), ("Q", tr("Cli_Quit"))];
    let wide: usize = last.iter().map(|(key, text)| width(key) + 1 + width(text) + 3).sum::<usize>() - 3;
    if x + 3 + wide <= right {
        keys(m, screen, right - wide, right, 1, &last);
    }

    let ink = match m.phase {
        Phase::Recording => t.recording,
        Phase::Paused | Phase::Starting | Phase::Stopping => t.warning,
        Phase::Idle => t.dim,
    };
    let times = format!("{} / {}", clock(m.buffered.min(f64::from(m.length))), clock(f64::from(m.length)));
    let end = screen.put_right(right, 3, &times, t.dim()).saturating_sub(2);
    let mut x = screen.put(left, 3, end, &t.dot.to_string(), t.ink(ink));
    x = screen.put(x + 1, 3, end, m.status.trim_end_matches(['.', '…']), t.text().bold());
    if let Some(target) = &m.target {
        x = screen.put(x + 2, 3, end, &fit(target, end.saturating_sub(x + 2)), t.text());
    }
    if m.mic_off {
        screen.put(x + 2, 3, end, tr("Cli_MicOff"), t.ink(t.warning));
    }

    let room = right - left;
    let part = if m.length > 0 { (m.buffered / f64::from(m.length)).clamp(0., 1.) } else { 0. };
    let full = (part * room as f64).round() as usize;
    for i in 0..room {
        let (sign, style) =
            if i < full { (t.bar.0, t.along(i as f64 / room as f64)) } else { (t.bar.1, t.ink(t.line)) };
        screen.put(left + i, 4, right, &sign.to_string(), style);
    }
}
/// `K text`, one after another, as many as there is room for.
fn keys(m: &Model, screen: &mut Screen, left: usize, right: usize, y: usize, keys: &[(&str, &str)]) {
    let mut x = left;
    for (key, text) in keys {
        if x + width(key) + 1 + width(text) > right {
            break;
        }
        x = screen.put(x, y, right, key, m.theme.accent());
        x = screen.put(x + 1, y, right, text, m.theme.dim()) + 3;
    }
}
fn foot(m: &Model, screen: &mut Screen, left: usize, right: usize, lines: usize) {
    let t = &m.theme;
    let y = lines - FOOT;
    if let Some(p) = &m.prompt {
        rule(m, screen, left, right, y);
        let yes = [("Enter", tr("Cli_Yes")), ("Esc", tr("Cli_No"))];
        let done = [("Enter", tr("Cli_Done")), ("Esc", tr("Cloud_Cancel"))];
        match &p.text {
            None => {
                screen.put(left, y + 1, right, &fit(&p.label, right - left), t.text().bold());
                keys(m, screen, left, right, y + 2, &yes);
            }
            Some(text) => {
                let label = fit(&p.label, (right - left) * 2 / 3);
                let x = screen.put(left, y + 1, right, &label, t.dim()) + 2;
                // the end of what is typed is always seen
                let mut start = 0;
                while width(&text[start..]) + 1 > right.saturating_sub(x) && start < text.len() {
                    start += text[start..].chars().next().map_or(1, char::len_utf8);
                }
                let x = screen.put(x, y + 1, right, &text[start..], t.text().bold());
                screen.put(x, y + 1, right, "▏", t.accent());
                keys(m, screen, left, right, y + 2, &done);
            }
        }
        return;
    }
    if let Some(percent) = m.progress {
        let text = filled("Editor_Exporting", &[&format!("{percent:.0}")]);
        screen.put(left, y, right, &text, t.accent());
    } else if let Some(n) = &m.notice {
        let ink = match n.tone {
            Tone::Plain => t.text,
            Tone::Good => t.success,
            Tone::Bad => t.recording,
        };
        screen.put(left, y, right, &fit(&n.text, right - left), t.ink(ink));
    }
    let page: &[(&str, &str)] = match m.page {
        _ if m.help => &[("Esc", tr("Editor_Back"))],
        Page::Library if m.shown.is_empty() => &[("/", tr("Library_Search"))],
        Page::Library => &[
            ("Enter", tr("Cli_Open")),
            ("F", tr("Cli_Favorite")),
            ("T", tr("Cli_Trim")),
            ("Space", tr("Cli_Select")),
            ("G", tr("Cli_Merge")),
            ("D", tr("Library_Delete")),
            ("/", tr("Library_Search")),
        ],
        Page::Settings => &[("↑↓", tr("Cli_Select")), ("←→", tr("Settings_Hotkey_Change")), ("Enter", tr("Cli_Enter"))],
        Page::Statistics => &[("X", tr("Stats_Erase"))],
    };
    keys(m, screen, left, right, y + 1, page);
    keys(
        m,
        screen,
        left,
        right,
        y + 2,
        &[
            ("S", tr("Cli_Save")),
            ("R", tr("Cli_Record")),
            ("P", tr("Cli_Pause")),
            ("C", tr("Cli_Screenshot")),
            ("M", tr("Settings_Microphone")),
        ],
    );
}
/// The selected line of a list: coloured from side to side, with the pointer.
fn select(m: &Model, screen: &mut Screen, left: usize, right: usize, y: usize) {
    screen.ground(left - 1, y, right + 1, m.theme.selection);
    screen.put(left, y, right, &m.theme.pointer.to_string(), m.theme.accent().on(m.theme.selection));
}
fn library(m: &Model, screen: &mut Screen, left: usize, right: usize, lines: usize) {
    let t = &m.theme;
    let count = filled("Library_Stats", &[&m.shown.len().to_string(), &m.free]);
    let end = if m.free.is_empty() { right } else { screen.put_right(right, 6, &count, t.dim()) };
    let title = match (m.marked.len(), m.search.is_empty()) {
        (0, true) => (tr("Library_Title").to_owned(), t.text().bold()),
        (0, false) => (format!("{}: {}", tr("Library_Search"), m.search), t.accent()),
        (n, _) => (filled("Cli_Selected", &[&n.to_string()]), t.accent()),
    };
    screen.put(left, 6, end.saturating_sub(1), &fit(&title.0, end.saturating_sub(left + 1)), title.1);
    if m.shown.is_empty() {
        let text = match (m.clips_known, m.clips.is_empty()) {
            (false, _) => "",
            (_, true) => tr("Library_Empty"),
            _ => tr("Library_NoResults"),
        };
        for (i, line) in wrap(text, right - left).iter().enumerate() {
            screen.put(left, LIST_TOP + i, right, line, t.dim());
        }
        return;
    }
    let range = m.visible(lines);
    let many = m.shown.len() > range.len();
    for (y, i) in (LIST_TOP..).zip(range.clone()) {
        let clip = &m.clips[m.shown[i]];
        let here = i == m.at;
        let ground = if here { t.selection } else { None };
        if here {
            select(m, screen, left, right, y);
        }
        let on = |s: Style| s.on(ground);
        if m.marked.contains(&clip.path) {
            screen.put(left + 2, y, right, &t.mark.to_string(), on(t.accent()));
        } else if clip.favorite {
            screen.put(left + 2, y, right, &t.star.to_string(), on(t.ink(t.warning)));
        }
        // from the right: what fits
        let mut end = right;
        let room = right - left;
        let screenshot = tr("Cli_Screenshot");
        let kind = if clip.image { screenshot.to_owned() } else { clip.length() };
        for (there, wide, text, style) in [
            (true, 17, clip.date(), t.dim()),
            (room > 66, 10, clip.size(), t.dim()),
            (room > 50, 9.max(if clip.image { width(&kind) + 1 } else { 0 }), kind, t.text()),
        ] {
            if there {
                screen.put_right(end, y, &fit(&text, wide), on(style));
                end -= wide + 1;
            }
        }
        let ink = if here { t.text().bold() } else { t.text() };
        let x = screen.put(left + 4, y, end, &fit(&clip.title(), end.saturating_sub(left + 4)), on(ink));
        // the file's name when there is room for all of it
        let file = clip.file();
        if x + 2 + width(&file) < end {
            screen.put(x + 2, y, end, &file, on(t.dim()));
        }
    }
    if many {
        scroll_mark(m, screen, right + 1, LIST_TOP, range.len(), m.at, m.shown.len());
    }
}
/// Where in a long list this is.
fn scroll_mark(m: &Model, screen: &mut Screen, x: usize, top: usize, room: usize, at: usize, count: usize) {
    let y = top + at * room.saturating_sub(1) / count.saturating_sub(1).max(1);
    screen.put(x, y, x + 1, "▐", m.theme.accent());
}
fn settings(m: &Model, screen: &mut Screen, left: usize, right: usize, bottom: usize) {
    let t = &m.theme;
    let rows = rows();
    let about = match rows.get(m.setting) {
        Some(Row::Item(item)) if !item.about.is_empty() => tr(item.about),
        Some(Row::Preset(.., about)) => tr(about),
        _ => "",
    };
    let top = 6;
    let mut about = wrap(about, right - left - 2);
    about.retain(|l| !l.is_empty());
    about.truncate((bottom - top) * 2 / 3);
    let room = (bottom - top).saturating_sub(if about.is_empty() { 0 } else { about.len() + 1 });
    let range = window(m.setting, rows.len(), room);
    for (y, i) in (top..).zip(range.clone()) {
        let here = i == m.setting;
        let ground = if here { t.selection } else { None };
        if here {
            select(m, screen, left, right, y);
        }
        let name = if here { t.text().bold() } else { t.text() }.on(ground);
        match rows[i] {
            Row::Group(group) => {
                let x = screen.put(left, y, right, &tr(group).to_uppercase(), t.dim());
                rule(m, screen, x + 1, right, y);
            }
            Row::Preset(intent, label, _) => {
                let p = presets::resolve(intent, &m.hardware.profile);
                let height =
                    if p.target_height == 0 { tr("Option_Native").into() } else { format!("{}p", p.target_height) };
                let text = format!("{height} · {} fps · {}", p.fps, clock(f64::from(p.buffer_seconds)));
                let x = screen.put(left + 2, y, right, tr(label), name);
                screen.put_right(right.max(x + 2), y, &fit(&text, right.saturating_sub(x + 2)), t.dim().on(ground));
            }
            Row::Item(item) => {
                let shown = config::value(item, &m.settings, &m.hardware).1;
                let x = screen.put(left + 2, y, right, &fit(tr(item.label), (right - left) * 3 / 5), name);
                let style = if here { t.accent() } else { t.dim() }.on(ground);
                screen.put_right(right, y, &fit(&shown, right.saturating_sub(x + 2)), style);
            }
        }
    }
    scroll_mark(m, screen, right + 1, top, room, m.setting, rows.len());
    let y = bottom - about.len();
    for (i, line) in about.iter().enumerate() {
        screen.put(left + 2, y + i, right, line, t.dim());
    }
}
fn statistics(m: &Model, screen: &mut Screen, left: usize, right: usize) {
    let t = &m.theme;
    if m.statistics.is_empty() {
        screen.put(left, 6, right, tr("Cli_NoStatistics"), t.dim());
    }
    for (i, (label, text)) in m.statistics.iter().enumerate() {
        let y = 6 + i;
        let end = screen.put_right(right, y, &fit(text, (right - left) / 2), t.text().bold());
        let x = screen.put(left, y, end.saturating_sub(1), &fit(tr(label), end.saturating_sub(left + 2)), t.dim());
        for x in (x + 1..end.saturating_sub(1)).step_by(2) {
            screen.put(x, y, end, "·", t.ink(t.line));
        }
    }
}
fn help(m: &Model, screen: &mut Screen, left: usize, right: usize, bottom: usize) {
    let t = &m.theme;
    let s = &m.settings;
    let hotkey = |id: &str| config::find(id).map(|i| config::value(i, s, &m.hardware).1).unwrap_or_default();
    let all: [(&str, &str, String); 18] = [
        ("S", tr("Settings_Hotkey_SaveReplay"), hotkey("key-save")),
        ("R", tr("Settings_Hotkey_Record"), hotkey("key-record")),
        ("P", tr("Settings_Hotkey_Pause"), hotkey("key-pause")),
        ("C", tr("Settings_Hotkey_Screenshot"), hotkey("key-screenshot")),
        ("M", tr("Settings_Microphone"), String::new()),
        ("1 2 3", tr("Cli_Pages"), String::new()),
        ("↑ ↓", tr("Cli_Select"), String::new()),
        ("Enter", tr("Cli_Open"), String::new()),
        ("O", tr("Library_ShowInFolder"), String::new()),
        ("F", tr("Cli_Favorite"), String::new()),
        ("T", tr("Cli_Trim"), String::new()),
        ("Space", tr("Cli_Mark"), String::new()),
        ("G", tr("Cli_Merge"), String::new()),
        ("U", tr("Library_Cloud_Upload"), String::new()),
        ("D", tr("Library_Delete"), String::new()),
        ("/", tr("Library_Search"), String::new()),
        ("?", tr("Cli_Help"), String::new()),
        ("Q", tr("Cli_Quit"), String::new()),
    ];
    let room = bottom.saturating_sub(6);
    // two columns when one is not enough
    let columns = if all.len() > room && right - left > 70 { 2 } else { 1 };
    let each = (right - left) / columns;
    let per = all.len().div_ceil(columns);
    for (i, (key, text, hotkey)) in all.iter().enumerate().filter(|(i, _)| i % per < room) {
        let (x, y) = (left + i / per * each, 6 + i % per);
        let end = x + each - 2;
        screen.put(x, y, end, key, t.accent());
        let hotkey_at = screen.put_right(end, y, hotkey, t.dim());
        screen.put(x + 8, y, end, &fit(text, hotkey_at.saturating_sub(x + 10)), t.text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Local};

    fn model(id: &str) -> Model {
        let clip = |i: i64, game: Option<&str>| Clip {
            path: format!("/clips/Replay_{i:03}.mp4").into(),
            game: game.map(Into::into),
            favorite: i % 5 == 1,
            image: i % 7 == 3,
            seconds: (i != 2).then_some(118. + i as f64),
            bytes: 84_000_000,
            recorded: Local::now() - Duration::hours(i * 9),
        };
        let mut m = Model::new(theme::load(id).unwrap(), SettingsData::default());
        m.clips = (0..40).map(|i| clip(i, if i % 3 == 0 { None } else { Some("Counter-Strike 2") })).collect();
        m.clips_known = true;
        m.phase = Phase::Recording;
        m.status = tr("Status_Recording").into();
        m.target = Some("Counter-Strike 2".into());
        (m.buffered, m.length, m.free) = (74., 120, "300 GB".into());
        m.statistics = vec![("Stats_Replays", "42 · 3.1 GB".into()), ("Stats_Longest", "2:00".into())];
        m.filter();
        m
    }
    fn text(m: &Model, size: (usize, usize)) -> String {
        let mut screen = Screen::new();
        draw(m, size, &mut screen);
        screen.text()
    }
    #[test]
    fn every_page_in_every_language_and_size() {
        for language in lag_core::i18n::LANGUAGES {
            lag_core::i18n::set_language(language.code);
            for (page, _) in PAGES {
                for size in [(200, 60), (112, 30), (80, 24), SMALLEST, (20, 5), (1, 1), (0, 0)] {
                    let mut m = model("winter");
                    m.page = page;
                    for setting in 0..rows().len() {
                        m.setting = setting;
                        text(&m, size);
                        if page != Page::Settings {
                            break;
                        }
                    }
                    m.help = true;
                    m.prompt = Some(Prompt { label: "?".repeat(300), text: Some("ї".repeat(300)) });
                    text(&m, size);
                }
            }
        }
        lag_core::i18n::set_language("en");
    }
    #[test]
    fn the_selected_line_is_always_seen() {
        for at in 0..40 {
            let mut m = model("dark");
            m.at = at;
            assert!(text(&m, (80, 24)).contains('▸'), "clip {at}");
            m.page = Page::Settings;
            m.setting = at.min(rows().len() - 1);
            // the name of a group is never selected
            let group = matches!(rows()[m.setting], Row::Group(_));
            assert!(group || text(&m, (80, 24)).contains('▸'), "setting {at}");
        }
        assert_eq!(window(39, 40, 10), 30..40);
        assert_eq!(window(0, 3, 10), 0..3);
    }
    /// `cargo test -p lag-cli pictures -- --ignored --nocapture`: the pages as text, to look at.
    #[test]
    #[ignore]
    fn pictures() {
        lag_core::i18n::set_language(&std::env::var("LAG_LANG").unwrap_or("uk".into()));
        let mut m = model(&std::env::var("LAG_THEME").unwrap_or("dark".into()));
        for (page, _) in PAGES {
            m.page = page;
            println!("{}\n{}", text(&m, (80, 24)), "=".repeat(80));
        }
        m.help = true;
        println!("{}", text(&m, (80, 24)));
    }
}
