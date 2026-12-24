//! `LibraryState`: the page's state on the UI thread and everything that pushes it into `LibraryVM`.

use super::{clip::*, cloud, filter::*, grouping::*, layout::*, scan::*, storage::*, thumbnails::*};
use crate::app_ctx::AppCtx;
use crate::{GameChipData, LibraryCardData, LibraryVM};
use chrono::Local;
use lag_core::metadata::ClipMetadataStore;
use crate::ComponentHandle;
use slint::{Image, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

thread_local! {
    static STATE_REGISTRY: RefCell<HashMap<u64, std::rc::Weak<RefCell<LibraryState>>>> = RefCell::default();
    static NEXT_STATE_ID: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

pub(super) fn register_state(state: &Rc<RefCell<LibraryState>>) -> u64 {
    let id = NEXT_STATE_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    state.borrow_mut().registry_id = id;
    STATE_REGISTRY.with(|r| {
        r.borrow_mut().insert(id, Rc::downgrade(state));
    });
    id
}

pub(super) fn with_registered_state(id: u64, f: impl FnOnce(&mut LibraryState)) {
    let weak = STATE_REGISTRY.with(|r| r.borrow().get(&id).cloned());
    if let Some(st) = weak.and_then(|w| w.upgrade()) {
        if let Ok(mut guard) = st.try_borrow_mut() {
            f(&mut guard);
        }
    }
}

type PreviewRequest = (u64, Vec<(String, String, bool)>);

pub(super) struct LibraryState {
    pub(super) registry_id: u64,
    publish_timer: slint::Timer,
    dirty: RefCell<std::collections::BTreeSet<usize>>,
    previews: HashMap<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    preview_epoch: Arc<AtomicU64>,
    preview_queue: Option<std::sync::mpsc::Sender<PreviewRequest>>,
    pub(super) ctx: Rc<AppCtx>,
    pub(super) ui: crate::Weak<crate::AppWindow>,
    pub(super) meta_store: Option<ClipMetadataStore>,
    pub(super) thumb_cache_dir: PathBuf,
    pub(super) mem_cache: Arc<Mutex<ThumbnailMemCache>>,
    pub(super) refresh_gen: Arc<AtomicU64>,
    pub(super) published_signature: Option<String>,

    pub(super) clips: Vec<ClipEntry>,
    pub(super) clip_path_to_idx: HashMap<String, usize>,
    pub(super) search_text: String,
    pub(super) favorites_only: bool,
    pub(super) game_filter: Option<String>,
    pub(super) selection_anchor: Option<String>,

    pub(super) groups: Vec<DayGroup>,
    pub(super) virtual_rows: Vec<VirtualRow>,
    pub(super) total_content_height: f32,

    pub(super) scroll_y: f32,
    pub(super) viewport_w: f32,
    pub(super) viewport_h: f32,
    pub(super) cols: usize,

    /// `LibraryVM.visible-rows`: row SLOTS, reused while scrolling (see `Slot`)
    pub(super) visible_rows_model: Rc<VecModel<slint_interpreter::Value>>,
    pub(super) slots: Vec<Slot>,
    /// virtual row -> the slot showing it
    pub(super) vrow_slot: HashMap<usize, usize>,
    pub(super) visible_window: (usize, usize),
    pub(super) clip_to_visible_pos: HashMap<usize, (usize, usize)>,

    /// The cloud's view of the library (services/cloud keeps it current).
    pub(super) cloud: crate::services::cloud::CloudLibrary,
    /// Clips the user just deleted from the cloud: hidden until the cloud index no longer lists them.
    pub(super) deleting: std::collections::HashSet<lag_cloud::ClipId>,
    /// The clips the delete dialog is about.
    pub(super) pending_delete: Vec<String>,
}

impl LibraryState {
    pub(super) fn new(ui: &crate::AppWindow, ctx: Rc<AppCtx>) -> Self {
        let thumb_cache_dir = default_thumbnail_cache_dir().unwrap_or_else(|| PathBuf::from("Lag").join("thumbnails"));
        let visible_rows_model = Rc::new(VecModel::default());
        // straight into the interpreted UI (not through the twin, whose conversion makes a new wrapper of a row's
        // cards at every update: the cards would be made again instead of reused)
        {
            use crate::ui_twin::rt::TwinComponent;
            let _ = ui.instance().set_global_property(
                "LibraryVM",
                "visible-rows",
                slint_interpreter::Value::Model(ModelRc::from(visible_rows_model.clone())),
            );
        }

        Self {
            registry_id: 0,
            ctx,
            ui: ui.as_weak(),
            meta_store: ClipMetadataStore::for_user(),
            thumb_cache_dir,
            mem_cache: Arc::new(Mutex::new(ThumbnailMemCache::default())),
            publish_timer: slint::Timer::default(),
            dirty: RefCell::default(),
            previews: HashMap::new(),
            preview_epoch: Arc::new(AtomicU64::new(0)),
            preview_queue: None,
            refresh_gen: Arc::new(AtomicU64::new(0)),
            published_signature: None,
            clips: Vec::new(),
            clip_path_to_idx: HashMap::new(),
            search_text: String::new(),
            favorites_only: false,
            game_filter: None,
            selection_anchor: None,
            groups: Vec::new(),
            virtual_rows: Vec::new(),
            total_content_height: 0.0,
            scroll_y: 0.0,
            viewport_w: 1200.0,
            viewport_h: 700.0,
            cols: columns_for_viewport(1200.0),
            visible_rows_model,
            slots: Vec::new(),
            vrow_slot: HashMap::new(),
            visible_window: (0, 0),
            clip_to_visible_pos: HashMap::new(),
            cloud: Default::default(),
            deleting: Default::default(),
            pending_delete: Vec::new(),
        }
    }

    pub(super) fn publish_clips(&self) {
        self.publish_timer.stop();
        self.dirty.borrow_mut().clear();
        let shared: Vec<crate::app_ctx::SharedClip> = self.clips.iter().map(Into::into).collect();
        self.ctx.set_clips(shared);
    }

    pub(super) fn rebuild_path_index(&mut self) {
        self.clip_path_to_idx.clear();
        for (i, c) in self.clips.iter().enumerate() {
            self.clip_path_to_idx.insert(c.file_path.clone(), i);
        }
    }

    pub(super) fn to_card_data(&self, clip_idx: usize) -> LibraryCardData {
        let c = &self.clips[clip_idx];
        let (thumbnail, has_thumbnail) = match self.previews.get(&c.file_path).or(c.thumbnail.as_ref()) {
            Some(buf) => (Image::from_rgba8(buf.clone()), true),
            None => (Image::default(), false),
        };
        LibraryCardData {
            clip_index: clip_idx as i32,
            file_path: SharedString::from(c.file_path.as_str()),
            title: SharedString::from(c.display_name()),
            time_text: SharedString::from(c.time_hh_mm()),
            game_name: SharedString::from(c.game.as_deref().unwrap_or("")),
            duration_text: SharedString::from(if c.is_image { String::new() } else { c.duration_display() }),
            thumbnail,
            has_thumbnail,
            is_image: c.is_image,
            is_favorite: c.is_favorite,
            is_edited: c.is_edited,
            is_selected: c.is_selected,
            cloud_state: c.cloud.state,
            cloud_progress: c.cloud.progress,
            cloud_only: c.is_cloud_only(),
        }
    }

    /// Tells the library size limit which local clips are safely in a cloud and which are moving.
    pub(super) fn publish_guard(&self) {
        let mut guard = crate::services::cloud::LocalGuard::default();
        for c in self.clips.iter().filter(|c| !c.is_cloud_only()) {
            match c.cloud.state {
                cloud::SYNCED => {
                    guard.in_cloud.insert(c.file_path.to_lowercase());
                }
                3 | 4 => {
                    guard.busy.insert(c.file_path.to_lowercase());
                }
                _ => {}
            }
        }
        crate::services::cloud::set_local_guard(guard);
    }

    /// Joins the clips with the cloud (`self.cloud`). True if cloud-only cards came or went (the caller
    /// rescans, which lays out and hydrates them); otherwise the visible cards are refreshed here.
    pub(super) fn apply_cloud(&mut self, ui: &crate::AppWindow) -> bool {
        let mut cloud = self.cloud.clone();
        // just deleted from the cloud: not shown again while the delete job runs
        for (_, index) in &mut cloud.indexes {
            index.entries.retain(|id, _| !self.deleting.contains(id));
        }
        let still: Vec<_> = self
            .deleting
            .iter()
            .filter(|id| self.cloud.indexes.iter().any(|(_, i)| i.entries.get(id).is_some_and(|e| e.is_live())))
            .copied()
            .collect();
        self.deleting = still.into_iter().collect();
        ui.global::<LibraryVM>().set_cloud_connected(cloud.connected);
        let changed = cloud::merge(&mut self.clips, &cloud, self.meta_store.as_ref());
        self.publish_guard();
        self.rebuild_path_index();
        if changed {
            self.rebuild_view(ui);
            self.publish_clips();
        } else {
            self.refresh_all_visible_cards();
        }
        changed
    }

    /// Puts virtual row `vrow_idx` into `slot`: the slot's cards are updated in place (the card components stay),
    /// then the row itself (y, height, header texts) with the same cards model.
    fn fill_slot(&mut self, slot: usize, vrow_idx: usize) {
        let row = &self.virtual_rows[vrow_idx];
        let (y, height) = (row.y, row.height);
        let mut header = (SharedString::default(), SharedString::default(), SharedString::default());
        match &row.kind {
            VirtualRowKind::Header { label, sub, count } => {
                header = (label.as_str().into(), sub.as_str().into(), count.as_str().into());
            }
            VirtualRowKind::Cards { clip_indices } => {
                let values: Vec<slint_interpreter::Value> =
                    clip_indices.iter().map(|&idx| crate::ui_twin::rt::to_value(self.to_card_data(idx))).collect();
                let cards = &self.slots[slot].cards;
                for (i, v) in values.iter().enumerate() {
                    if i < cards.row_count() {
                        cards.set_row_data(i, v.clone());
                    } else {
                        cards.push(v.clone());
                    }
                }
                while cards.row_count() > values.len() {
                    cards.remove(cards.row_count() - 1);
                }
            }
        }
        self.slots[slot].vrow = Some(vrow_idx);
        let value = self.slots[slot].row_value(y, height, header);
        self.visible_rows_model.set_row_data(slot, value);
    }

    pub(super) fn rebuild_clip_to_visible_pos(&mut self) {
        self.clip_to_visible_pos.clear();
        let (first, last) = self.visible_window;
        for vrow_idx in first..last {
            if let Some(VirtualRow { kind: VirtualRowKind::Cards { clip_indices }, .. }) =
                self.virtual_rows.get(vrow_idx)
            {
                for (col_idx, &clip_idx) in clip_indices.iter().enumerate() {
                    self.clip_to_visible_pos.insert(clip_idx, (vrow_idx, col_idx));
                }
            }
        }
    }

    /// Shows virtual rows `visible_row_range` in row slots. A slot whose row scrolled out gets a row that scrolled
    /// in (of the same kind: a day header or a row of cards), so scrolling makes no new components: only data
    /// changes (owner, 2026-12-04: "плавність рівня гортання сторінки ютубу"; making a row of four cards in the
    /// interpreter was what the frames over 6 ms still spent their time on). Slots with no row wait off screen.
    pub(super) fn sync_visible_window(&mut self, force_rebuild: bool) {
        let (new_first, new_last) = visible_row_range(&self.virtual_rows, self.scroll_y, self.viewport_h);
        if !force_rebuild && (new_first, new_last) == self.visible_window {
            return;
        }
        if force_rebuild {
            // the rows themselves changed (a filter, new clips): every slot is free again
            self.vrow_slot.clear();
            for s in &mut self.slots {
                s.vrow = None;
            }
        }
        // slots whose row left the window are free
        let leaving: Vec<usize> = self.vrow_slot.keys().copied().filter(|v| *v < new_first || *v >= new_last).collect();
        for v in leaving {
            if let Some(slot) = self.vrow_slot.remove(&v) {
                self.slots[slot].vrow = None;
            }
        }
        for vrow_idx in new_first..new_last {
            if self.vrow_slot.contains_key(&vrow_idx) {
                continue;
            }
            let kind = match self.virtual_rows[vrow_idx].kind {
                VirtualRowKind::Header { .. } => 0,
                VirtualRowKind::Cards { .. } => 1,
            };
            let slot = match self.slots.iter().position(|s| s.vrow.is_none() && s.kind == kind) {
                Some(i) => i,
                None => {
                    self.slots.push(Slot::new(kind));
                    let value = self.slots.last().map(Slot::hidden_value).unwrap_or_default();
                    self.visible_rows_model.push(value);
                    self.slots.len() - 1
                }
            };
            self.fill_slot(slot, vrow_idx);
            self.vrow_slot.insert(vrow_idx, slot);
        }
        // the rest wait off screen (their components stay for the next rows)
        for i in 0..self.slots.len() {
            if self.slots[i].vrow.is_none() && !self.slots[i].hidden {
                self.slots[i].hidden = true;
                let v = self.slots[i].hidden_value();
                self.visible_rows_model.set_row_data(i, v);
            }
        }
        self.visible_window = (new_first, new_last);
        self.rebuild_clip_to_visible_pos();
        self.request_previews();
    }

    fn request_previews(&mut self) {
        let epoch = self.preview_epoch.fetch_add(1, Ordering::Relaxed) + 1;
        self.previews.retain(|path, _| {
            self.clip_path_to_idx.get(path).is_some_and(|i| self.clip_to_visible_pos.contains_key(i))
        });
        let missing: Vec<_> = self.clip_to_visible_pos.keys().filter_map(|&idx| {
            let c = &self.clips[idx];
            let thumb = c.thumbnail.as_ref()?;
            (thumb.width().max(thumb.height()) <= 128 && !self.previews.contains_key(&c.file_path))
                .then(|| (c.file_path.clone(), c.thumbnail_path.clone(), c.is_image))
        }).collect();
        if missing.is_empty() {
            return;
        }
        // Only one worker per library. Discard obsolete scroll requests before disk I/O.
        let cache = self.mem_cache.clone();
        let current = self.preview_epoch.clone();
        let id = self.registry_id;
        let tx = self.preview_queue.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<PreviewRequest>();
            let _ = std::thread::Builder::new().name("Lag.Preview".into()).spawn(move || {
                for (generation, jobs) in rx {
                    for (path, file, screenshot) in jobs {
                        if current.load(Ordering::Relaxed) != generation {
                            break;
                        }
                        let file = Path::new(&file);
                        let key = ThumbnailMemCache::key_for(file);
                        let cached = key.as_ref().and_then(|k| cache.lock().ok()?.lookup(k));
                        let pixels = cached.or_else(|| {
                            let buf = decode_image_to_buffer(file, screenshot.then_some(640)).ok()?;
                            if let Ok(mut cache) = cache.lock() {
                                cache.insert(file, buf.clone());
                            }
                            Some(buf)
                        });
                        let Some(buf) = pixels else { continue };
                        let _ = slint::invoke_from_event_loop(move || {
                            with_registered_state(id, |st| {
                                if st.preview_epoch.load(Ordering::Relaxed) != generation {
                                    return;
                                }
                                if let Some(&idx) = st.clip_path_to_idx.get(&path) {
                                    st.previews.insert(path, buf);
                                    st.update_visible_card(idx);
                                }
                            });
                        });
                    }
                }
            });
            tx
        });
        let _ = tx.send((epoch, missing));
    }

    pub(super) fn update_visible_card(&self, clip_idx: usize) {
        if let Some(&(vrow_idx, col_idx)) = self.clip_to_visible_pos.get(&clip_idx) {
            if let Some(&slot) = self.vrow_slot.get(&vrow_idx) {
                self.slots[slot].cards.set_row_data(col_idx, crate::ui_twin::rt::to_value(self.to_card_data(clip_idx)));
            }
        }
    }

    pub(super) fn refresh_all_visible_cards(&self) {
        for (&clip_idx, &(vrow_idx, col_idx)) in &self.clip_to_visible_pos {
            if let Some(&slot) = self.vrow_slot.get(&vrow_idx) {
                self.slots[slot].cards.set_row_data(col_idx, crate::ui_twin::rt::to_value(self.to_card_data(clip_idx)));
            }
        }
    }

    pub(super) fn rebuild_game_chips(&mut self, ui: &crate::AppWindow) {
        let desktop_label = lag_core::i18n::tr("Library_Desktop");
        let chips = build_game_chips(&self.clips, &mut self.game_filter, desktop_label);
        let slint_chips: Vec<GameChipData> = chips
            .into_iter()
            .map(|c| GameChipData {
                label: SharedString::from(c.label),
                filter_key: SharedString::from(c.filter_key),
                is_active: c.is_active,
            })
            .collect();
        ui.global::<LibraryVM>().set_game_chips(ModelRc::from(Rc::new(VecModel::from(slint_chips))));
    }

    pub(super) fn rebuild_groups(&mut self, ui: &crate::AppWindow) {
        let filtered = filter_clips(&self.clips, self.favorites_only, self.game_filter.as_deref(), &self.search_text);
        let today = Local::now().date_naive();
        let fmt = AppDateFormatter;
        self.groups = group_clips_by_day(&filtered, today, &fmt);
        let (vrows, total_h) = layout_virtual_rows(&self.groups, self.cols);
        self.virtual_rows = vrows;
        self.total_content_height = total_h;
        self.scroll_y = self.scroll_y.clamp(0.0, (total_h - self.viewport_h).max(0.0));

        let vm = ui.global::<LibraryVM>();
        vm.set_total_content_height(total_h);
        vm.set_has_clips(!self.clips.is_empty());
        vm.set_has_no_results(!self.clips.is_empty() && self.groups.is_empty());

        self.sync_visible_window(true);
    }

    pub(super) fn rebuild_view(&mut self, ui: &crate::AppWindow) {
        self.rebuild_game_chips(ui);
        self.rebuild_groups(ui);
        let count_str = self.clips.len().to_string();
        let label =
            lag_core::i18n::format("Library_ClipCount", &[&count_str]).unwrap_or_else(|_| format!("{count_str} CLIPS"));
        ui.global::<LibraryVM>().set_clip_count_label(label.into());
    }

    pub(super) fn notify_selection_changed(&self, ui: &crate::AppWindow) {
        let selected_count = self.clips.iter().filter(|c| c.is_selected).count();
        let has_sel = selected_count > 0;
        let vm = ui.global::<LibraryVM>();
        vm.set_has_selection(has_sel);
        let del_word = lag_core::i18n::tr("Library_Delete");
        vm.set_delete_selected_label(format!("{del_word} ({selected_count})").into());
    }

    pub(super) fn clear_selection(&mut self, ui: &crate::AppWindow) {
        let mut any = false;
        for c in &mut self.clips {
            if c.is_selected {
                c.is_selected = false;
                any = true;
            }
        }
        self.selection_anchor = None;
        if any {
            self.refresh_all_visible_cards();
        }
        self.notify_selection_changed(ui);
    }

    pub(super) fn toggle_select_clip(&mut self, ui: &crate::AppWindow, clip_idx: usize) {
        let Some(c) = self.clips.get_mut(clip_idx) else {
            return;
        };
        c.is_selected = !c.is_selected;
        if c.is_selected {
            self.selection_anchor = Some(c.file_path.clone());
        }
        self.update_visible_card(clip_idx);
        self.notify_selection_changed(ui);
    }

    pub(super) fn visible_clip_order(&self) -> Vec<usize> {
        let mut order = Vec::new();
        for g in &self.groups {
            order.extend_from_slice(&g.clip_indices);
        }
        order
    }

    pub(super) fn select_range(&mut self, ui: &crate::AppWindow, target_idx: usize) {
        let order = self.visible_clip_order();
        let Some(to) = order.iter().position(|&idx| idx == target_idx) else {
            return;
        };
        let from = self
            .selection_anchor
            .as_deref()
            .and_then(|anchor_path| self.clip_path_to_idx.get(anchor_path).copied())
            .and_then(|anchor_idx| order.iter().position(|&idx| idx == anchor_idx));

        let Some(from) = from else {
            if let Some(c) = self.clips.get_mut(target_idx) {
                c.is_selected = true;
                self.selection_anchor = Some(c.file_path.clone());
            }
            self.update_visible_card(target_idx);
            self.notify_selection_changed(ui);
            return;
        };

        let (lo, hi) = (from.min(to), from.max(to));
        for (pos, &idx) in order.iter().enumerate() {
            if let Some(c) = self.clips.get_mut(idx) {
                c.is_selected = pos >= lo && pos <= hi;
            }
        }
        self.refresh_all_visible_cards();
        self.notify_selection_changed(ui);
    }

    pub(super) fn select_all(&mut self, ui: &crate::AppWindow) {
        for idx in self.visible_clip_order() {
            if let Some(c) = self.clips.get_mut(idx) {
                c.is_selected = true;
            }
        }
        self.refresh_all_visible_cards();
        self.notify_selection_changed(ui);
    }

    pub(super) fn toggle_favorite(&mut self, ui: &crate::AppWindow, clip_idx: usize) {
        let Some(c) = self.clips.get_mut(clip_idx) else {
            return;
        };
        c.is_favorite = !c.is_favorite;
        let path = c.file_path.clone();
        let fav = c.is_favorite;
        let (cloud_only, cloud_id) = (c.is_cloud_only(), c.cloud_id);
        if let (Some(store), false) = (&self.meta_store, cloud_only) {
            store.set_favorite(&path, fav);
        }
        // other PCs see it; with "upload favorites" a new favorite goes up
        self.ctx.cloud().favorite_changed((!cloud_only).then_some(path.as_str()), cloud_id, fav);
        if self.favorites_only {
            self.rebuild_groups(ui);
        } else {
            self.update_visible_card(clip_idx);
        }
    }

    pub(super) fn delete_clip_by_path(&mut self, file_path: &str) -> bool {
        let Some(&idx) = self.clip_path_to_idx.get(file_path) else {
            return false;
        };
        if self.clips[idx].is_cloud_only() {
            return false;
        }
        let thumb_path = self.clips[idx].thumbnail_path.clone();
        let res: std::io::Result<()> = (|| {
            if Path::new(file_path).exists() {
                std::fs::remove_file(file_path)?;
            }
            if Path::new(&thumb_path).exists() {
                std::fs::remove_file(&thumb_path)?;
            }
            if let Some(ref store) = self.meta_store {
                store.delete(file_path);
            }
            Ok(())
        })();
        if let Err(e) = res {
            log::debug!("Failed to delete clip: {e}");
            return false;
        }
        self.clips.remove(idx);
        self.rebuild_path_index();
        // the cards on screen are known by the old numbers, and the last of them is past the end now: nothing may
        // redraw them until the view is built anew
        self.clip_to_visible_pos.clear();
        true
    }

    pub(super) fn apply_hydration_batch(&mut self, ui: &crate::AppWindow, batch: Vec<HydrateResult>) {
        let _ = ui;
        let mut any_changed = false;
        let mut need_previews = false;
        for item in batch {
            let Some(&idx) = self.clip_path_to_idx.get(&item.file_path) else {
                continue;
            };
            let c = &mut self.clips[idx];
            let mut changed = false;
            if let Some(buf) = item.buffer {
                if let Some(full) = item.large {
                    if self.clip_to_visible_pos.contains_key(&idx) {
                        self.previews.insert(c.file_path.clone(), full);
                    }
                } else if self.clip_to_visible_pos.contains_key(&idx) && buf.width().max(buf.height()) <= 128 {
                    need_previews = true;
                }
                c.thumbnail = Some(buf);
                changed = true;
            }
            if item.duration_ticks > 0 && c.duration_ticks != item.duration_ticks {
                c.duration_ticks = item.duration_ticks;
                changed = true;
            }
            if changed {
                any_changed = true;
                self.dirty.get_mut().insert(idx);
                self.update_visible_card(idx);
            }
        }
        if need_previews {
            self.request_previews();
        }
        // Visible cards are updated immediately. Coalesce incremental Player/Editor updates
        // without postponing the first deadline on a continuous stream of results.
        if any_changed && !self.publish_timer.running() {
            let id = self.registry_id;
            self.publish_timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(50), move || {
                with_registered_state(id, |st| {
                    let dirty = st.dirty.take();
                    let changes = dirty.iter().filter_map(|&i| st.clips.get(i).map(|c| (i, c.into()))).collect();
                    if st.clips.len() != st.ctx.clips().len() || !st.ctx.patch_clips(changes) {
                        st.publish_clips();
                    }
                });
            });
        }
    }

    pub(super) fn on_viewport_changed(&mut self, scroll_y: f32, viewport_w: f32, viewport_h: f32) {
        let new_w = viewport_w.max(300.0);
        let new_h = viewport_h.max(200.0);
        let new_cols = columns_for_viewport(new_w);
        self.scroll_y = scroll_y.max(0.0);
        self.viewport_w = new_w;
        self.viewport_h = new_h;

        if new_cols != self.cols {
            self.cols = new_cols;
            let (vrows, total_h) = layout_virtual_rows(&self.groups, self.cols);
            self.virtual_rows = vrows;
            self.total_content_height = total_h;
            if let Some(ui) = self.ui.upgrade() {
                ui.global::<LibraryVM>().set_total_content_height(total_h);
            }
            self.sync_visible_window(true);
        } else {
            self.sync_visible_window(false);
        }
    }

    pub(super) fn update_free_space(ui: &crate::AppWindow, library_dir: &Path) {
        if let Some((used_display, bar_width)) = query_drive_usage_display(library_dir) {
            let vm = ui.global::<LibraryVM>();
            vm.set_used_space_display(used_display.into());
            vm.set_used_space_bar_width(bar_width);
        }
    }

    pub(super) fn start_refresh(state_rc: &Rc<RefCell<Self>>) {
        let (my_gen, refresh_gen, settings, meta_store, thumb_cache_dir, mem_cache, ui_weak, state_id) = {
            let st = state_rc.borrow();
            let my_gen = st.refresh_gen.fetch_add(1, Ordering::AcqRel) + 1;
            (
                my_gen,
                Arc::clone(&st.refresh_gen),
                st.ctx.settings(),
                st.meta_store.clone(),
                st.thumb_cache_dir.clone(),
                Arc::clone(&st.mem_cache),
                st.ui.clone(),
                st.registry_id,
            )
        };

        if let Some(ui) = ui_weak.upgrade() {
            ui.global::<LibraryVM>().set_is_loading(true);
        }

        let library_dir = resolve_library_dir(&settings);
        let auto_cleanup = settings.auto_cleanup_enabled;
        let max_gb = settings.max_library_size_gb;

        let _ = std::thread::Builder::new().name("lag-lib-scan".into()).spawn(move || {
            let canceled = || refresh_gen.load(Ordering::Acquire) != my_gen;
            let scan_res =
                scan_library_phase1(&library_dir, meta_store.as_ref(), &thumb_cache_dir, &mem_cache, &canceled);
            if canceled() {
                return;
            }
            let (built, signature) = match scan_res {
                Ok(v) => v,
                Err(e) => {
                    log::debug!("[Library] scan failed: {e}");
                    let _ = slint::invoke_from_event_loop(move || {
                        if refresh_gen.load(Ordering::Acquire) == my_gen {
                            if let Some(ui) = ui_weak.upgrade() {
                                LibraryState::update_free_space(&ui, &library_dir);
                                ui.global::<LibraryVM>().set_is_loading(false);
                            }
                        }
                    });
                    return;
                }
            };

            let _ = slint::invoke_from_event_loop(move || {
                if refresh_gen.load(Ordering::Acquire) != my_gen {
                    return;
                }
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                let weak_st = STATE_REGISTRY.with(|r| r.borrow().get(&state_id).cloned());
                let Some(st_rc) = weak_st.and_then(|w| w.upgrade()) else {
                    return;
                };

                let tasks_and_hk: Option<(Vec<HydrateTask>, bool)> = {
                    let mut st = st_rc.borrow_mut();
                    let unchanged = st.published_signature.as_deref().is_some_and(|prev| prev == signature)
                        && st.clips.iter().filter(|c| !c.is_cloud_only()).count() == built.len();

                    if unchanged {
                        let pending: Vec<HydrateTask> = st
                            .clips
                            .iter()
                            .filter(|c| c.thumbnail.is_none() || (!c.is_image && c.duration_ticks <= 0))
                            .map(|c| HydrateTask {
                                file_path: c.file_path.clone(),
                                thumbnail_path: c.thumbnail_path.clone(),
                                is_image: c.is_image,
                                duration_ticks: c.duration_ticks,
                                has_thumbnail: c.thumbnail.is_some(),
                            })
                            .collect();
                        LibraryState::update_free_space(&ui, &library_dir);
                        ui.global::<LibraryVM>().set_is_loading(false);
                        if pending.is_empty() {
                            None
                        } else {
                            Some((pending, false))
                        }
                    } else {
                        // cloud cards from before keep their decoded thumbnails
                        let cloud_cards: Vec<ClipEntry> = st.clips.iter().filter(|c| c.is_cloud_only()).cloned().collect();
                        st.previews.clear();
                        st.clips = built;
                        st.clips.extend(cloud_cards);
                        let cloud_view = st.cloud.clone();
                        let store = st.meta_store.clone();
                        cloud::merge(&mut st.clips, &cloud_view, store.as_ref());
                        st.publish_guard();
                        ui.global::<LibraryVM>().set_cloud_connected(cloud_view.connected);
                        let tasks: Vec<HydrateTask> = st
                            .clips
                            .iter()
                            .filter(|c| c.thumbnail.is_none() || (!c.is_image && c.duration_ticks <= 0))
                            .map(|c| HydrateTask {
                                file_path: c.file_path.clone(),
                                thumbnail_path: c.thumbnail_path.clone(),
                                is_image: c.is_image,
                                duration_ticks: c.duration_ticks,
                                has_thumbnail: c.thumbnail.is_some(),
                            })
                            .collect();
                        st.rebuild_path_index();
                        st.selection_anchor = None;
                        st.published_signature = Some(signature);
                        st.rebuild_view(&ui);
                        st.publish_clips();
                        LibraryState::update_free_space(&ui, &library_dir);
                        st.notify_selection_changed(&ui);
                        ui.global::<LibraryVM>().set_is_loading(false);
                        Some((tasks, true))
                    }
                };

                if let Some((tasks, run_housekeeping)) = tasks_and_hk {
                    start_phase2_hydration(
                        HydrationJob {
                            my_gen,
                            refresh_gen,
                            library_dir,
                            thumb_cache_dir,
                            meta_store,
                            auto_cleanup,
                            max_gb,
                            run_housekeeping,
                            mem_cache,
                            tasks,
                        },
                        ui_weak,
                        st_rc,
                    );
                }
            });
        });
    }
}

