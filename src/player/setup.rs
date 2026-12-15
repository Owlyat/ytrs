use crate::app::midi::{
    MidiConfig, MidiRuntime, midi_input_names, midi_input_port_at, midi_output_names,
    midi_output_port_at, port_index_for, port_name_at,
};
use crate::config::Theme;
use crate::mpv::MpvIpc;
use crate::ui;
use ratatui::crossterm::event::KeyCode;

use super::Player;

#[derive(serde::Deserialize, Debug, Clone)]
pub(super) struct AudioDevice {
    name: String,
    description: Option<String>,
}

/// Outcome of a setup-menu event: keep going or respawn mpv with a new
/// audio-only/video mode.
pub(super) enum SetupOutcome {
    Continue,
    Respawn { audio_only: bool },
}

impl AudioDevice {
    fn display(&self) -> String {
        match &self.description {
            Some(d) => format!("{} — {d}", self.name),
            None => self.name.clone(),
        }
    }
}

impl Player {
    pub(super) async fn handle_setup_event(
        setup: &mut ui::SetupState,
        mpv: &mut MpvIpc,
        midi: &mut MidiRuntime,
        audio_names: &mut [String],
        current_audio_device: &mut Option<String>,
        theme: &mut Theme,
        event: &ratatui::crossterm::event::Event,
    ) -> SetupOutcome {
        let Some(key) = event.as_key_press_event() else {
            return SetupOutcome::Continue;
        };
        match key.code {
            KeyCode::Esc => {
                setup.open = false;
            }
            KeyCode::Tab => {
                setup.advance_focus();
            }
            KeyCode::Char('t') => {
                let next = Theme::next_preset_name(&theme.preset);
                *theme = Theme::preset(next);
                theme.save();
                setup.notice = format!("Theme: {next} (saved)");
            }
            KeyCode::Up | KeyCode::Char('k') => setup.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => setup.move_selection(1),
            KeyCode::Enter => match setup.focus {
                ui::SetupFocus::MidiIn => {
                    midi.connect_input(midi_input_port_at(setup.midi_in_sel));
                    let mut cfg = MidiConfig::load();
                    cfg.input = port_name_at(&setup.midi_in, setup.midi_in_sel);
                    cfg.save();
                    setup.notice = if midi.conn_in.is_some() {
                        format!(
                            "MIDI input: {} (saved)",
                            setup
                                .midi_in
                                .get(setup.midi_in_sel)
                                .cloned()
                                .unwrap_or_default()
                        )
                    } else {
                        "MIDI input disconnected (saved)".to_string()
                    };
                }
                ui::SetupFocus::MidiOut => {
                    midi.connect_output(midi_output_port_at(setup.midi_out_sel));
                    let mut cfg = MidiConfig::load();
                    cfg.output = port_name_at(&setup.midi_out, setup.midi_out_sel);
                    cfg.save();
                    setup.notice = if midi.conn_out.is_some() {
                        format!(
                            "MIDI output: {} (saved)",
                            setup
                                .midi_out
                                .get(setup.midi_out_sel)
                                .cloned()
                                .unwrap_or_default()
                        )
                    } else {
                        "MIDI output disconnected (saved)".to_string()
                    };
                }
                ui::SetupFocus::Audio => {
                    if let Some(name) = audio_names.get(setup.audio_sel).cloned() {
                        match mpv.set_prop("audio-device", &name).await {
                            Ok(()) => {
                                *current_audio_device = Some(name.clone());
                                setup.notice = format!("Audio output: {name}");
                            }
                            Err(e) => setup.notice = format!("Audio output failed: {e:#}"),
                        }
                    }
                }
                ui::SetupFocus::Playback => {
                    let audio_only = setup.play_audio_only();
                    setup.notice = if audio_only {
                        "MPV respawned audio-only".to_string()
                    } else {
                        "MPV respawned with video".to_string()
                    };
                    return SetupOutcome::Respawn { audio_only };
                }
            },
            _ => {}
        }
        SetupOutcome::Continue
    }

    /// Refresh the setup menu lists: MIDI port names + mpv audio devices +
    /// playback mode (preselected from the current mpv mode).
    pub(super) async fn refresh_setup(
        setup: &mut ui::SetupState,
        mpv: &mut MpvIpc,
        audio_names: &mut Vec<String>,
        audio_only: bool,
    ) {
        setup.midi_in = midi_input_names();
        setup.midi_out = midi_output_names();
        let saved = MidiConfig::load();
        // An empty saved name means "no choice yet": keep the current
        // selection (0 = None) rather than jumping to a saved port.
        let in_default = if saved.input.is_empty() {
            setup.midi_in_sel
        } else {
            0
        };
        let out_default = if saved.output.is_empty() {
            setup.midi_out_sel
        } else {
            0
        };
        setup.midi_in_sel = port_index_for(
            &setup.midi_in,
            &saved.input,
            in_default.min(setup.midi_in.len().saturating_sub(1)),
        );
        setup.midi_out_sel = port_index_for(
            &setup.midi_out,
            &saved.output,
            out_default.min(setup.midi_out.len().saturating_sub(1)),
        );
        setup.play_modes = vec!["Audio only".to_string(), "Video".to_string()];
        setup.play_sel = if audio_only { 0 } else { 1 };
        match mpv.get_prop::<Vec<AudioDevice>>("audio-device-list").await {
            Ok(devices) => {
                *audio_names = devices.iter().map(|d| d.name.clone()).collect();
                setup.audio_devices = devices.iter().map(|d| d.display()).collect();
                if let Ok(current) = mpv.get_prop::<String>("audio-device").await
                    && let Some(idx) = audio_names.iter().position(|n| *n == current)
                {
                    setup.audio_sel = idx;
                }
                setup.notice.clear();
            }
            Err(e) => setup.notice = format!("audio-device-list failed: {e:#}"),
        }
    }
}
