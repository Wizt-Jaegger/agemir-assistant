//! Cross-platform MPRIS2 / media session selection logic.

use emi_core::MediaPlayerTarget;

const BROWSER_KEYWORDS: &[&str] = &[
    "firefox",
    "chromium",
    "chrome",
    "brave",
    "vivaldi",
    "edge",
    "zen",
    "opera",
    "librewolf",
    "youtube",
];

/// Snapshot of a discovered MPRIS2 media player used for deterministic target ranking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MprisPlayerInfo {
    pub bus_name: String,
    pub identity: String,
    pub playback_status: String,
    pub title: String,
    pub artist: String,
}

impl MprisPlayerInfo {
    /// Returns true if the player has any track title or artist metadata.
    pub fn has_metadata(&self) -> bool {
        !self.title.trim().is_empty() || !self.artist.trim().is_empty()
    }

    /// Formats a human-readable now-playing status line.
    pub fn format_now_playing(&self) -> String {
        let status = if self.playback_status.trim().is_empty() {
            "Unknown"
        } else {
            self.playback_status.trim()
        };
        let label = if !self.identity.trim().is_empty() {
            self.identity.trim()
        } else {
            self.bus_name.trim()
        };
        let title = self.title.trim();
        let artist = self.artist.trim();
        match (title.is_empty(), artist.is_empty()) {
            (false, false) => format!("{status}: {title} - {artist} ({label})"),
            (false, true) => format!("{status}: {title} ({label})"),
            (true, false) => format!("{status}: {artist} ({label})"),
            (true, true) => format!("{status} ({label})"),
        }
    }
}

/// Selects the index of the best matching player for `target`, filtering out ghost/empty nodes.
///
/// For [`MediaPlayerTarget::Auto`], prefers `Playing` > Spotify > active browser media.
pub fn select_mpris_player_index(
    players: &[MprisPlayerInfo],
    target: MediaPlayerTarget,
) -> Option<usize> {
    players
        .iter()
        .enumerate()
        .filter(|(_, p)| !is_ghost_node(p))
        .filter_map(|(idx, p)| score_player(p, target).map(|score| (score, idx)))
        .max_by_key(|(score, _)| *score)
        .map(|(_, idx)| idx)
}

/// Selects the best matching player for `target`, filtering out ghost/empty nodes.
///
/// For [`MediaPlayerTarget::Auto`], prefers `Playing` > Spotify > active browser media.
pub fn select_mpris_player(
    players: &[MprisPlayerInfo],
    target: MediaPlayerTarget,
) -> Option<&MprisPlayerInfo> {
    select_mpris_player_index(players, target).map(|idx| &players[idx])
}

fn is_ghost_node(player: &MprisPlayerInfo) -> bool {
    if player.bus_name.trim().is_empty() {
        return true;
    }
    let is_active = player.playback_status.eq_ignore_ascii_case("Playing")
        || player.playback_status.eq_ignore_ascii_case("Paused");
    !player.has_metadata() && !is_active
}

fn is_spotify(player: &MprisPlayerInfo) -> bool {
    let bus = player.bus_name.to_ascii_lowercase();
    let id = player.identity.to_ascii_lowercase();
    bus.contains("spotify") || id.contains("spotify")
}

fn is_browser(player: &MprisPlayerInfo) -> bool {
    let bus = player.bus_name.to_ascii_lowercase();
    let id = player.identity.to_ascii_lowercase();
    BROWSER_KEYWORDS
        .iter()
        .any(|kw| bus.contains(kw) || id.contains(kw))
}

fn is_ytmusic(player: &MprisPlayerInfo) -> bool {
    let fields = [
        player.bus_name.as_str(),
        player.identity.as_str(),
        player.title.as_str(),
        player.artist.as_str(),
    ];
    fields.iter().any(|f| {
        let lower = f.to_ascii_lowercase();
        lower.contains("yt music") || lower.contains("ytmusic") || lower.contains("youtube")
    })
}

fn playback_score(player: &MprisPlayerInfo) -> u32 {
    if player.playback_status.eq_ignore_ascii_case("Playing") {
        100
    } else if player.playback_status.eq_ignore_ascii_case("Paused") {
        10
    } else {
        0
    }
}

fn score_player(player: &MprisPlayerInfo, target: MediaPlayerTarget) -> Option<u32> {
    let status = playback_score(player);
    let meta = u32::from(player.has_metadata());
    match target {
        MediaPlayerTarget::Auto => {
            let kind_bonus = if is_spotify(player) {
                5
            } else if is_browser(player) {
                3
            } else {
                1
            };
            Some(status + kind_bonus + meta)
        }
        MediaPlayerTarget::Spotify => is_spotify(player).then_some(status + meta),
        MediaPlayerTarget::Browser => is_browser(player).then_some(status + meta),
        MediaPlayerTarget::YtMusic => {
            if is_ytmusic(player) {
                Some(200 + status + meta)
            } else if is_browser(player) {
                Some(status + meta)
            } else {
                None
            }
        }
    }
}
