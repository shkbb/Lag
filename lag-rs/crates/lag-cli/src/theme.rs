//! The terminal version's themes: small TOML files. Lag's own are inside the program; the user's are in
//! `terminal-themes` next to the settings and may change any part of the one they are based on (`base`).
use crate::paint::{Rgb, Style};
use std::path::{Path, PathBuf};

const BUILT_IN: [(&str, &str); 4] = [
    ("dark", include_str!("../themes/dark.toml")),
    ("light", include_str!("../themes/light.toml")),
    ("winter", include_str!("../themes/winter.toml")),
    ("terminal", include_str!("../themes/terminal.toml")),
];
const NAMES: [(&str, &str); 4] = [
    ("dark", "Theme_Dark"),
    ("light", "Theme_Light"),
    ("winter", "Theme_Winter"),
    ("terminal", "Cli_Theme_Terminal"),
];
pub const DEFAULT: &str = "dark";

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// The file's name without `.toml`.
    pub id: String,
    pub name: String,
    pub background: Option<Rgb>,
    pub text: Option<Rgb>,
    pub dim: Option<Rgb>,
    pub accent: Option<Rgb>,
    /// The replay buffer's bar goes from `accent` to this.
    pub accent2: Option<Rgb>,
    pub line: Option<Rgb>,
    pub selection: Option<Rgb>,
    pub recording: Option<Rgb>,
    pub success: Option<Rgb>,
    pub warning: Option<Rgb>,
    /// The bar: its full and its empty part.
    pub bar: (char, char),
    pub rule: char,
    pub pointer: char,
    pub dot: char,
    pub star: char,
    pub mark: char,
    pub snow: bool,
}
impl Theme {
    fn blank() -> Self {
        Self {
            id: DEFAULT.into(),
            name: String::new(),
            background: None,
            text: None,
            dim: None,
            accent: None,
            accent2: None,
            line: None,
            selection: None,
            recording: None,
            success: None,
            warning: None,
            bar: ('━', '─'),
            rule: '─',
            pointer: '▸',
            dot: '●',
            star: '★',
            mark: '✓',
            snow: false,
        }
    }
    pub fn text(&self) -> Style {
        self.ink(self.text)
    }
    pub fn dim(&self) -> Style {
        self.ink(self.dim)
    }
    pub fn accent(&self) -> Style {
        self.ink(self.accent)
    }
    pub fn ink(&self, ink: Option<Rgb>) -> Style {
        Style { ink, ..Style::default() }
    }
    /// The bar's colour at `at` (0..1).
    pub fn along(&self, at: f64) -> Style {
        let (Some(a), Some(b)) = (self.accent, self.accent2) else { return self.accent() };
        let mix = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * at.clamp(0., 1.)).round() as u8;
        self.ink(Some(Rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))))
    }
    /// This theme with everything that `file` names changed.
    fn with(mut self, file: &toml::Table) -> Result<Self, String> {
        for (key, value) in file {
            match (key.as_str(), value) {
                ("base", toml::Value::String(_)) => {}
                ("name", toml::Value::String(name)) => self.name = name.clone(),
                ("colors", toml::Value::Table(colors)) => {
                    for (key, value) in colors {
                        let bad = || format!("colors.{key} = {value}");
                        let text = value.as_str().ok_or_else(bad)?;
                        let color = if text == "default" { None } else { Some(Rgb::parse(text).ok_or_else(bad)?) };
                        *match key.as_str() {
                            "background" => &mut self.background,
                            "text" => &mut self.text,
                            "dim" => &mut self.dim,
                            "accent" => &mut self.accent,
                            "accent2" => &mut self.accent2,
                            "line" => &mut self.line,
                            "selection" => &mut self.selection,
                            "recording" => &mut self.recording,
                            "success" => &mut self.success,
                            "warning" => &mut self.warning,
                            _ => return Err(format!("colors.{key}")),
                        } = color;
                    }
                }
                ("style", toml::Value::Table(style)) => {
                    for (key, value) in style {
                        let bad = || format!("style.{key} = {value}");
                        let text = value.as_str().ok_or_else(bad)?;
                        if key == "effect" {
                            self.snow = match text {
                                "snow" => true,
                                "none" => false,
                                _ => return Err(bad()),
                            };
                            continue;
                        }
                        // every sign takes one column: the layout counts on it
                        let mut signs = text.chars().filter(|c| crate::paint::width(&c.to_string()) == 1);
                        let mut sign = || signs.next().ok_or_else(bad);
                        match key.as_str() {
                            "bar" => self.bar = (sign()?, sign()?),
                            "rule" => self.rule = sign()?,
                            "pointer" => self.pointer = sign()?,
                            "dot" => self.dot = sign()?,
                            "star" => self.star = sign()?,
                            "mark" => self.mark = sign()?,
                            _ => return Err(format!("style.{key}")),
                        }
                    }
                }
                _ => return Err(format!("{key} = {value}")),
            }
        }
        Ok(self)
    }
}

