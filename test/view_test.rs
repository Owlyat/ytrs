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
