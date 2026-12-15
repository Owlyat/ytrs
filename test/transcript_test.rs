use super::*;
use std::path::PathBuf;

#[test]
fn transcript_file_detection() {
    assert!(is_transcript_file(&PathBuf::from("subtitle_en.srt")));
    assert!(is_transcript_file(&PathBuf::from("sub.VTT".to_lowercase())));
    assert!(is_transcript_file(&PathBuf::from("a.ass")));
    assert!(!is_transcript_file(&PathBuf::from("song.mp3")));
    assert!(!is_transcript_file(&PathBuf::from("video.mp4")));
    assert!(!is_transcript_file(&PathBuf::from("noext")));
}

#[test]
fn transcript_lang_from_our_filenames() {
    assert_eq!(
        transcript_lang_from_name(&PathBuf::from("subtitle_en.srt")),
        "en"
    );
    assert_eq!(
        transcript_lang_from_name(&PathBuf::from("subtitle_fr.srv3")),
        "fr"
    );
    assert_eq!(transcript_lang_from_name(&PathBuf::from("other.srt")), "");
}