/// One reusable row of `LibraryVM.visible-rows`: a day header (kind 0) or a row of cards (kind 1). Its cards model
/// stays the same object for the slot's whole life, so the card components in it are reused, not made again.
pub(super) struct Slot {
    pub(super) kind: i32,
    pub(super) vrow: Option<usize>,
    pub(super) cards: Rc<VecModel<slint_interpreter::Value>>,
    /// parked off screen (no row)
    pub(super) hidden: bool,
}

impl Slot {
    fn new(kind: i32) -> Self {
        Self { kind, vrow: None, cards: Rc::new(VecModel::default()), hidden: true }
    }

    /// The `LibraryRowData` value of this slot (the same cards model every time).
    fn row_value(&mut self, y: f32, height: f32, header: (SharedString, SharedString, SharedString)) -> slint_interpreter::Value {
        use slint_interpreter::Value;
        self.hidden = false;
        let fields = [
            ("kind", Value::Number(self.kind as f64)),
            ("y", Value::Number(y as f64)),
            ("height", Value::Number(height as f64)),
            ("header-label", Value::String(header.0)),
            ("header-sub", Value::String(header.1)),
            ("header-count", Value::String(header.2)),
            ("cards", Value::Model(ModelRc::from(self.cards.clone()))),
        ];
        Value::Struct(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    /// The slot parked far above the content (its components stay for later rows).
    fn hidden_value(&self) -> slint_interpreter::Value {
        use slint_interpreter::Value;
        let fields = [
            ("kind", Value::Number(self.kind as f64)),
            ("y", Value::Number(-100_000.0)),
            ("height", Value::Number(0.0)),
            ("header-label", Value::String(SharedString::default())),
            ("header-sub", Value::String(SharedString::default())),
            ("header-count", Value::String(SharedString::default())),
            ("cards", Value::Model(ModelRc::from(self.cards.clone()))),
        ];
        Value::Struct(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
}
