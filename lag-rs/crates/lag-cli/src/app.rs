//! The interface: what the keys do, and the loop.
use crate::{
    clips::{self, Clip},
    config::{self, Field, Hardware, Item},
    paint::{Depth, Screen},
    session::{file_name, filled, Notice, Session, Tone},
    term::{self, Key, Terminal},
    theme,
    view::{self, Model, Page, Prompt, Row, PAGES},
    Message,
};
use lag_core::i18n::tr;
use lag_service::{library, stats, system};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::mpsc::{channel, Receiver, Sender},
    time::{Duration, Instant, SystemTime},
};

/// What a prompt is about.
enum Ask {
    Search,
    Trim(PathBuf),
    Set(&'static Item),
    Delete(Vec<PathBuf>),
    EraseStatistics,
    Quit,
}
/// What the background work brought.
enum News {
    Clips(Vec<Clip>, String),
    Length(PathBuf, Option<f64>),
    Measured,
    Hardware(Box<Hardware>),
    Progress(f64),
    Made(Result<PathBuf, String>),
}
struct App {
    session: Session,
    m: Model,
    ask: Option<Ask>,
    news: (Sender<News>, Receiver<News>),
    /// Clips whose length was asked for already.
    asked: HashSet<PathBuf>,
    measuring: bool,
    new_clip: Option<PathBuf>,
    noticed: Instant,
    theme_file: Option<(PathBuf, Option<SystemTime>)>,
    theme_looked: Instant,
    focus: bool,
    quit: bool,
}

/// Until the user quits.
pub fn run(messages: &Receiver<Message>) -> Result<(), String> {
    let settings = config::load();
    let _terminal = Terminal::open("Lag").map_err(|_| tr("Cli_NoTerminal").to_owned())?;
    term::hear_quit();
    let keys = crate::sender();
    term::listen(move |key| drop(keys.send(Message::Key(key))));
    let mut app = App::new(Session::new(settings));
    let (mut screen, depth) = (Screen::new(), Depth::of_this_terminal());
    while !app.quit && !term::asked_to_quit() {
        let size = term::size();
        app.turn(size);
        view::draw(&app.m, size, &mut screen);
        let changes = screen.changes(depth);
        if !changes.is_empty() && term::write(&changes).is_err() {
            break;
        }
        let pause = match (app.focus, app.m.theme.snow) {
            (true, true) => 125,
            (true, false) => 250,
            // behind a game: once a second
            (false, _) => 1000,
        };
        match messages.recv_timeout(Duration::from_millis(pause)) {
            Ok(first) => std::iter::once(first).chain(messages.try_iter()).for_each(|m| app.hear(m)),
            // nothing happened: the snow falls on
            Err(_) if app.focus => app.m.tick += 1,
            Err(_) => {}
        }
    }
    app.session.end();
    Ok(())
}

impl App {
    fn new(session: Session) -> Self {
        let chosen = theme::chosen();
        let (theme, wrong) = match theme::load(&chosen) {
            Ok(theme) => (theme, None),
            Err(e) => (theme::load(theme::DEFAULT).expect("Lag's own theme"), Some(filled("Theme_Failed", &[&e]))),
        };
        let mut app = Self {
            m: Model::new(theme, session.settings.clone()),
            session,
            ask: None,
            news: channel(),
            asked: HashSet::new(),
            measuring: false,
            new_clip: None,
            noticed: Instant::now(),
            theme_file: None,
            theme_looked: Instant::now(),
            focus: true,
            quit: false,
        };
        app.watch_theme(&chosen);
        app.scan();
        let settings = app.session.settings.clone();
        app.work(move |tell| tell(News::Hardware(Box::new(Hardware::probe(&settings)))));
        if app.session.settings.auto_start_recording {
            app.session.toggle();
        }
        if stats::news() {
            app.say(format!("{}. {}", tr("Telemetry_Notice"), tr("Telemetry_Notice_Desc")), Tone::Plain);
            stats::told();
        }
        if let Some(wrong) = wrong {
            app.say(wrong, Tone::Bad);
        }
        app
    }
    /// Runs `job` on a thread; what it tells comes back through `news`.
    fn work(&self, job: impl FnOnce(&dyn Fn(News)) + Send + 'static) {
        let news = self.news.0.clone();
        std::thread::spawn(move || {
            job(&|n| {
                let news = news.clone();
                lag_service::on_main(move || drop(news.send(n)));
            })
        });
    }
    fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.m.notice = Some(Notice { text: text.into(), tone, clip: None });
        self.noticed = Instant::now();
    }
    fn scan(&self) {
        let dir = library::resolve_library_dir(&self.session.settings);
        self.work(move |tell| {
            let free = system::disk_space(&dir).map_or(String::new(), |(free, _)| clips::size(free));
            tell(News::Clips(clips::scan(&dir), free));
        });
    }
    fn hear(&mut self, message: Message) {
        match message {
            Message::Work(work) => work(),
            Message::Key(Key::Focus(focus)) => self.focus = focus,
            Message::Key(key) => {
                self.focus = true;
                if self.ask.is_some() {
                    self.answer(key);
                } else {
                    self.key(key);
                }
            }
        }
    }
    /// Takes in what has happened. Before every picture.
    fn turn(&mut self, (_, lines): (usize, usize)) {
        for notice in self.session.turn() {
            if notice.clip.is_some() {
                self.scan();
            }
            self.m.notice = Some(notice);
            self.noticed = Instant::now();
        }
        while let Ok(news) = self.news.1.try_recv() {
            match news {
                News::Clips(clips, free) => {
                    (self.m.clips, self.m.free, self.m.clips_known) = (clips, free, true);
                    self.m.filter();
                    // what was just made is selected
                    let new = self.new_clip.take();
                    let at = self.m.shown.iter().position(|i| Some(&self.m.clips[*i].path) == new.as_ref());
                    self.m.at = at.unwrap_or(self.m.at);
                }
                News::Length(path, seconds) => {
                    if let Some(clip) = self.m.clips.iter_mut().find(|c| c.path == path) {
                        clip.seconds = seconds;
                    }
                }
                News::Measured => self.measuring = false,
                News::Hardware(hardware) => self.m.hardware = *hardware,
                News::Progress(percent) => self.m.progress = Some(percent),
                News::Made(result) => {
                    self.m.progress = None;
                    match result {
                        Ok(path) => {
                            self.m.marked.clear();
                            self.say(filled("Editor_ExportDone", &[&file_name(&path)]), Tone::Good);
                            self.new_clip = Some(path);
                            self.scan();
                        }
                        Err(why) => self.say(filled("Editor_ExportError", &[&why]), Tone::Bad),
                    }
                }
            }
        }
        if self.m.notice.is_some() && self.noticed.elapsed() > Duration::from_secs(10) {
            self.m.notice = None;
        }
        self.look_at_theme();
        self.measure(lines);
        let (s, m) = (&self.session, &mut self.m);
        m.phase = s.phase;
        m.status = s.status();
        m.target.clone_from(&s.target);
        (m.buffered, m.length, m.mic_off) = (s.buffered, s.length, s.mic_off);
        if m.settings != s.settings {
            m.settings = s.settings.clone();
        }
        if m.page == Page::Statistics {
            m.statistics = stats::lines(&stats::current());
        }
    }
    /// The length of the clips on the screen, when nobody has asked them before.
    fn measure(&mut self, lines: usize) {
        if self.measuring || self.m.page != Page::Library {
            return;
        }
        let seen = self.m.visible(lines).map(|i| &self.m.clips[self.m.shown[i]]);
        let unknown: Vec<_> = seen.filter(|c| !c.image && c.seconds.is_none()).map(|c| c.path.clone()).collect();
        let unknown: Vec<_> = unknown.into_iter().filter(|p| self.asked.insert(p.clone())).collect();
        if unknown.is_empty() {
            return;
        }
        self.measuring = true;
        self.work(move |tell| {
            for path in unknown {
                let seconds = clips::measure(&path);
                tell(News::Length(path, seconds));
            }
            tell(News::Measured);
        });
    }
    fn watch_theme(&mut self, id: &str) {
        let time = |f: &PathBuf| std::fs::metadata(f).and_then(|m| m.modified()).ok();
        self.theme_file = theme::file(id).filter(|f| f.is_file()).map(|f| (f.clone(), time(&f)));
    }
    /// The user's own theme is shown as soon as its file is saved.
    fn look_at_theme(&mut self) {
        if self.theme_looked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.theme_looked = Instant::now();
        let Some((file, seen)) = &mut self.theme_file else { return };
        let now = std::fs::metadata(&*file).and_then(|m| m.modified()).ok();
        if now.is_some() && now != *seen {
            *seen = now;
            self.load_theme(&theme::chosen());
        }
    }
    fn load_theme(&mut self, id: &str) {
        match theme::load(id) {
            Ok(theme) => self.m.theme = theme,
            Err(e) => self.say(filled("Theme_Failed", &[&e]), Tone::Bad),
        }
        self.watch_theme(id);
    }