/// The folder of the user's own themes.
pub fn folder() -> Option<PathBuf> {
    lag_core::hardware::config_dir().map(|d| d.join("Lag").join("terminal-themes"))
}
fn choice_file() -> Option<PathBuf> {
    lag_core::hardware::config_dir().map(|d| d.join("Lag").join("terminal.toml"))
}
pub fn chosen() -> String {
    let text = choice_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    let table = text.parse::<toml::Table>().unwrap_or_default();
    table.get("theme").and_then(|v| v.as_str()).filter(|id| is_there(id)).unwrap_or(DEFAULT).to_owned()
}
/// Winter ends. A theme of the user's own may still start from it.
fn is_there(id: &str) -> bool {
    id != "winter" || lag_core::settings::color_themes().contains(&id)
}
pub fn choose(id: &str) -> std::io::Result<()> {
    let file = choice_file().ok_or(std::io::ErrorKind::NotFound)?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut table = toml::Table::new();
    table.insert("theme".into(), id.into());
    std::fs::write(file, table.to_string())
}

/// Every theme there is: (id, the name to show). Lag's own first.
pub fn list() -> Vec<(String, String)> {
    let built_in = NAMES.iter().filter(|(id, _)| is_there(id));
    let mut all: Vec<_> = built_in.map(|(id, key)| (id.to_string(), lag_core::i18n::tr(key).to_owned())).collect();
    let files = folder().and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten().map(|e| e.path());
    let mut own: Vec<_> = files
        .filter(|f| f.extension().is_some_and(|e| e == "toml"))
        .filter_map(|f| {
            let id = f.file_stem()?.to_str()?.to_owned();
            let name = read(&f).ok().and_then(|t| t.get("name")?.as_str().map(str::to_owned));
            (!NAMES.iter().any(|(built_in, _)| *built_in == id)).then(|| (id.clone(), name.unwrap_or(id)))
        })
        .collect();
    own.sort();
    all.extend(own);
    all
}
fn read(file: &Path) -> Result<toml::Table, String> {
    std::fs::read_to_string(file).map_err(|e| e.to_string())?.parse::<toml::Table>().map_err(|e| e.message().to_owned())
}
pub fn file(id: &str) -> Option<PathBuf> {
    // only a name, never a path
    if id.is_empty() || !id.chars().all(|c| c.is_alphanumeric() || "-_ ".contains(c)) {
        return None;
    }
    folder().map(|f| f.join(format!("{id}.toml")))
}
fn built_in(id: &str) -> Option<Theme> {
    let text = BUILT_IN.iter().find(|(name, _)| *name == id)?.1;
    let table = text.parse().expect("Lag's own theme is TOML");
    let theme = Theme::blank().with(&table).expect("Lag's own theme is right");
    Some(Theme { id: id.into(), ..theme })
}
pub fn load(id: &str) -> Result<Theme, String> {
    if let Some(theme) = built_in(id).filter(|_| is_there(id)) {
        return Ok(theme);
    }
    let file = file(id)
        .filter(|f| f.is_file())
        .ok_or_else(|| lag_core::i18n::format("Cli_NoFile", &[&format!("{id}.toml")]).unwrap_or_default())?;
    own(id, &read(&file)?).map_err(|e| format!("{}: {e}", file.display()))
}
fn own(id: &str, table: &toml::Table) -> Result<Theme, String> {
    let base = table.get("base").map_or(Some(DEFAULT), |b| b.as_str()).unwrap_or_default();
    let theme = built_in(base).ok_or_else(|| format!("base = \"{base}\""))?;
    Theme { id: id.into(), name: id.into(), ..theme }.with(table)
}
/// A file to start from, with every value of `base` in it and what each is for.
pub fn create(id: &str, base: &Theme) -> Result<PathBuf, String> {
    let file = file(id).ok_or_else(|| id.to_owned())?;
    if built_in(id).is_some() || file.exists() {
        return Err(file.display().to_string());
    }
    std::fs::create_dir_all(file.parent().expect("a folder")).map_err(|e| e.to_string())?;
    std::fs::write(&file, template(id, base)).map_err(|e| e.to_string())?;
    Ok(file)
}
fn template(name: &str, t: &Theme) -> String {
    let color = |c: Option<Rgb>| c.map_or("default".into(), |Rgb(r, g, b)| format!("#{r:02X}{g:02X}{b:02X}"));
    let base = if built_in(&t.id).is_some() { t.id.as_str() } else { DEFAULT };
    format!(
        r##"# A theme of lag-cli. Saved changes are shown at once.
# Lines may be left out: they stay as in the theme named in "base" (dark, light, winter, terminal).
name = "{name}"
base = "{base}"

[style]
bar = "{}{}"       # the replay buffer: full part, empty part
rule = "{}"       # separators
pointer = "{}"    # the selected line
dot = "{}"        # recording status
star = "{}"       # favorites
mark = "{}"       # clips selected for merging
effect = "{}"  # snow or none

# "#RRGGBB", or "default" for the terminal's own color
[colors]
background = "{}"
text = "{}"
dim = "{}"         # secondary text
accent = "{}"
accent2 = "{}"     # the buffer's bar goes from accent to this
line = "{}"        # separators, the empty part of the bar
selection = "{}"   # behind the selected line
recording = "{}"
success = "{}"
warning = "{}"
"##,
        t.bar.0,
        t.bar.1,
        t.rule,
        t.pointer,
        t.dot,
        t.star,
        t.mark,
        if t.snow { "snow" } else { "none" },
        color(t.background),
        color(t.text),
        color(t.dim),
        color(t.accent),
        color(t.accent2),
        color(t.line),
        color(t.selection),
        color(t.recording),
        color(t.success),
        color(t.warning),
    )
}

