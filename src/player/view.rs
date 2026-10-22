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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_is_the_fallback_view() {
        assert_eq!(View::from_flags(ViewFlags::default()), View::Player);
    }

    #[test]
    fn overlays_take_priority_in_order() {
        let all = ViewFlags {
            setup: true,
            transcript: true,
            suggestion: true,
            playlist: true,
            sidebar: true,
            search: true,
        };
        assert_eq!(View::from_flags(all), View::Setup);

        let no_setup = ViewFlags {
            setup: false,
            ..all
        };
        assert_eq!(View::from_flags(no_setup), View::Transcript);

        let transcript_only = ViewFlags {
            transcript: true,
            ..ViewFlags::default()
        };
        assert_eq!(View::from_flags(transcript_only), View::Transcript);

        let search_only = ViewFlags {
            search: true,
            ..ViewFlags::default()
        };
        assert_eq!(View::from_flags(search_only), View::Search);
    }
}