    fn key(&mut self, key: Key) {
        let c = match key {
            Key::Char(c) => term::latin(c),
            _ => '\0',
        };
        if self.m.help {
            self.m.help = false;
            if c != 'q' && key != Key::Ctrl('c') {
                return;
            }
        }
        match (key, c) {
            (Key::Ctrl('c'), _) | (_, 'q') => self.leave(),
            (_, 's') => self.session.save(),
            (_, 'r') => self.session.toggle(),
            (_, 'p') => self.session.pause(),
            (_, 'c') => self.session.screenshot(),
            (_, 'm') => self.session.toggle_mic(),
            (_, '?') => self.m.help = true,
            // `?` without Shift, and in the other layouts
            (Key::Char(','), _) if self.m.page != Page::Library => self.m.help = true,
            (_, n @ '1'..='3') => self.m.page = PAGES[n as usize - '1' as usize].0,
            (Key::Tab, _) => self.turn_page(1),
            (Key::BackTab, _) => self.turn_page(PAGES.len() - 1),
            _ => match self.m.page {
                Page::Library => self.library_key(key, c),
                Page::Settings => self.settings_key(key),
                Page::Statistics if c == 'x' => {
                    self.ask(Ask::EraseStatistics, format!("{}?", tr("Stats_Erase")), None);
                }
                Page::Statistics => {}
            },
        }
    }
    fn leave(&mut self) {
        if self.session.active() {
            self.ask(Ask::Quit, tr("Cli_QuitSure").into(), None);
        } else {
            self.quit = true;
        }
    }
    fn turn_page(&mut self, by: usize) {
        let at = PAGES.iter().position(|(p, _)| *p == self.m.page).unwrap_or(0);
        self.m.page = PAGES[(at + by) % PAGES.len()].0;
    }
    /// Up and down in a list of `count`.
    fn moved(at: usize, count: usize, key: Key) -> Option<usize> {
        let last = count.saturating_sub(1);
        Some(match key {
            Key::Up => at.saturating_sub(1),
            Key::Down => (at + 1).min(last),
            Key::PageUp => at.saturating_sub(10),
            Key::PageDown => (at + 10).min(last),
            Key::Home => 0,
            Key::End => last,
            _ => return None,
        })
    }
    fn library_key(&mut self, key: Key, c: char) {
        if let Some(at) = Self::moved(self.m.at, self.m.shown.len(), key) {
            self.m.at = at;
            return;
        }
        if c == '/' {
            let words = self.m.search.clone();
            return self.ask(Ask::Search, tr("Library_Search").into(), Some(words));
        }
        if key == Key::Esc {
            self.m.marked.clear();
            self.m.search.clear();
            return self.m.filter();
        }
        let Some(clip) = self.m.selected().cloned() else { return };
        match (key, c) {
            (Key::Enter, _) => system::open_folder(&clip.path),
            (_, 'o') => system::show_in_folder(&clip.path),
            (_, 'f') => {
                clips::set_favorite(&clip.path, !clip.favorite);
                self.session.cloud.favorite_changed(Some(&clip.path.to_string_lossy()), None, !clip.favorite);
                let i = self.m.shown[self.m.at];
                self.m.clips[i].favorite = !clip.favorite;
            }
            (_, 'u') => {
                if self.session.cloud.view().accounts.is_empty() {
                    self.say(tr("Cli_NoCloud"), Tone::Bad);
                } else {
                    self.session.cloud.upload_now(&clip.path.to_string_lossy());
                    self.say(format!("{}: {}", tr("Library_Cloud_Upload"), clip.file()), Tone::Plain);
                }
            }
            (_, ' ') if !clip.image => {
                match self.m.marked.iter().position(|p| *p == clip.path) {
                    Some(i) => drop(self.m.marked.remove(i)),
                    None => self.m.marked.push(clip.path),
                }
                self.m.at = (self.m.at + 1).min(self.m.shown.len() - 1);
            }
            (_, 'g') => self.merge(),
            (_, 't') if !clip.image => self.ask(Ask::Trim(clip.path), tr("Cli_TrimRange").into(), Some(String::new())),
            (Key::Delete, _) | (_, 'd') => {
                let marked = !self.m.marked.is_empty();
                let question = if marked {
                    filled("Cli_DeleteMany", &[&self.m.marked.len().to_string()])
                } else {
                    filled("Cli_DeleteSure", &[&clip.file()])
                };
                let which = if marked { self.m.marked.clone() } else { vec![clip.path] };
                self.ask(Ask::Delete(which), question, None);
            }
            _ => {}
        }
    }
    fn merge(&mut self) {
        if self.m.marked.len() < 2 || self.m.progress.is_some() {
            return self.say(tr("Editor_MergeHint"), Tone::Plain);
        }
        self.m.progress = Some(0.);
        let which = self.m.marked.clone();
        self.work(move |tell| tell(News::Made(clips::merge(&which, None, &|p| tell(News::Progress(p))))));
    }
    fn settings_key(&mut self, key: Key) {
        let rows = view::rows();
        if let Some(mut at) = Self::moved(self.m.setting, rows.len(), key) {
            // past the names of the groups
            let up = at < self.m.setting && at > 0;
            while matches!(rows[at], Row::Group(_)) {
                at = if up { at - 1 } else { at + 1 };
            }
            self.m.setting = at;
            return;
        }
        let by = match key {
            Key::Left => -1,
            Key::Right | Key::Enter | Key::Char(' ') => 1,
            _ => return,
        };
        match rows[self.m.setting] {
            Row::Preset(intent, name, _) if by == 1 => {
                let mut s = self.session.settings.clone();
                config::apply_preset(&mut s, &self.m.hardware, intent);
                self.change(s);
                self.say(tr(name), Tone::Good);
            }
            Row::Item(item) => {
                let mut s = self.session.settings.clone();
                let typed = key == Key::Enter && !matches!(item.field, Field::Switch(_));
                let listed = !config::choices(item, &self.m.hardware).is_empty();
                if (typed && !listed) || !config::step(item, &mut s, &self.m.hardware, by) {
                    let now = config::value(item, &self.session.settings, &self.m.hardware).0;
                    return self.ask(Ask::Set(item), tr(item.label).into(), Some(now));
                }
                self.change(s);
                if matches!(item.field, Field::Theme) {
                    self.load_theme(&theme::chosen());
                }
            }
            _ => {}
        }
    }
    fn change(&mut self, settings: lag_core::settings::SettingsData) {
        if settings == self.session.settings {
            return;
        }
        if let Err(e) = config::save(&settings) {
            return self.say(filled("Status_SaveError", &[&e.to_string()]), Tone::Bad);
        }
        let folder = settings.library_path != self.session.settings.library_path;
        if self.session.change(settings) {
            self.say(tr("Settings_PendingChanges"), Tone::Plain);
        }
        if folder {
            self.scan();
        }
    }

