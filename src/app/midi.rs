use midir::{
    MidiInput, MidiInputConnection, MidiInputPort, MidiOutput, MidiOutputConnection, MidiOutputPort,
};
use tracing::warn;

pub(crate) type MidiConnIn =
    MidiInputConnection<(std::sync::mpsc::Sender<u8>, std::sync::mpsc::Sender<()>)>;

/// Live MIDI connections + channels. Ports are (re)connected on demand,
/// either at launch (first port) or from the setup menu.
pub(crate) struct MidiRuntime {
    pub(crate) conn_in: Option<MidiConnIn>,
    pub(crate) conn_out: Option<MidiOutputConnection>,
    pub(crate) volume_rx: std::sync::mpsc::Receiver<u8>,
    pub(crate) pause_rx: std::sync::mpsc::Receiver<()>,
}

impl MidiRuntime {
    pub(crate) fn new() -> Self {
        let (_, volume_rx) = std::sync::mpsc::channel();
        let (_, pause_rx) = std::sync::mpsc::channel();
        Self {
            conn_in: None,
            conn_out: None,
            volume_rx,
            pause_rx,
        }
    }

    pub(crate) fn connect_input(&mut self, port: Option<MidiInputPort>) {
        self.conn_in = None;
        if let Some(port) = port {
            match MidiInput::new("ytrs-midi-in") {
                Ok(mut midi_in) => {
                    midi_in.ignore(midir::Ignore::None);
                    let (volume_tx, volume_rx) = std::sync::mpsc::channel();
                    let (pause_tx, pause_rx) = std::sync::mpsc::channel();
                    self.conn_in = listen_midi_input(midi_in, Some(port), volume_tx, pause_tx);
                    if self.conn_in.is_some() {
                        self.volume_rx = volume_rx;
                        self.pause_rx = pause_rx;
                    }
                }
                Err(e) => warn!(?e, "midi: input init failed"),
            }
        }
    }

    pub(crate) fn connect_output(&mut self, port: Option<MidiOutputPort>) {
        self.conn_out = None;
        if let Some(port) = port {
            match MidiOutput::new("ytrs-midi-out") {
                Ok(midi_out) => {
                    self.conn_out = midi_out.connect(&port, "midir-forward").ok();
                }
                Err(e) => warn!(?e, "midi: output init failed"),
            }
        }
    }
}

pub(crate) fn listen_midi_input(
    midi_in: MidiInput,
    opt_midi_in_port: Option<MidiInputPort>,
    midi_volume_tx: std::sync::mpsc::Sender<u8>,
    midi_pause_tx: std::sync::mpsc::Sender<()>,
) -> Option<MidiInputConnection<(std::sync::mpsc::Sender<u8>, std::sync::mpsc::Sender<()>)>> {
    if let Some(in_port) = opt_midi_in_port {
        midi_in
            .connect(
                &in_port,
                "midir-read-input",
                move |_, message, midi_tx| {
                    let midi_event = parse_midi(message);
                    match midi_event {
                        MidiEvent::NoteOn {
                            channel: _,
                            note,
                            velocity: _,
                        } => {
                            if matches!(note, 93 | 94)
                                && let Err(e) = midi_tx.1.send(())
                            {
                                warn!(error = %e, "MIDI: failed to send pause event");
                            }
                        }
                        MidiEvent::PitchBend { channel: _, value } => {
                            if let Err(e) = midi_tx.0.send(pitch_bend_to_mpv_vol(value)) {
                                warn!(error = %e, "MIDI: failed to send volume event");
                            }
                        }
                        _ => {}
                    }
                },
                (midi_volume_tx, midi_pause_tx),
            )
            .ok()
    } else {
        None
    }
}

pub(crate) fn midi_output_names() -> Vec<String> {
    let mut names = vec!["None".to_string()];
    if let Ok(midi_out) = MidiOutput::new("ytrs-midi-out") {
        for (i, port) in midi_out.ports().iter().enumerate() {
            names.push(format!(
                "{i}:{}",
                midi_out.port_name(port).unwrap_or_default()
            ));
        }
    }
    names
}

pub(crate) fn midi_input_names() -> Vec<String> {
    let mut names = vec!["None".to_string()];
    if let Ok(midi_in) = MidiInput::new("ytrs-midi-in") {
        for (i, port) in midi_in.ports().iter().enumerate() {
            names.push(format!(
                "{i}:{}",
                midi_in.port_name(port).unwrap_or_default()
            ));
        }
    }
    names
}