/// Snowflakes: where each is after `tick` steps, as (column, row, sign). They need no memory of their own.
pub fn snow(width: usize, height: usize, tick: u64) -> Vec<(usize, usize, char)> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    (0..(width * height / 70) as u64)
        .map(|i| {
            // any fixed scatter does
            let r = (i + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (i + 1).wrapping_mul(0x5851_F42D);
            let slowness = 2 + r % 4;
            let fallen = tick / slowness + (r >> 8) % height as u64;
            let sway = [0, 0, 1, 1, 2, 2, 1, 1][((tick / slowness / 2 + r) % 8) as usize];
            let x = (r >> 24) % width as u64 + sway;
            (
                (x % width as u64) as usize,
                (fallen % height as u64) as usize,
                ['·', '•', '*', '·'][(r >> 40) as usize % 4],
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn own_themes_change_only_what_they_name() {
        let table: toml::Table =
            "base = \"winter\"\n[style]\nbar = \"█░\"\neffect = \"none\"\n[colors]\naccent = \"#112233\"\ntext = \"default\""
                .parse()
                .unwrap();
        let (winter, mine) = (built_in("winter").unwrap(), own("mine", &table).unwrap());
        assert!(winter.snow && !mine.snow);
        assert_eq!((mine.accent, mine.text, mine.bar), (Some(Rgb(0x11, 0x22, 0x33)), None, ('█', '░')));
        assert_eq!((mine.background, mine.name.as_str()), (winter.background, "mine"));
    }
    #[test]
    fn mistakes_are_named() {
        let wrong = |text: &str| own("x", &text.parse().unwrap()).unwrap_err();
        assert_eq!(wrong("[colors]\naccent = \"red\""), "colors.accent = \"red\"");
        assert_eq!(wrong("[colors]\nacent = \"#112233\""), "colors.acent");
        assert_eq!(wrong("[style]\nbar = \"録画\""), "style.bar = \"録画\"");
        assert_eq!(wrong("base = \"nothing\""), "base = \"nothing\"");
        assert_eq!(file("../settings"), None);
    }
    #[test]
    fn the_template_is_the_same_theme() {
        for (id, _) in BUILT_IN {
            let theme = built_in(id).unwrap();
            let again = own(id, &template(&theme.name, &theme).parse().unwrap()).unwrap();
            assert_eq!(again, theme);
        }
    }
    #[test]
    fn snow_falls_inside_the_window() {
        for tick in 0..500 {
            assert!(snow(80, 24, tick).iter().all(|(x, y, _)| *x < 80 && *y < 24));
        }
        assert_ne!(snow(80, 24, 0), snow(80, 24, 12));
        assert!(snow(0, 5, 1).is_empty());
    }
}