    fn ask(&mut self, ask: Ask, label: String, text: Option<String>) {
        self.ask = Some(ask);
        self.m.prompt = Some(Prompt { label, text });
    }
    fn answer(&mut self, key: Key) {
        let typed = self.m.prompt.as_mut().and_then(|p| p.text.as_mut());
        match (key, typed) {
            (Key::Ctrl('c'), _) | (Key::Esc, _) => {
                if matches!(self.ask, Some(Ask::Search)) {
                    self.m.search.clear();
                    self.m.filter();
                }
                self.ask = None;
                self.m.prompt = None;
                return;
            }
            (Key::Enter, _) => return self.done(),
            (Key::Char(c), Some(text)) => text.push(c),
            (Key::Backspace, Some(text)) => drop(text.pop()),
            (Key::Ctrl('u'), Some(text)) => text.clear(),
            (Key::Char(c), None) if term::latin(c) == 'y' => return self.done(),
            (Key::Char(c), None) if term::latin(c) == 'n' => return self.answer(Key::Esc),
            _ => return,
        }
        if let (Some(Ask::Search), Some(text)) = (&self.ask, self.m.prompt.as_ref().and_then(|p| p.text.clone())) {
            self.m.search = text;
            self.m.filter();
        }
    }
    fn done(&mut self) {
        let text = self.m.prompt.take().and_then(|p| p.text).unwrap_or_default();
        match self.ask.take() {
            Some(Ask::Trim(path)) => match clips::read_range(&text) {
                Some(range) => {
                    self.m.progress = Some(0.);
                    self.work(move |tell| tell(News::Made(clips::trim(&path, range))));
                }
                None => self.say(filled("Cli_BadValue", &[&text]), Tone::Bad),
            },
            Some(Ask::Set(item)) => {
                let mut s = self.session.settings.clone();
                match config::set(item, &mut s, &text, &self.m.hardware) {
                    Ok(()) => self.change(s),
                    Err(allowed) => self.say(filled("Cli_Allowed", &[&allowed]), Tone::Bad),
                }
            }
            Some(Ask::Delete(which)) => {
                for path in which {
                    match clips::delete(&path) {
                        Ok(()) => self.m.clips.retain(|c| c.path != path),
                        Err(e) => self.say(e, Tone::Bad),
                    }
                }
                self.m.filter();
                self.scan();
            }
            Some(Ask::EraseStatistics) => stats::erase(),
            Some(Ask::Quit) => self.quit = true,
            Some(Ask::Search) | None => {}
        }
    }
}
