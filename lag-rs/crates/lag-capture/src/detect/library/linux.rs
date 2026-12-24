use super::{as_root, json_text};
use std::{collections::HashSet, path::PathBuf};

/// Windows keeps such a list; the Linux desktops do not.
pub(super) fn read_windows_game_list() -> HashSet<String> {
    HashSet::new()
}
/// Where Heroic (Epic, GOG, Amazon) has put its games: they may be anywhere.
pub(super) fn read_launcher_roots() -> Vec<String> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let lists =
        ["legendaryConfig/legendary/installed.json", "gog_store/installed.json", "nile_config/nile/installed.json"];
    let mut roots = Vec::new();
    for heroic in [".config/heroic", ".var/app/com.heroicgameslauncher.hgl/config/heroic"] {
        for list in lists {
            let text = std::fs::read_to_string(home.join(heroic).join(list)).unwrap_or_default();
            roots.extend(folders(&text).filter(|f| !home.starts_with(f)).filter_map(|f| as_root(&f)));
        }
    }
    roots
}
fn folders(json: &str) -> impl Iterator<Item = String> + '_ {
    let key = if json.contains("\"install_path\"") { "install_path" } else { "path" };
    json.split('{').filter_map(move |game| json_text(game, key))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn heroic_lists_its_games() {
        let epic = r#"{"Sugar": {"app_name": "Sugar", "install_path": "/mnt/games/rocketleague", "size": 1},
            "Fortnite": {"base": {"x": 1}, "install_path": "/home/me/Games/Heroic/Fort \"nite\""}}"#;
        assert_eq!(
            folders(epic).collect::<Vec<_>>(),
            ["/mnt/games/rocketleague", "/home/me/Games/Heroic/Fort \"nite\""]
        );
        assert_eq!(folders("").count(), 0);
        assert_eq!(as_root("/mnt/games/rocketleague").as_deref(), Some("\\mnt\\games\\rocketleague\\"));
    }
}
