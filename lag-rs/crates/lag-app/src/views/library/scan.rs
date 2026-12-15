//! Phase 1 of loading the library: enumerate the folder, sidecars, memory-cached thumbnails.

use super::clip::*;
use chrono::{Local, NaiveDateTime};
use lag_core::metadata::ClipMetadataStore;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::collections::{HashMap, VecDeque};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// This bounds cache ownership only. Visible cards may still share these pixels.
const THUMB_CACHE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub struct ThumbnailMemCache {
    map: HashMap<String, SharedPixelBuffer<Rgba8Pixel>>,
    insertion_order: VecDeque<String>,
    bytes: usize,
}

impl ThumbnailMemCache {
    pub fn key_for(thumb_path: &Path) -> Option<String> {
        let meta = std::fs::metadata(thumb_path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let ticks = meta.last_write_time() as i64 + DOTNET_WINDOWS_FILETIME_TICKS_OFFSET;
        Some(format!("{}|{ticks}", thumb_path.to_string_lossy()))
    }

    pub(super) fn lookup(&self, key: &str) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
        self.map.get(key).cloned()
    }

    #[cfg(test)]
    pub fn get(&self, thumb_path: &Path) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
        let key = Self::key_for(thumb_path)?;
        self.map.get(&key).cloned()
    }

    pub fn insert(&mut self, thumb_path: &Path, buf: SharedPixelBuffer<Rgba8Pixel>) {
        let Some(key) = Self::key_for(thumb_path) else {
            return;
        };
        self.insert_key(key, buf, THUMB_CACHE_BYTES);
    }

    fn insert_key(&mut self, key: String, buf: SharedPixelBuffer<Rgba8Pixel>, budget: usize) {
        let size = buf.as_bytes().len();
        if let Some(old) = self.map.remove(&key) {
            self.bytes -= old.as_bytes().len();
            self.insertion_order.retain(|k| k != &key);
        }
        if size > budget {
            return;
        }
        while self.bytes > budget - size || self.map.len() >= THUMB_CACHE_LIMIT {
            let oldest = self.insertion_order.pop_front().expect("cache order matches entries");
            self.bytes -= self.map.remove(&oldest).expect("queued thumbnail").as_bytes().len();
        }
        self.bytes += size;
        self.insertion_order.push_back(key.clone());
        self.map.insert(key, buf);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

#[test]
fn cache_evicts_only_as_needed_and_accounts_for_replacement() {
    let mut cache = ThumbnailMemCache::default();
    let pixels = |width| SharedPixelBuffer::<Rgba8Pixel>::new(width, 1);
    cache.insert_key("a".into(), pixels(2), 16);
    cache.insert_key("b".into(), pixels(2), 16);
    cache.insert_key("c".into(), pixels(1), 16);
    assert!(!cache.map.contains_key("a"));
    assert_eq!(cache.bytes, 12);
    cache.insert_key("b".into(), pixels(1), 16);
    assert_eq!(cache.bytes, 8);
    assert_eq!(cache.insertion_order.len(), 2);
    cache.insert_key("big".into(), pixels(5), 16);
    assert_eq!(cache.len(), 2);
    cache.insert_key("d".into(), pixels(4), 16);
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.bytes, 16);
}

