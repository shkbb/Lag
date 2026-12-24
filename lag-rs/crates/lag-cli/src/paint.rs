//! A picture of cells; only the lines that changed go to the terminal.
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);
impl Rgb {
    /// `#RRGGBB`
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
        let part = |i| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(Self(part(0)?, part(2)?, part(4)?))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    /// None: the terminal's own colour.
    pub ink: Option<Rgb>,
    pub ground: Option<Rgb>,
    pub bold: bool,
}
impl Style {
    pub fn bold(self) -> Self {
        Self { bold: true, ..self }
    }
    pub fn on(self, ground: Option<Rgb>) -> Self {
        Self { ground, ..self }
    }
}

/// How many colours the terminal shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    None,
    Table,
    Full,
}
impl Depth {
    pub fn of_this_terminal() -> Self {
        let var = |name| std::env::var(name).unwrap_or_default();
        if !var("NO_COLOR").is_empty() || var("TERM") == "dumb" {
            Self::None
        } else if cfg!(windows)
            || matches!(var("COLORTERM").as_str(), "truecolor" | "24bit")
            || var("TERM").contains("direct")
        {
            Self::Full
        } else {
            Self::Table
        }
    }
    fn code(self, Rgb(r, g, b): Rgb, layer: u8) -> String {
        match self {
            Self::None => String::new(),
            Self::Full => format!(";{layer};2;{r};{g};{b}"),
            Self::Table => {
                // the 6 x 6 x 6 cube of the 256 colours, or its 24 greys
                let step = |v: u8| if v < 48 { 0 } else { (u32::from(v).max(115) - 35) / 40 };
                let spread = r.max(g).max(b) - r.min(g).min(b);
                let index = match (spread < 10, r) {
                    (true, 8..=247) => 232 + (u32::from(r) - 8) / 10,
                    _ => 16 + 36 * step(r) + 6 * step(g) + step(b),
                };
                format!(";{layer};5;{index}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cell {
    /// Empty: the right half of a wide character.
    text: String,
    style: Style,
}
pub struct Screen {
    pub width: usize,
    pub height: usize,
    ground: Option<Rgb>,
    cells: Vec<Cell>,
    /// What the terminal shows now.
    shown: Vec<Cell>,
}
impl Screen {
    pub fn new() -> Self {
        Self { width: 0, height: 0, ground: None, cells: Vec::new(), shown: Vec::new() }
    }
    /// An empty picture of this size.
    pub fn clear(&mut self, (width, height): (usize, usize), ground: Option<Rgb>) {
        if (self.width, self.height) != (width, height) {
            (self.width, self.height) = (width, height);
            self.shown.clear();
        }
        self.ground = ground;
        let empty = Cell { text: " ".into(), style: Style::default().on(ground) };
        self.cells.clear();
        self.cells.resize(width * height, empty);
    }
    /// Writes one line, cut at column `end`. A style without a ground keeps the screen's. Returns the column after it.
    pub fn put(&mut self, x: usize, y: usize, end: usize, text: &str, style: Style) -> usize {
        let end = end.min(self.width);
        if y >= self.height {
            return x;
        }
        let style = Style { ground: style.ground.or(self.ground), ..style };
        let mut x = x;
        for c in text.chars().filter(|c| !c.is_control()) {
            let width = c.width().unwrap_or(0);
            if width == 0 {
                // an accent of its own belongs to the letter before it
                if let Some(cell) = x.checked_sub(1).and_then(|x| self.cells.get_mut(y * self.width + x)) {
                    cell.text.push(c);
                }
                continue;
            }
            if x + width > end {
                break;
            }
            self.cells[y * self.width + x] = Cell { text: c.into(), style };
            if width == 2 {
                self.cells[y * self.width + x + 1] = Cell { text: String::new(), style };
            }
            x += width;
        }
        x
    }
    /// The same, ending at column `end`.
    pub fn put_right(&mut self, end: usize, y: usize, text: &str, style: Style) -> usize {
        let start = end.saturating_sub(text.width());
        self.put(start, y, end, text, style);
        start
    }
    /// Colours a whole line, for what is written over it afterwards.
    pub fn ground(&mut self, x: usize, y: usize, end: usize, ground: Option<Rgb>) {
        self.put(x, y, end, &" ".repeat(end.saturating_sub(x)), Style::default().on(ground));
    }
    /// A sign where nothing is written, and nothing next to it.
    pub fn sprinkle(&mut self, x: usize, y: usize, sign: char, ink: Option<Rgb>) {
        let line = y * self.width;
        let near = line + x.saturating_sub(1)..(line + x + 2).min(line + self.width);
        if x < self.width && self.cells.get(near).is_some_and(|near| near.iter().all(|c| c.text == " ")) {
            let cell = &mut self.cells[line + x];
            cell.text = sign.into();
            cell.style.ink = ink;
        }
    }
    /// What has to be written for the terminal to show this picture; empty: nothing changed.
    pub fn changes(&mut self, depth: Depth) -> String {
        let mut out = String::new();
        let (cells, shown) = (self.cells.chunks(self.width.max(1)), &self.shown);
        for (y, line) in cells.enumerate() {
            if shown.chunks(self.width.max(1)).nth(y) == Some(line) {
                continue;
            }
            out += &format!("\x1b[{};1H", y + 1);
            let mut now = None;
            for cell in line.iter().filter(|c| !c.text.is_empty()) {
                if now != Some(cell.style) {
                    let s = cell.style;
                    let ink = s.ink.map_or(String::new(), |c| depth.code(c, 38));
                    let ground = s.ground.map_or(String::new(), |c| depth.code(c, 48));
                    out += &format!("\x1b[0{}{ink}{ground}m", if s.bold { ";1" } else { "" });
                    now = Some(s);
                }
                out += &cell.text;
            }
        }
        self.shown.clone_from(&self.cells);
        if out.is_empty() {
            out
        } else {
            // shown at once, where the terminal can
            format!("\x1b[?2026h{out}\x1b[0m\x1b[?2026l")
        }
    }
    #[cfg(test)]
    pub fn text(&self) -> String {
        let lines = self.cells.chunks(self.width.max(1)).map(|l| l.iter().map(|c| c.text.as_str()).collect::<String>());
        lines.map(|l| l.trim_end().to_owned()).collect::<Vec<_>>().join("\n")
    }
}

pub fn width(text: &str) -> usize {
    text.width()
}
/// `text` in at most `width` columns, with `…` where it is cut.
pub fn fit(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    for c in text.chars() {
        if out.width() + c.width().unwrap_or(0) + 1 > width {
            break;
        }
        out.push(c);
    }
    if width > 0 {
        out.push('…');
    }
    out
}
/// `text` in lines of at most `width` columns, broken between words where it has any.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_inclusive(' ') {
            if !line.is_empty() && line.width() + word.trim_end().width() > width {
                lines.push(std::mem::take(&mut line).trim_end().to_owned());
            }
            // a language without spaces
            for c in word.chars() {
                if line.width() + c.width().unwrap_or(0) > width.max(2) && c != ' ' {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(c);
            }
        }
        lines.push(line.trim_end().to_owned());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_changed_lines_are_written() {
        let mut s = Screen::new();
        s.clear((10, 2), None);
        s.put(0, 0, 10, "Запис", Style::default());
        assert!(s.changes(Depth::Full).contains("Запис"));
        s.clear((10, 2), None);
        s.put(0, 0, 10, "Запис", Style::default());
        assert_eq!(s.changes(Depth::Full), "");
        s.put(2, 1, 6, "録画録画", Style { ink: Rgb::parse("#22D3EE"), ..Style::default() });
        let out = s.changes(Depth::Full);
        assert!(out.contains("\x1b[2;1H") && out.contains("38;2;34;211;238") && !out.contains("Запис"), "{out:?}");
        assert_eq!(s.text(), "Запис\n  録画");
    }
    #[test]
    fn texts_fit() {
        assert_eq!(fit("Counter-Strike 2", 8), "Counter…");
        assert_eq!(fit("録画しています", 5), "録画…");
        assert_eq!(wrap("one two three\nfour", 7), ["one two", "three", "four"]);
        assert_eq!(wrap("録画しています", 6), ["録画し", "ていま", "す"]);
    }
    #[test]
    fn colours_of_a_table() {
        assert_eq!(Depth::Table.code(Rgb(255, 0, 0), 38), ";38;5;196");
        assert_eq!(Depth::Table.code(Rgb(128, 128, 128), 48), ";48;5;244");
        assert_eq!(Depth::None.code(Rgb(1, 2, 3), 38), "");
        assert_eq!(Rgb::parse("#22D3E"), None);
    }
}
