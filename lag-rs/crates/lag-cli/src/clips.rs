//! The clips on the disk, and what can be done with them here.
use chrono::{DateTime, Datelike, Local};
use lag_core::{clip::ReplayClip, i18n::tr, metadata::ClipMetadataStore};
use lag_service::{
    clip_merge, ffmpeg,
    library::{is_image_file, is_video_file},
    system,
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub path: PathBuf,
    pub game: Option<String>,
    pub favorite: bool,
    pub image: bool,
    /// None: not known yet.
    pub seconds: Option<f64>,
    pub bytes: u64,
    pub recorded: DateTime<Local>,
}
impl Clip {
    pub fn file(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
    pub fn title(&self) -> String {
        self.game.clone().unwrap_or_else(|| tr("Library_Desktop").to_owned())
    }
    pub fn length(&self) -> String {
        match self.seconds {
            _ if self.image => String::new(),
            Some(s) => lag_service::stats::clock(s),
            None => "—".into(),
        }
    }
    pub fn size(&self) -> String {
        size(self.bytes)
    }
    pub fn date(&self) -> String {
        let (day, today) = (self.recorded.date_naive(), Local::now().date_naive());
        let time = self.recorded.format("%H:%M");
        match (today - day).num_days() {
            0 => format!("{} {time}", tr("Library_Today")),
            1 => format!("{} {time}", tr("Library_Yesterday")),
            _ if day.year() == today.year() => format!("{} {time}", day.format("%d.%m")),
            _ => format!("{} {time}", day.format("%d.%m.%Y")),
        }
    }
    pub fn matches(&self, words: &str) -> bool {
        let text = format!("{} {}", self.title(), self.file()).to_lowercase();
        words.to_lowercase().split_whitespace().all(|w| text.contains(w))
    }
}

pub fn size(bytes: u64) -> String {
    ReplayClip::<()> { file_size: bytes as i64, ..Default::default() }.file_size_display()
}

/// The newest first. Reads the disk: not for the main thread.
pub fn scan(dir: &Path) -> Vec<Clip> {
    let store = ClipMetadataStore::for_user();
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut clips: Vec<_> = files
        .filter_map(|entry| {
            let path = entry.path();
            let image = is_image_file(&path);
            if !image && !is_video_file(&path) {
                return None;
            }
            let file = entry.metadata().ok().filter(|m| m.is_file())?;
            let known = store.as_ref().and_then(|s| s.read(&path.to_string_lossy())).unwrap_or_default();
            Some(Clip {
                image,
                game: known.game.filter(|g| !g.trim().is_empty()),
                favorite: known.favorite,
                seconds: known.duration_seconds.filter(|s| *s > 0.),
                bytes: file.len(),
                recorded: system::recorded_at(&file).into(),
                path,
            })
        })
        .collect();
    clips.sort_by(|a, b| b.recorded.cmp(&a.recorded).then_with(|| a.path.cmp(&b.path)));
    clips
}
/// Asks the file itself, and remembers it for the next time.
pub fn measure(path: &Path) -> Option<f64> {
    let text = path.to_string_lossy();
    let seconds = ffmpeg::probe(&text)?.duration_sec;
    if let Some(store) = ClipMetadataStore::for_user() {
        store.set_duration(&text, seconds);
    }
    Some(seconds)
}
pub fn set_favorite(path: &Path, favorite: bool) {
    if let Some(store) = ClipMetadataStore::for_user() {
        store.set_favorite(&path.to_string_lossy(), favorite);
    }
}
/// To the recycle bin.
pub fn delete(path: &Path) -> Result<(), String> {
    system::to_recycle_bin(path)?;
    if let Some(store) = ClipMetadataStore::for_user() {
        store.delete(&path.to_string_lossy());
    }
    Ok(())
}

/// `1:05`, `1:02:03.5`, `65`, `65.5`
pub fn read_time(text: &str) -> Option<f64> {
    let mut seconds = 0.;
    for part in text.trim().split(':') {
        let n = part.replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.)?;
        seconds = seconds * 60. + n;
    }
    Some(seconds)
}
/// `0:10-0:45`; without an end: to the end of the clip.
pub fn read_range(text: &str) -> Option<(f64, Option<f64>)> {
    let (start, end) = text.trim().split_once(['-', '–', ' ']).unwrap_or((text.trim(), ""));
    let start = if start.trim().is_empty() { 0. } else { read_time(start)? };
    let end = end.trim_matches(['-', '–', ' ']);
    let end = if end.is_empty() { None } else { Some(read_time(end)?) };
    (end.is_none_or(|e| e > start) && (start > 0. || end.is_some())).then_some((start, end))
}
fn trim_args(source: &str, (start, end): (f64, Option<f64>), out: &str) -> Vec<String> {
    let mut args = vec!["-y".to_owned(), "-ss".into(), format!("{start:.3}"), "-i".into(), source.into()];
    if let Some(end) = end {
        args.extend(["-t".into(), format!("{:.3}", end - start)]);
    }
    // Every track as it is: nothing is encoded again, so the file starts at the key frame before `start`. MP4 marks
    // those extra frames as hidden, so players begin at `start`; "-avoid_negative_ts make_zero" would show them.
    args.extend(["-map", "0", "-c", "copy", "-movflags", "+faststart"].map(String::from));
    args.push(out.into());
    args
}
/// A part of the clip as a new file next to it. Blocking.
pub fn trim(source: &Path, range: (f64, Option<f64>)) -> Result<PathBuf, String> {
    let text = source.to_string_lossy();
    let ext = source.extension().map_or("mp4".into(), |e| e.to_string_lossy().into_owned());
    let out = ffmpeg::unique_sibling_path(&text, "edit", &ext);
    let code = ffmpeg::run_simple(&trim_args(&text, range, &out.to_string_lossy()), &AtomicBool::new(false))?;
    if code != 0 || std::fs::metadata(&out).map_or(true, |m| m.len() == 0) {
        let _ = std::fs::remove_file(&out);
        return Err(format!("ffmpeg: {code}"));
    }
    made_from(&out, source);
    Ok(out)
}
/// The clips one after another as a new file next to the first. Blocking.
pub fn merge(sources: &[PathBuf], out: Option<PathBuf>, progress: &dyn Fn(f64)) -> Result<PathBuf, String> {
    let first = sources.first().ok_or_else(|| tr("Editor_MergeHint").to_owned())?;
    let out = out.unwrap_or_else(|| ffmpeg::unique_sibling_path(&first.to_string_lossy(), "montage", "mp4"));
    let paths: Vec<_> = sources.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    clip_merge::run(&paths, &out, &AtomicBool::new(false), &Default::default(), progress)?;
    made_from(&out, first);
    Ok(out)
}
/// The new clip belongs to the same game.
fn made_from(new: &Path, source: &Path) {
    if let Some(store) = ClipMetadataStore::for_user() {
        let old = store.read(&source.to_string_lossy()).unwrap_or_default();
        store.update(&new.to_string_lossy(), |m| {
            m.game = old.game;
            m.exe = old.exe;
            m.edited = true;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn times_and_ranges() {
        assert_eq!(read_time("1:05"), Some(65.));
        assert_eq!(read_time("1:02:03.5"), Some(3723.5));
        assert_eq!(read_time("7,25"), Some(7.25));
        assert_eq!((read_time("1:x"), read_time("-5"), read_time("")), (None, None, None));
        assert_eq!(read_range("0:10-0:45"), Some((10., Some(45.))));
        assert_eq!(read_range(" 0:10 – 0:45 "), Some((10., Some(45.))));
        assert_eq!(read_range("10"), Some((10., None)));
        assert_eq!(read_range("-30"), Some((0., Some(30.))));
        assert_eq!((read_range("45-10"), read_range(""), read_range("0")), (None, None, None));
    }
    #[test]
    fn a_trim_copies_every_track() {
        let args = trim_args("a.mp4", (10., Some(45.)), "b.mp4").join(" ");
        assert!(args.starts_with("-y -ss 10.000 -i a.mp4 -t 35.000 -map 0 -c copy"), "{args}");
        assert!(!args.contains("make_zero"), "the frames before the start would be shown: {args}");
        assert!(!trim_args("a.mp4", (10., None), "b.mp4").contains(&"-t".to_owned()));
    }
    #[test]
    fn a_folder_of_clips() {
        let dir = std::env::temp_dir().join(format!("lag-cli-clips-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder.mp4")).unwrap();
        for name in ["a.mp4", "b.png", "notes.txt"] {
            std::fs::write(dir.join(name), b"1234").unwrap();
        }
        let clips = scan(&dir);
        assert_eq!(clips.len(), 2);
        let video = clips.iter().find(|c| !c.image).unwrap();
        assert_eq!((video.file().as_str(), video.bytes, video.length().as_str()), ("a.mp4", 4, "—"));
        assert!(video.matches("A.MP") && !video.matches("a zebra"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
