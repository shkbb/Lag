//! Editor preview on the player's v2 engine (owner, 2026-11-17: "the editor is dead").
//!
//! The video is a native child window inside the main window (mpv `wid`, vo=gpu-next, d3d11, hwdec) placed at the
//! video rect of the preview stage and clipped to the stage. Slint cannot draw over a child window, so everything
//! that sits on top of the video (crop shades, frame outline, crop box + handles, captions, the deselect chip) is
//! drawn by `EditorOverlayWindow`: a transparent, non-activating window owned by the main window and kept exactly
//! over the stage. Its callbacks go straight back to `EditorVM`, so the editor logic did not change.
//!
//! Linux (`native/linux.rs`): mpv draws into the stage itself, with the same frame and handles drawn by the page.

use super::model::EditModel;

#[cfg(windows)]
#[path = "native/windows.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "native/linux.rs"]
mod os;
#[cfg(windows)]
pub(crate) use os::overlay_for_checks;
pub(crate) use os::{set_resync, EditorHost, NATIVE};

#[cfg_attr(target_os = "linux", allow(dead_code))]
const STAGE_BORDER: f32 = 1.0;

/// Aspect-fit of `aspect` inside `sw` x `sh` (same as EditorStageOverlay's fit-x/y/w/h).
pub fn fit(sw: f32, sh: f32, aspect: f32) -> (f32, f32, f32, f32) {
    if sw <= 0.0 || sh <= 0.0 || aspect <= 0.0 || !aspect.is_finite() {
        return (0.0, 0.0, sw.max(0.0), sh.max(0.0));
    }
    if sw / aspect > sh {
        let w = sh * aspect;
        ((sw - w) / 2.0, 0.0, w, sh)
    } else {
        let h = sw / aspect;
        (0.0, (sh - h) / 2.0, sw, h)
    }
}

/// The video rect inside a `sw` x `sh` stage (logical px), exactly where the old Slint Image was drawn:
/// the reference box while cropping, else the reframe box.
pub fn video_rect_in_stage(model: &EditModel, sw: f32, sh: f32) -> (f32, f32, f32, f32) {
    let ref_aspect = if model.crop_tool_active {
        model.display_source_aspect_raw() as f32
    } else {
        model.display_frame_aspect() as f32
    };
    let (rx, ry, rw, rh) = fit(sw, sh, ref_aspect);
    if model.crop_tool_active {
        return (rx, ry, rw, rh);
    }
    let (nx, ny, nw, nh) = model.display_edit_norm();
    (rx + nx as f32 * rw, ry + ny as f32 * rh, nw as f32 * rw, nh as f32 * rh)
}

/// Part of the stage (logical px, stage-relative) where the preview video may show, and whether that part keeps
/// the stage card's rounded top corners.
///
/// While the frame is being edited (`editing`: crop tool, or the reframe box selected) the whole stage shows the
/// video and the overlay dims what lies outside the frame. Otherwise only the export frame shows, so the preview
/// is exactly what the export contains. Owner, 2026-11-18, "9:16 works like a cripple": the native surface was
/// clipped to the stage, so a 9:16 frame over a 21:9 clip still showed the whole wide picture.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn visible_rect(sw: f32, sh: f32, frame: (f32, f32, f32, f32), editing: bool) -> ((f32, f32, f32, f32), bool) {
    // the video sits 1 px inside the card border (top, left, right; the bottom joins the controls row)
    let inset = (STAGE_BORDER, STAGE_BORDER, (sw - 2.0 * STAGE_BORDER).max(0.0), (sh - STAGE_BORDER).max(0.0));
    if editing {
        return (inset, true);
    }
    let (fx, fy, fw, fh) = frame;
    let left = fx.max(inset.0);
    let top = fy.max(inset.1);
    let right = (fx + fw).min(inset.0 + inset.2);
    let bottom = (fy + fh).min(inset.1 + inset.3);
    let rect = (left, top, (right - left).max(0.0), (bottom - top).max(0.0));
    // a frame narrower or lower than the card has square corners: rounding them would cut the picture
    let fills = (rect.2 - inset.2).abs() < 1.0 && (rect.3 - inset.3).abs() < 1.0;
    (rect, fills)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_letterboxes_and_pillarboxes() {
        assert_eq!(fit(1000.0, 500.0, 2.0), (0.0, 0.0, 1000.0, 500.0));
        assert_eq!(fit(1000.0, 1000.0, 2.0), (0.0, 250.0, 1000.0, 500.0));
        assert_eq!(fit(1000.0, 250.0, 2.0), (250.0, 0.0, 500.0, 250.0));
        assert_eq!(fit(0.0, 100.0, 2.0), (0.0, 0.0, 0.0, 100.0));
    }

    #[test]
    fn preview_shows_only_the_export_frame() {
        let (sw, sh) = (801.0, 451.0);
        // 9:16 frame in a wide stage: only the narrow frame is visible, square corners
        let frame = fit(sw, sh, 9.0 / 16.0);
        let (r, rounded) = visible_rect(sw, sh, frame, false);
        assert!((r.2 - frame.2).abs() < 0.01 && (r.0 - frame.0).abs() < 0.01, "{r:?} vs {frame:?}");
        assert!(!rounded);
        // editing the frame: the whole stage, rounded like the card
        assert_eq!(visible_rect(sw, sh, frame, true), ((1.0, 1.0, 799.0, 450.0), true));
        // a frame that fills the stage keeps the rounded card corners
        let full = fit(sw, sh, sw / sh);
        assert!(visible_rect(sw, sh, full, false).1);
    }
}
