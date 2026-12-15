#[cfg(test)]
#[path = "../../test/view_test.rs"]
mod tests;

/// Which pane currently owns keyboard input.
///
/// The panes are mutually exclusive overlays on top of the player; the
/// highest-priority open pane is the active state for this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Setup,
    Transcript,
    Suggestion,
    Playlist,
    Sidebar,
    Search,
    Player,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ViewFlags {
    pub(super) setup: bool,
    pub(super) transcript: bool,
    pub(super) suggestion: bool,
    pub(super) playlist: bool,
    pub(super) sidebar: bool,
    pub(super) search: bool,
}

impl View {
    pub(super) fn from_flags(flags: ViewFlags) -> Self {
        if flags.setup {
            Self::Setup
        } else if flags.transcript {
            Self::Transcript
        } else if flags.suggestion {
            Self::Suggestion
        } else if flags.playlist {
            Self::Playlist
        } else if flags.sidebar {
            Self::Sidebar
        } else if flags.search {
            Self::Search
        } else {
            Self::Player
        }
    }
}