/// Selection index into the `*_names()` lists: 0 is "None", otherwise ports[idx - 1].
pub(crate) fn midi_output_port_at(sel: usize) -> Option<MidiOutputPort> {
    if sel == 0 {
        return None;
    }
    MidiOutput::new("ytrs-midi-out")
        .ok()?
        .ports()
        .get(sel - 1)
        .cloned()
}

pub(crate) fn midi_input_port_at(sel: usize) -> Option<MidiInputPort> {
    if sel == 0 {
        return None;
    }
    MidiInput::new("ytrs-midi-in")
        .ok()?
        .ports()
        .get(sel - 1)
        .cloned()
}

pub(crate) fn u32_to_midi(val: u32) -> u8 {
    ((val * 127) / 130) as u8
}

pub(crate) fn pitch_bend_to_mpv_vol(bend: i16) -> u8 {
    let bend = bend.clamp(-8192, 8191);
    let normalized = bend as i32 + 8192;
    let vol = ((normalized * 130) + 8191) / 16383;
    vol as u8
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub enum MidiEvent<'a> {
    // -------- Channel Voice Messages --------
    NoteOff {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    NoteOn {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    PolyAftertouch {
        channel: u8,
        note: u8,
        pressure: u8,
    },
    ControlChange {
        channel: u8,
        controller: u8,
        value: u8,
    },
    ProgramChange {
        channel: u8,
        program: u8,
    },
    ChannelAftertouch {
        channel: u8,
        pressure: u8,
    },
    PitchBend {
        channel: u8,
        value: i16,
    }, // -8192..8191

    // -------- System Common --------
    TimeCodeQuarterFrame(u8),
    SongPosition(u16), // 14-bit
    SongSelect(u8),
    TuneRequest,

    // -------- System Exclusive --------
    SysEx(&'a [u8]),

    // -------- System Real-Time --------
    TimingClock,
    Start,
    Continue,
    Stop,
    ActiveSensing,
    Reset,

    Unknown,
}
pub fn parse_midi<'a>(message: &'a [u8]) -> MidiEvent<'a> {
    if message.is_empty() {
        return MidiEvent::Unknown;
    }

    let status = message[0];

    // -------- System Real-Time (single byte, can appear anytime) --------
    match status {
        0xF8 => return MidiEvent::TimingClock,
        0xFA => return MidiEvent::Start,
        0xFB => return MidiEvent::Continue,
        0xFC => return MidiEvent::Stop,
        0xFE => return MidiEvent::ActiveSensing,
        0xFF => return MidiEvent::Reset,
        _ => {}
    }

    // -------- System Exclusive --------
    if status == 0xF0 {
        return MidiEvent::SysEx(message);
    }

    // -------- System Common --------
    match status {
        0xF1 if message.len() >= 2 => return MidiEvent::TimeCodeQuarterFrame(message[1]),

        0xF2 if message.len() >= 3 => {
            let value = ((message[2] as u16) << 7) | message[1] as u16;
            return MidiEvent::SongPosition(value);
        }

        0xF3 if message.len() >= 2 => return MidiEvent::SongSelect(message[1]),

        0xF6 => return MidiEvent::TuneRequest,

        _ => {}
    }

    // -------- Channel Voice Messages --------
    if message.len() < 2 {
        return MidiEvent::Unknown;
    }

    let message_type = status & 0xF0;
    let channel = status & 0x0F;

    match message_type {
        0x80 if message.len() >= 3 => MidiEvent::NoteOff {
            channel,
            note: message[1],
            velocity: message[2],
        },

        0x90 if message.len() >= 3 => {
            let velocity = message[2];
            if velocity == 0 {
                MidiEvent::NoteOff {
                    channel,
                    note: message[1],
                    velocity: 0,
                }
            } else {
                MidiEvent::NoteOn {
                    channel,
                    note: message[1],
                    velocity,
                }
            }
        }

        0xA0 if message.len() >= 3 => MidiEvent::PolyAftertouch {
            channel,
            note: message[1],
            pressure: message[2],
        },

        0xB0 if message.len() >= 3 => MidiEvent::ControlChange {
            channel,
            controller: message[1],
            value: message[2],
        },

        0xC0 => MidiEvent::ProgramChange {
            channel,
            program: message[1],
        },

        0xD0 => MidiEvent::ChannelAftertouch {
            channel,
            pressure: message[1],
        },

        0xE0 if message.len() >= 3 => {
            let value = ((message[2] as i16) << 7) | message[1] as i16;
            MidiEvent::PitchBend {
                channel,
                value: value - 8192,
            }
        }

        _ => MidiEvent::Unknown,
    }
}