/// Phase 1 scan: top-level media enumeration, CreationTime descending sort, sidecars, and memory-cache lookup.
pub fn scan_library_phase1(
    library_dir: &Path,
    meta_store: Option<&ClipMetadataStore>,
    thumb_cache_dir: &Path,
    mem_cache: &Mutex<ThumbnailMemCache>,
    is_canceled: &dyn Fn() -> bool,
) -> std::io::Result<(Vec<ClipEntry>, String)> {
    if !library_dir.exists() {
        std::fs::create_dir_all(library_dir)?;
        return Ok((Vec::new(), String::new()));
    }

    struct ScannedFile {
        path: PathBuf,
        rank: usize,
        creation_ft: u64,
        created_local: NaiveDateTime,
        last_write_ticks: i64,
        len: i64,
    }

    let mut files = Vec::new();
    for entry in std::fs::read_dir(library_dir)? {
        if is_canceled() {
            return Ok((Vec::new(), String::new()));
        }
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Some(rank) = pattern_rank(&path) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let creation_ft = meta.creation_time();
        let created_local =
            meta.created().map(|st| chrono::DateTime::<Local>::from(st).naive_local()).unwrap_or_default();
        let last_write_ticks = meta.last_write_time() as i64 + DOTNET_WINDOWS_FILETIME_TICKS_OFFSET;
        files.push(ScannedFile { path, rank, creation_ft, created_local, last_write_ticks, len: meta.len() as i64 });
    }

    // OrderByDescending CreationTime, preserving pattern order on ties (LibraryViewModel.cs:197-200, 391).
    files.sort_by(|a, b| b.creation_ft.cmp(&a.creation_ft).then_with(|| a.rank.cmp(&b.rank)));

    let compact = files.len() > super::thumbnails::COMPACT_AFTER;
    let mut clips = Vec::with_capacity(files.len());
    let mut sig = String::with_capacity(files.len() * 64);

    for f in files {
        if is_canceled() {
            break;
        }
        let file_path = f.path.to_string_lossy().into_owned();
        let is_img = is_image_file(&f.path);

        sig.push_str(&file_path);
        sig.push('|');
        sig.push_str(&f.len.to_string());
        sig.push('|');
        sig.push_str(&f.last_write_ticks.to_string());
        sig.push('\n');

        let sidecar = meta_store.and_then(|s| s.read(&file_path));
        let stem = f.path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let edited = sidecar.as_ref().is_some_and(|m| m.edited) || contains_ignore_case(stem, "-edit");

        let thumb_path = if is_img {
            file_path.clone()
        } else {
            thumbnail_cache_path(thumb_cache_dir, &file_path).to_string_lossy().into_owned()
        };

        // The directory enumeration already returned the screenshot's timestamp.
        // Keep disk I/O outside the lock shared with hydration workers.
        let key = if is_img {
            Some(format!("{}|{}", thumb_path, f.last_write_ticks))
        } else {
            // A replaced video invalidates its older JPEG even if the JPEG's key is cached.
            std::fs::metadata(&thumb_path).ok().filter(|m| m.is_file()).and_then(|m| {
                let ticks = m.last_write_time() as i64 + DOTNET_WINDOWS_FILETIME_TICKS_OFFSET;
                (ticks >= f.last_write_ticks).then(|| format!("{thumb_path}|{ticks}"))
            })
        };
        let cached_thumb = key.and_then(|key| mem_cache.lock().ok()?.map.get(&key).cloned());

        let cloud_id = sidecar.as_ref().and_then(|m| m.cloud_id.as_deref()).and_then(lag_cloud::ClipId::parse);
        let duration_ticks = sidecar
            .as_ref()
            .and_then(|m| m.duration_seconds)
            .filter(|&s| s > 0.0 && s.is_finite())
            .map_or(0, |s| (s * 10_000_000.0).round() as i64);

        clips.push(ClipEntry {
            is_selected: false,
            is_favorite: sidecar.as_ref().is_some_and(|m| m.favorite),
            // normalized at read time too, so clips recorded before the fix join their game's group
            game: sidecar
                .as_ref()
                .and_then(|m| m.game.as_deref())
                .map(lag_core::metadata::normalize_game_name)
                .filter(|g| !g.is_empty()),
            exe: sidecar.and_then(|m| m.exe),
            is_edited: edited,
            is_image: is_img,
            file_path,
            thumbnail_path: thumb_path,
            thumbnail: cached_thumb.map(|b| if compact { super::thumbnails::sidebar_preview(&b) } else { b }),
            duration_ticks,
            created_date: f.created_local,
            file_size: f.len,
            cloud_id,
            cloud: Default::default(),
        });
    }

    Ok((clips, sig))
}
