use super::*;

#[test]
fn presets_resolve_and_fallback() {
    assert_eq!(Theme::preset("tokyonight").player.bg, "#1a1b26");
    assert_eq!(Theme::preset("groovebox").player.gauge_fill, "#fabd2f");
    // Unknown names fall back to default (and keep the requested name out).
    let fallback = Theme::preset("nope");
    assert_eq!(fallback.player.bg, Theme::preset("default").player.bg);
}

#[test]
fn every_preset_is_complete() {
    // Guards future additions: each listed name resolves to full tables.
    for name in Theme::preset_names() {
        let theme = Theme::preset(name);
        assert_eq!(theme.preset, name, "preset name mismatch");
        for color in [
            &theme.player.bg,
            &theme.player.fg,
            &theme.player.gauge_fill,
            &theme.player.gauge_bg,
            &theme.sidebar.bg,
            &theme.sidebar.fg,
            &theme.sidebar.highlight_bg,
            &theme.sidebar.highlight_fg,
        ] {
            assert!(!color.is_empty(), "preset {name} has an empty color");
        }
    }
}

#[test]
fn preset_names_cycle() {
    let names = Theme::preset_names();
    assert!(names.contains(&"default"));
    assert!(names.contains(&"groovebox"));
    assert!(names.contains(&"tokyonight"));
    assert_eq!(Theme::next_preset_name("default"), names[1]);
    assert_eq!(Theme::next_preset_name(names[names.len() - 1]), names[0]);
    assert_eq!(Theme::next_preset_name("unknown"), names[1]);
}

#[test]
fn file_overrides_preset_partially() {
    let file: Theme = toml::from_str(
        r##"
            preset = "tokyonight"
            [player]
            gauge_fill = "#ff9e64"
            "##,
    )
    .unwrap();
    let mut theme = Theme::preset(&file.preset);
    Theme::overlay(&mut theme, file);
    // Override applied…
    assert_eq!(theme.player.gauge_fill, "#ff9e64");
    // …preset kept everywhere else.
    assert_eq!(theme.player.bg, "#1a1b26");
    assert_eq!(theme.sidebar.highlight_bg, "#7aa2f7");
}

#[test]
fn empty_file_means_defaults() {
    let file: Theme = toml::from_str("").unwrap();
    assert_eq!(file.preset, "default");
    let mut theme = Theme::preset(&file.preset);
    Theme::overlay(&mut theme, file);
    assert_eq!(theme.player.bg, Theme::preset("default").player.bg);
}

#[test]
fn config_dir_is_platform_appropriate() {
    let dir = ytrs_config_dir();
    assert_eq!(dir.file_name().unwrap(), "ytrs");
    #[cfg(target_os = "macos")]
    assert!(dir.to_string_lossy().contains("Application Support"));
    #[cfg(target_os = "linux")]
    if std::env::var("XDG_CONFIG_HOME").is_err() {
        // Without XDG_CONFIG_HOME, the default is ~/.config/ytrs.
        if let Some(home) = crate::utility::home_dir() {
            assert_eq!(dir, home.join(".config").join("ytrs"));
        }
    }
    #[cfg(target_os = "windows")]
    assert!(dir.to_string_lossy().contains(".config"));
}

#[cfg(target_os = "linux")]
#[test]
fn config_dir_honors_xdg_config_home() {
    // Set a synthetic XDG_CONFIG_HOME and verify the resulting path.
    // Uses a temp-style absolute path unique to this test.
    let custom = std::env::temp_dir().join("ytrs-xdg-test");
    std::env::set_var("XDG_CONFIG_HOME", &custom);
    let dir = ytrs_config_dir();
    std::env::remove_var("XDG_CONFIG_HOME");
    assert_eq!(dir, custom.join("ytrs"));
}
