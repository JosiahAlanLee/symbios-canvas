//! Sound (canvas #30): an item of the kind `sound`, which plays a WAV or an OGG Vorbis the canvas's store holds, or a
//! tone the canvas makes, with a button the person presses to play it and to stop it ([`Sound`]); the action that plays
//! one by itself, `{"sound": "<item>", "transport": "play"}` ([`SoundTransport`]); and the expression `{"sounding":
//! "<item>"}`, true while it plays ([`Expression::Sounding`]).
//!
//! A sound's file is read when its item is put, as an image's is: its format, its length, its sample rate and its
//! channels ([`read_sound`]), the header of a WAV, and of an OGG its first page and the granule position of its last,
//! so that a file the canvas could not play is refused then, and the board says how long each sound is without
//! decoding one. The canvas decodes a sound as it plays, from the file's bytes.
//!
//! A synth's note (canvas #65, [`Synth`]) is a symbios-audio patch with a note, a length, a release and a velocity,
//! each of them a number or the name of one of the board's state. The canvas reads the patch as the item is put, bakes
//! it into samples in the background, and plays them as it plays a file; a change of a value it names bakes it again.
//!
//! An action and an expression name a sound item of their board. A document's are checked as a whole
//! ([`sound_use_problems`]), and an item put on a board against the items it holds ([`item_sound_failure`]); the canvas
//! refuses a change that takes a sound item away, or puts an item of another kind under its id, while anything of the
//! board still names it.
//!
//! Nothing sounds without the person's consent: the canvas allows sound on a board once the person plays one there
//! with their own press, or presses the board's "Allow sound here", until the canvas ends. The protocol says it in
//! `board_get`'s `sound` ([`BoardSound`](crate::BoardSound)), and the canvas's sound in `status`
//! ([`SoundStatus`](crate::SoundStatus)).

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::control::write_some_number;
use crate::grown::Rule;
use crate::scene::CameraValue;
use crate::{
    Action, Clocks, Code, ContentHash, Expression, Failure, Id, Keys, Lists, Live, MAX_CLOCKS,
    MAX_CUES, MAX_KEYS, MAX_LAYOUT_NODES, MAX_SOUND_SECS, MAX_WHENS, Node, Problem, When,
};

/// The lowest a tone's `hz` goes: the low end of hearing.
pub const MIN_TONE_HZ: f64 = 20.0;

/// The highest a tone's `hz` goes: the high end of hearing.
pub const MAX_TONE_HZ: f64 = 20_000.0;

/// The shortest a tone's `secs` is: ten milliseconds, a click's order.
pub const MIN_TONE_SECS: f64 = 0.01;

/// The longest a tone's `secs` is: a minute.
pub const MAX_TONE_SECS: f64 = 60.0;

/// A click's `hz` when it gives none.
pub const CLICK_HZ: f64 = 2_000.0;

/// A click's `secs` when it gives none.
pub const CLICK_SECS: f64 = 0.03;

/// The shape of a tone's wave ([`Tone`]): on the wire `sine`, `square`, `triangle` or `click`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToneShape {
    /// A sine: the plainest tone.
    Sine,
    /// A square: hollow and loud for its peak.
    Square,
    /// A triangle: between the two.
    Triangle,
    /// A click: a short sine that dies away at once, as a metronome's tick.
    Click,
}

impl ToneShape {
    /// Every shape, in its order.
    pub const ALL: [Self; 4] = [Self::Sine, Self::Square, Self::Triangle, Self::Click];

    /// Its name, as the wire writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Sine => "sine",
            Self::Square => "square",
            Self::Triangle => "triangle",
            Self::Click => "click",
        }
    }
}

/// A tone the canvas makes, in place of a file: `{"shape": "sine", "hz": 440, "secs": 0.5}`. A click may leave out
/// `hz` and `secs`, which are then [`CLICK_HZ`] and [`CLICK_SECS`]; every other shape gives both. Its peak, at a
/// sound's `volume` of 1, is half of full scale, so that a tone is never the loudest thing the person hears.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tone {
    /// The wave's shape.
    pub shape: ToneShape,
    /// Its pitch in hertz, [`MIN_TONE_HZ`] to [`MAX_TONE_HZ`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    pub hz: Option<f64>,
    /// Its length in seconds, [`MIN_TONE_SECS`] to [`MAX_TONE_SECS`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_some_number"
    )]
    pub secs: Option<f64>,
}

impl Tone {
    /// Its pitch in hertz: as given, or a click's when it gives none.
    pub fn hz(&self) -> f64 {
        self.hz.unwrap_or(CLICK_HZ)
    }

    /// Its length in seconds: as given, or a click's when it gives none.
    pub fn secs(&self) -> f64 {
        self.secs.unwrap_or(CLICK_SECS)
    }

    /// Whether it keeps its rules, [`Code::BadContent`] otherwise: a shape other than a click gives `hz` and `secs`,
    /// and each that is given is within its range.
    pub fn check(&self) -> Result<(), Failure> {
        let hint = format!(
            "give a tone as {{\"shape\": \"sine\", \"hz\": 440, \"secs\": 0.5}}: `hz` from {MIN_TONE_HZ} to \
             {MAX_TONE_HZ}, `secs` from {MIN_TONE_SECS} to {MAX_TONE_SECS}; a click may leave both out"
        );
        if self.shape != ToneShape::Click {
            for (field, given) in [("hz", self.hz), ("secs", self.secs)] {
                if given.is_none() {
                    return Err(Failure::new(
                        Code::BadContent,
                        format!(
                            "a {} tone needs `{field}`; only a click may leave it out",
                            self.shape.name()
                        ),
                        hint,
                    ));
                }
            }
        }
        for (field, given, (low, high)) in [
            ("hz", self.hz, (MIN_TONE_HZ, MAX_TONE_HZ)),
            ("secs", self.secs, (MIN_TONE_SECS, MAX_TONE_SECS)),
        ] {
            if let Some(given) = given
                && !(low..=high).contains(&given)
            {
                return Err(Failure::new(
                    Code::BadContent,
                    format!(
                        "a tone's `{field}` is from {low} to {high}, and this one's is {given}"
                    ),
                    hint,
                ));
            }
        }
        Ok(())
    }
}

/// A synth's `note` when it gives none: the pitch its patch plays at as it is, which counts as middle C.
pub const SYNTH_NOTE: f64 = 60.0;

/// How long a synth holds its note when it gives no `secs`: a second.
pub const SYNTH_SECS: f64 = 1.0;

/// The longest a synth holds its note.
pub const MAX_SYNTH_SECS: f64 = 30.0;

/// The longest a synth's note rings after it is let go.
pub const MAX_SYNTH_RELEASE: f64 = 10.0;

/// The most bytes a synth's patch takes, written as JSON.
pub const MAX_SYNTH_PATCH: usize = 64 * 1024;

/// A synth's note (canvas #65): a symbios-audio patch, as its JSON, held at `note` for `secs` seconds and let go to ring
/// for `release` seconds more, at `velocity`. The canvas bakes it into samples in the background, at 48 kHz in one
/// channel, and plays them as it plays a file. Each number may be the name of a number of the board's state, held to
/// its field's range: a change of it bakes the sound again, and the sound baked before plays until the new one is
/// ready. As the item is put, and in what `board_get` says of its length, a name reads as its field's default.
///
/// ```json
/// {"patch": {"seed": 1, "graph": {"nodes": [{"id": 0, "kind": {"kind": "sine", "freq_hz": 261.63, "amplitude": 0.5}}], "output": 0}}, "note": 64, "secs": 0.5, "release": "ring"}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Synth {
    /// The patch, as symbios-audio writes an `AudioPatch`: its `seed` and its `graph`, at most [`MAX_SYNTH_PATCH`]
    /// bytes. The canvas reads it as it is put, and bounds it as symbios-audio's envelope does.
    pub patch: serde_json::Value,
    /// The note it plays, a MIDI note number from 0 to 127, a fraction a part of a semitone, or a name;
    /// [`SYNTH_NOTE`], the patch as it is, when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<CameraValue>,
    /// How long it holds the note, in seconds, from [`MIN_TONE_SECS`] to [`MAX_SYNTH_SECS`], or a name;
    /// [`SYNTH_SECS`] when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secs: Option<CameraValue>,
    /// How long it rings after the note is let go, in seconds, from 0 to [`MAX_SYNTH_RELEASE`], or a name; 0 when not
    /// given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<CameraValue>,
    /// How hard the note is played, from 0 to 1, or a name; 1 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub velocity: Option<CameraValue>,
}

/// A synth's numbers, each name read and held to its field's range ([`Synth::at`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthAt {
    /// The note, a MIDI note number.
    pub note: f64,
    /// How long it holds the note, in seconds.
    pub secs: f64,
    /// How long it rings after, in seconds.
    pub release: f64,
    /// How hard the note is played, from 0 to 1.
    pub velocity: f64,
}

impl SynthAt {
    /// How long it plays once, in seconds: its note held, and let go.
    pub fn length(&self) -> f64 {
        self.secs + self.release
    }

    /// What its note multiplies its patch's pitch by: an octave up for each 12 above [`SYNTH_NOTE`].
    pub fn pitch(&self) -> f64 {
        ((self.note - SYNTH_NOTE) / 12.0).exp2()
    }
}

/// Each of a synth's numbers: its field, its default and its range.
const SYNTH_FIELDS: [(&str, f64, Rule); 4] = [
    ("note", SYNTH_NOTE, Rule::Within(0.0, 127.0)),
    (
        "secs",
        SYNTH_SECS,
        Rule::Within(MIN_TONE_SECS, MAX_SYNTH_SECS),
    ),
    ("release", 0.0, Rule::Within(0.0, MAX_SYNTH_RELEASE)),
    ("velocity", 1.0, Rule::Within(0.0, 1.0)),
];

impl Synth {
    /// Its numbers, in [`SYNTH_FIELDS`]' order, each as given.
    fn fields(&self) -> [Option<&CameraValue>; 4] {
        [
            self.note.as_ref(),
            self.secs.as_ref(),
            self.release.as_ref(),
            self.velocity.as_ref(),
        ]
    }

    /// The names its numbers follow, each with its field.
    pub fn follows(&self) -> Vec<(&'static str, &Id)> {
        SYNTH_FIELDS
            .iter()
            .zip(self.fields())
            .filter_map(|((field, ..), value)| Some((*field, value?.name()?)))
            .collect()
    }

    /// Its numbers, each name read with `number`, which gives the number a value of the board's state holds, and held
    /// to its field's range; a field not given, or whose name holds no number, is its default.
    pub fn at(&self, number: &dyn Fn(&Id) -> Option<f64>) -> SynthAt {
        let mut read = [0.0; 4];
        for (((_, default, rule), value), read) in
            SYNTH_FIELDS.iter().zip(self.fields()).zip(read.iter_mut())
        {
            *read = match value {
                Some(CameraValue::Number(given)) => *given,
                Some(CameraValue::Named(name)) => number(name)
                    .and_then(|held| rule.hold(held))
                    .unwrap_or(*default),
                None => *default,
            };
        }
        let [note, secs, release, velocity] = read;
        SynthAt {
            note,
            secs,
            release,
            velocity,
        }
    }

    /// Whether it keeps its rules, [`Code::BadContent`] otherwise: its patch a JSON object of at most
    /// [`MAX_SYNTH_PATCH`] bytes, and each number given within its field's range. Whether the patch reads as one, the
    /// canvas says as it is put.
    pub fn check(&self) -> Result<(), Failure> {
        let hint = "give `synth` as {\"patch\": {\"seed\": 0, \"graph\": {\"nodes\": [...], \"output\": 0}}, \"note\": \
                    60, \"secs\": 1}, the patch as symbios-audio writes an `AudioPatch`";
        if !self.patch.is_object() {
            return Err(Failure::new(
                Code::BadContent,
                "a synth's `patch` is a JSON object, symbios-audio's `AudioPatch`",
                hint,
            ));
        }
        let size = serde_json::to_string(&self.patch).map_or(usize::MAX, |written| written.len());
        if size > MAX_SYNTH_PATCH {
            return Err(Failure::new(
                Code::BadContent,
                format!(
                    "a synth's `patch` is at most {MAX_SYNTH_PATCH} bytes written as JSON, and this one is {size}"
                ),
                hint,
            ));
        }
        for ((field, _, rule), value) in SYNTH_FIELDS.iter().zip(self.fields()) {
            if let Some(CameraValue::Number(given)) = value {
                rule.check(&format!("synth.{field}"), *given)?;
            }
        }
        Ok(())
    }
}

/// What a sound plays: a file the canvas's store holds, by its hash, a tone the canvas makes, or a synth's note the
/// canvas bakes.
#[derive(Debug, Clone, PartialEq)]
pub enum SoundSource {
    /// A WAV or an OGG Vorbis the store holds, as `content_put` keeps it.
    Stored(ContentHash),
    /// A tone.
    Tone(Tone),
    /// A synth's note (canvas #65), boxed, as its patch is the largest part of a sound.
    Synth(Box<Synth>),
}

/// A sound item's content as an agent puts it: what it plays, with the words beside its button, whether it loops,
/// and its volume. On the wire, beside `kind`, exactly one of `hash`, `tone` and `synth`, and `label`, `loop` and
/// `volume`, each optional.
///
/// ```json
/// {"kind": "sound", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788", "label": "The take"}
/// {"kind": "sound", "tone": {"shape": "sine", "hz": 440, "secs": 0.5}, "label": "A", "volume": 0.5}
/// {"kind": "sound", "tone": {"shape": "click"}}
/// {"kind": "sound", "synth": {"patch": {"seed": 1, "graph": {"nodes": [], "output": 0}}, "note": "pitch"}}
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    /// What it plays.
    pub source: SoundSource,
    /// Words beside its button, at most [`MAX_LABEL_BYTES`](crate::MAX_LABEL_BYTES); none when not given.
    pub label: Option<String>,
    /// Whether it plays again from the start each time it ends, until it is stopped: `loop` on the wire, false when
    /// not given.
    pub looped: bool,
    /// Its gain, from 0 to 1; 1 when not given.
    pub volume: Option<f64>,
}

impl Sound {
    /// Its gain: as given, or 1.
    pub fn volume(&self) -> f64 {
        self.volume.unwrap_or(1.0)
    }

    /// Whether it keeps its rules, whatever the store holds: its tone as [`Tone::check`] checks it, its synth as
    /// [`Synth::check`] does, and its volume from 0 to 1, [`Code::BadContent`] otherwise. Its label
    /// [`Item::check_labels`](crate::Item::check_labels) checks, a file named by its hash the canvas checks as it reads
    /// it from its store ([`read_sound`]), and a synth's patch as it reads it.
    pub fn check(&self) -> Result<(), Failure> {
        match &self.source {
            SoundSource::Tone(tone) => tone.check()?,
            SoundSource::Synth(synth) => synth.check()?,
            SoundSource::Stored(_) => {}
        }
        if let Some(volume) = self.volume
            && !(0.0..=1.0).contains(&volume)
        {
            return Err(Failure::new(
                Code::BadContent,
                format!("a sound's `volume` is a gain from 0 to 1, and this one's is {volume}"),
                "give `volume` from 0, silent, to 1, the sound as it is, or leave it out for 1",
            ));
        }
        Ok(())
    }
}

/// The file formats a sound plays from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundFormat {
    /// A WAV: RIFF/WAVE, its samples PCM of 8, 16, 24 or 32 bits, or 32-bit floats.
    Wav,
    /// An OGG that holds Vorbis.
    Ogg,
}

impl SoundFormat {
    /// The format a file's first bytes announce, if it is one a sound plays from. Whether the rest reads,
    /// [`read_sound`] says.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE" {
            Some(Self::Wav)
        } else if bytes.starts_with(b"OggS") {
            Some(Self::Ogg)
        } else {
            None
        }
    }

    /// Its name, as the wire writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Ogg => "ogg",
        }
    }
}

/// What a sound's file says of itself, read from its header ([`read_sound`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundFacts {
    /// Its format.
    pub format: SoundFormat,
    /// How long it plays, in seconds.
    pub secs: f64,
    /// Its sample rate, in samples a second for each channel.
    pub rate: u32,
    /// How many channels it has.
    pub channels: u16,
}

/// The failure of a file that is no sound the canvas plays, or whose header does not read, with `why`.
fn not_a_sound(why: impl fmt::Display) -> Failure {
    Failure::new(
        Code::BadContent,
        format!("the sound does not read: {why}"),
        "give a WAV, its samples PCM of 8 to 32 bits or 32-bit floats, or an OGG Vorbis; convert any other file \
         first, such as with `sox in.flac out.wav` or `ffmpeg -i in.mp3 out.ogg`",
    )
}

/// A little-endian number of `N` bytes at `at` in `bytes`, when they are there.
fn le<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

/// What the file `bytes` says of itself, read from its header, as a put of a sound reads it: a WAV's `fmt ` chunk and
/// the length of its `data`, or an OGG's identification header of Vorbis and the granule position of its stream's
/// last page. A file that is neither, whose header does not read, which holds no samples, whose samples are of a
/// kind the canvas does not play, or which plays longer than [`MAX_SOUND_SECS`] once, is refused,
/// [`Code::BadContent`]. Nothing is decoded: the canvas decodes a sound as it plays it.
pub fn read_sound(bytes: &[u8]) -> Result<SoundFacts, Failure> {
    let facts = match SoundFormat::sniff(bytes) {
        Some(SoundFormat::Wav) => read_wav(bytes),
        Some(SoundFormat::Ogg) => read_ogg(bytes),
        None => Err(not_a_sound("it is neither a WAV nor an OGG")),
    }?;
    if facts.secs > f64::from(MAX_SOUND_SECS) {
        return Err(Failure::new(
            Code::BadContent,
            format!(
                "the sound plays {} seconds once, and a sound plays at most {MAX_SOUND_SECS} seconds, a day",
                facts.secs
            ),
            "cut the file into parts shorter than a day, such as with `sox in.wav out.wav trim 0 3600`, or check \
             that its header says its length and its sample rate as they are",
        ));
    }
    Ok(facts)
}

/// A WAV's facts: its chunks walked from the twelfth byte, for `fmt ` and `data`.
fn read_wav(bytes: &[u8]) -> Result<SoundFacts, Failure> {
    // Each chunk: its id, the length of its data, its data, and a byte to make that even.
    let mut at = 12;
    let mut format = None;
    let mut data = None;
    while let (Some(id), Some(length)) = (le::<4>(bytes, at), le::<4>(bytes, at + 4)) {
        let length = usize::try_from(u32::from_le_bytes(length)).unwrap_or(usize::MAX);
        let start = at + 8;
        // A `data` chunk that says it is longer than the file is read as far as the file goes, as a player plays it.
        let end = start.saturating_add(length).min(bytes.len());
        match &id {
            b"fmt " => format = Some(&bytes[start..end]),
            b"data" => data = Some(end - start),
            _ => {}
        }
        if format.is_some() && data.is_some() {
            break;
        }
        at = end.saturating_add(length % 2);
    }
    let format = format.ok_or_else(|| not_a_sound("the WAV has no `fmt ` chunk"))?;
    let data = data.ok_or_else(|| not_a_sound("the WAV has no `data` chunk"))?;
    let field = |at: usize| le::<2>(format, at).map(u16::from_le_bytes);
    let (Some(tag), Some(channels), Some(rate), Some(align), Some(bits)) = (
        field(0),
        field(2),
        le::<4>(format, 4).map(u32::from_le_bytes),
        field(12),
        field(14),
    ) else {
        return Err(not_a_sound("the WAV's `fmt ` chunk is cut short"));
    };
    // WAVE_FORMAT_EXTENSIBLE names the samples' kind in the first two bytes of its sub-format.
    let tag = if tag == 0xfffe {
        field(24).ok_or_else(|| not_a_sound("the WAV's extensible `fmt ` chunk is cut short"))?
    } else {
        tag
    };
    match (tag, bits) {
        (1, 8 | 16 | 24 | 32) | (3, 32) => {}
        (1 | 3, bits) => {
            return Err(not_a_sound(format!(
                "the WAV's samples are {} of {bits} bits, and the canvas plays PCM of 8, 16, 24 or 32 bits and \
                 floats of 32",
                if tag == 1 { "PCM" } else { "floats" }
            )));
        }
        (tag, _) => {
            return Err(not_a_sound(format!(
                "the WAV's samples are of the format {tag:#06x}, neither PCM nor floats"
            )));
        }
    }
    if channels == 0 || rate == 0 || align != channels.saturating_mul(bits / 8) {
        return Err(not_a_sound(format!(
            "the WAV says it has {channels} channels at {rate} samples a second, in frames of {align} bytes, which do \
             not agree"
        )));
    }
    let frames = data / usize::from(align);
    if frames == 0 {
        return Err(not_a_sound("the WAV holds no samples"));
    }
    #[allow(clippy::cast_precision_loss)]
    let secs = frames as f64 / f64::from(rate);
    Ok(SoundFacts {
        format: SoundFormat::Wav,
        secs,
        rate,
        channels,
    })
}

/// An OGG's facts: its pages walked from the first, whose first packet is Vorbis's identification header, to the last
/// of the same stream, whose granule position counts the samples of each channel before its end.
fn read_ogg(bytes: &[u8]) -> Result<SoundFacts, Failure> {
    let mut at = 0;
    let mut first: Option<(u32, &[u8])> = None;
    let mut samples: u64 = 0;
    while at < bytes.len() {
        // A page: `OggS`, its version, its flags, its granule position, its stream's serial number, its sequence
        // number, its checksum, how many segments it has, their lengths, and its body.
        if bytes.get(at..at + 4) != Some(b"OggS".as_slice()) {
            if first.is_some() {
                // What follows the last whole page is passed over, as a player passes it over.
                break;
            }
            return Err(not_a_sound("the OGG's first page does not read"));
        }
        let (Some(granule), Some(serial), Some(&segments)) = (
            le::<8>(bytes, at + 6).map(u64::from_le_bytes),
            le::<4>(bytes, at + 14).map(u32::from_le_bytes),
            bytes.get(at + 26),
        ) else {
            break;
        };
        let table = at + 27;
        let Some(lengths) = bytes.get(table..table + usize::from(segments)) else {
            break;
        };
        let body = table + usize::from(segments);
        let end = body
            + lengths
                .iter()
                .map(|length| usize::from(*length))
                .sum::<usize>();
        let Some(page) = bytes.get(body..end) else {
            break;
        };
        match first {
            None => first = Some((serial, page)),
            // A granule position of all ones marks a page on which no packet ends.
            Some((stream, _)) if stream == serial && granule != u64::MAX => {
                samples = samples.max(granule);
            }
            Some(_) => {}
        }
        at = end;
    }
    let (_, header) = first.ok_or_else(|| not_a_sound("the OGG's first page does not read"))?;
    // Vorbis's identification header: 1, `vorbis`, its version, 0, its channels and its sample rate.
    if !header.starts_with(b"\x01vorbis") {
        return Err(not_a_sound(
            "the OGG holds no Vorbis: its first packet is not Vorbis's identification header",
        ));
    }
    let (Some(version), Some(&channels), Some(rate)) = (
        le::<4>(header, 7).map(u32::from_le_bytes),
        header.get(11),
        le::<4>(header, 12).map(u32::from_le_bytes),
    ) else {
        return Err(not_a_sound("the OGG's Vorbis header is cut short"));
    };
    if version != 0 || channels == 0 || rate == 0 {
        return Err(not_a_sound(format!(
            "the OGG's Vorbis header says version {version}, {channels} channels and {rate} samples a second"
        )));
    }
    if samples == 0 {
        return Err(not_a_sound("the OGG holds no samples"));
    }
    #[allow(clippy::cast_precision_loss)]
    let secs = samples as f64 / f64::from(rate);
    Ok(SoundFacts {
        format: SoundFormat::Ogg,
        secs,
        rate,
        channels: u16::from(channels),
    })
}

/// What a `sound` action does to its sound: play it from the start, stop it, or flip between the two. On the wire
/// `transport`, `play`, `stop` or `toggle`, as a `clock` action's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundTransport {
    /// Play it from the start, again from the start when it plays.
    Play,
    /// Stop it; a sound that is quiet stays quiet.
    Stop,
    /// Play a quiet sound from the start, and stop one that plays.
    Toggle,
}

impl SoundTransport {
    /// Every transport of a sound, in its order.
    pub const ALL: [Self; 3] = [Self::Play, Self::Stop, Self::Toggle];

    /// Its name, as the wire writes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Stop => "stop",
            Self::Toggle => "toggle",
        }
    }

    /// Whether a sound that plays or is quiet, as `sounding` says, plays from the start after it.
    pub fn plays(self, sounding: bool) -> bool {
        match self {
            Self::Play => true,
            Self::Stop => false,
            Self::Toggle => !sounding,
        }
    }
}

/// A kind of chime (canvas #31): a short sound the canvas makes as an agent's request asks for the person, each off
/// until the person turns it on in the window's "Chimes" menu, which keeps the kinds turned on in the settings file. On
/// the wire `board`, `show` or `chat`. A chime is the person's own, no board's: it needs no consent of a board's, plays
/// on every board, and is no sound item of one. Only an agent's request sets one off, never the person, the stand-in,
/// a clock's cue or a `when`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChimeKind {
    /// An agent's request made a board its session did not have.
    Board,
    /// An agent's request brought a board to the front and marked its tab.
    Show,
    /// An agent's line in a feed, by `say`.
    Chat,
}

impl ChimeKind {
    /// Every kind, in the order the menu and a description list them.
    pub const ALL: [Self; 3] = [Self::Board, Self::Show, Self::Chat];

    /// Its name, as the wire and the settings file write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Board => "board",
            Self::Show => "show",
            Self::Chat => "chat",
        }
    }

    /// The kind of the name `name`; none for a name the protocol does not know.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// Its words in the window's "Chimes" menu.
    pub fn words(self) -> &'static str {
        match self {
            Self::Board => "A new board",
            Self::Show => "A board brought to you",
            Self::Chat => "A line in a chat",
        }
    }

    /// What sets it off.
    pub fn means(self) -> &'static str {
        match self {
            Self::Board => {
                "an agent's request made a board its session did not have: a `board_new` that answers `created`, or \
                 a `board_apply` that makes one"
            }
            Self::Show => {
                "an agent's request brought a board to the front and marked its tab: a `board_show`, or a \
                 `board_apply` or `board_patch` with `show`, as `canvas ask --show` sends one"
            }
            Self::Chat => "an agent's line in a feed, by `say`",
        }
    }

    /// Which of several chimes asked for in one frame plays, the highest first: `show` before `chat` before
    /// `board`, as a board brought to the person asks for their eyes most plainly, and a new board least.
    pub fn rank(self) -> u8 {
        match self {
            Self::Show => 2,
            Self::Chat => 1,
            Self::Board => 0,
        }
    }
}

/// The failure for a sound item that something names and the board does not hold as a sound: `what` says what names
/// it, [`Code::BadDocument`].
pub fn no_such_sound(what: &str, item: &Id) -> Failure {
    Failure::new(
        Code::BadDocument,
        format!("{what} names the sound `{item}`, which is no sound item of the board"),
        format!(
            "name a sound item of the board, or put one as `{item}`, such as {{\"id\": \"{item}\", \"content\": \
             {{\"kind\": \"sound\", \"tone\": {{\"shape\": \"click\"}}}}}}"
        ),
    )
}

/// The sound items a list of actions names, each with its place in the list: a `sound` action's at `[0].sound`, and
/// those the expressions of a `set` or a seek read at `[0].set.<name>` and `[0].seek`.
pub fn actions_sounds(actions: &[Action]) -> Vec<(String, &Id)> {
    let mut found = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        if let Some(sound) = action.sound() {
            found.push((format!("[{index}].sound"), sound));
        }
        for (name, expression) in action.expressions() {
            found.extend(
                expression
                    .sounds()
                    .into_iter()
                    .map(|sound| (format!("[{index}].set.{name}"), sound)),
            );
        }
        if let Some(seek) = action.seek() {
            found.extend(
                seek.sounds()
                    .into_iter()
                    .map(|sound| (format!("[{index}].seek"), sound)),
            );
        }
    }
    found
}

/// The sound items an item names, each with its place in the item: those of its `do` and its links' actions
/// ([`actions_sounds`]), and those its live properties read, at `live.<property>`.
pub fn item_sounds<'a>(
    actions: &'a [Action],
    lists: impl Into<Lists<'a>>,
    live: &'a Live,
) -> Vec<(String, &'a Id)> {
    let mut found: Vec<(String, &Id)> = actions_sounds(actions)
        .into_iter()
        .map(|(at, sound)| (format!("do{at}"), sound))
        .collect();
    for (place, actions) in lists.into().each() {
        found.extend(
            actions_sounds(actions)
                .into_iter()
                .map(|(at, sound)| (format!("{place}{at}"), sound)),
        );
    }
    for (property, expression) in live.given() {
        found.extend(
            expression
                .sounds()
                .into_iter()
                .map(|sound| (format!("live.{property}"), sound)),
        );
    }
    found
}

/// The first sound item an item names that is no sound item of the board, as `is_sound` tells them, with its place in
/// the item ([`item_sounds`]).
pub fn item_sound_failure<'a>(
    actions: &'a [Action],
    lists: impl Into<Lists<'a>>,
    live: &'a Live,
    is_sound: impl Fn(&Id) -> bool,
) -> Option<(String, Failure)> {
    item_sounds(actions, lists, live)
        .into_iter()
        .find(|(_, sound)| !is_sound(sound))
        .map(|(at, sound)| (at, no_such_sound("the item", sound)))
}

/// The sound items a layout's nodes' `shown` read, depth first, with the place of the node that reads each.
pub fn layout_sounds(layout: &Node) -> Vec<(String, &Id)> {
    let mut found = Vec::new();
    layout.walk("layout", &mut |place, node| {
        if let Some(shown) = &node.live.shown {
            found.extend(
                shown
                    .sounds()
                    .into_iter()
                    .map(|sound| (place.to_owned(), sound)),
            );
        }
    });
    found
}

/// The sound items the layout's nodes' `shown` read, as [`layout_sounds`] finds them, but for the nodes that hold
/// nothing other than the item `gone`, which leave the layout with it: what still names a sound once `gone` is taken
/// away, by the places of the nodes in the layout as it is.
pub fn layout_sounds_without<'a>(layout: &'a Node, gone: &Id) -> Vec<(String, &'a Id)> {
    let without = HashSet::from([gone.clone()]);
    let mut found = Vec::new();
    layout.walk("layout", &mut |place, node| {
        if let Some(shown) = &node.live.shown
            && node.clone().without_items(&without).is_some()
        {
            found.extend(
                shown
                    .sounds()
                    .into_iter()
                    .map(|sound| (place.to_owned(), sound)),
            );
        }
    });
    found
}

/// The problems of a document's sound items with what names them, each at its place, [`Code::BadDocument`]: each
/// sound an item names, by a `sound` action or a `sounding`, at `items[<index>].<place>` ([`item_sounds`]); each a
/// layout node's `shown` reads, at `layout`; and each a key's, a `when`'s or a cue's actions name, at
/// `keys.<key>[0].sound`, `when[0].do[0].sound` or `clocks.<name>.cues[0].do[0].sound`, must be a sound item of the
/// document, as `is_sound` tells them. `items` are the document's items that have no problem of their own, each with
/// its place among the document's items, its id, its `do`, its `links` and its `live`. Lists past their caps are
/// problems of their own, and are not read. The canvas and the command line check a document with it after
/// [`clock_use_problems`](crate::clock_use_problems).
pub fn sound_use_problems<'a, L: Into<Lists<'a>>>(
    items: impl IntoIterator<Item = (usize, &'a Id, &'a [Action], L, &'a Live)>,
    is_sound: impl Fn(&Id) -> bool,
    layout: Option<&Node>,
    keys: &Keys,
    when: &[When],
    clocks: &Clocks,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (index, id, actions, links, live) in items {
        for (at, sound) in item_sounds(actions, links, live) {
            if !is_sound(sound) {
                problems.push(Problem::new(
                    format!("items[{index}].{at}"),
                    Some(id),
                    no_such_sound("the item", sound),
                ));
            }
        }
    }
    if let Some(layout) = layout
        && layout.nodes() <= MAX_LAYOUT_NODES
    {
        for (place, sound) in layout_sounds(layout) {
            if !is_sound(sound) {
                problems.push(Problem::new(
                    "layout",
                    None,
                    no_such_sound(&format!("the node at {place}: live.shown"), sound),
                ));
            }
        }
    }
    let mut list = |at: String, actions: &[Action]| {
        if actions.len() > crate::MAX_ACTIONS {
            return;
        }
        for (place, sound) in actions_sounds(actions) {
            if !is_sound(sound) {
                problems.push(Problem::new(
                    format!("{at}{place}"),
                    None,
                    no_such_sound("the action", sound),
                ));
            }
        }
    };
    if keys.0.len() <= MAX_KEYS {
        for (key, actions) in &keys.0 {
            list(format!("keys.{key}"), actions);
        }
    }
    if when.len() <= MAX_WHENS {
        for (index, follows) in when.iter().enumerate() {
            list(format!("when[{index}].do"), &follows.actions);
        }
    }
    if clocks.0.len() <= MAX_CLOCKS {
        for (name, clock) in &clocks.0 {
            if clock.cues.len() > MAX_CUES {
                continue;
            }
            for (index, cue) in clock.cues.iter().enumerate() {
                list(format!("clocks.{name}.cues[{index}].do"), &cue.actions);
            }
        }
    }
    problems
}

impl Expression {
    /// The sound items it reads, by `sounding`, depth first, a name once for each place that names it. Its board must
    /// hold each as a sound item ([`sound_use_problems`]).
    pub fn sounds(&self) -> Vec<&Id> {
        let mut found = Vec::new();
        self.collect_sounds(&mut found);
        found
    }

    fn collect_sounds<'a>(&'a self, found: &mut Vec<&'a Id>) {
        if let Self::Sounding(item) = self {
            found.push(item);
        }
        for child in self.children() {
            child.collect_sounds(found);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;
    use crate::Links;
    use crate::{Content, Item, StateValue};

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn content(wire: serde_json::Value) -> Result<Content, String> {
        serde_json::from_value(wire).map_err(|error| error.to_string())
    }

    /// A WAV of PCM, as a test writes one by hand: its RIFF header, its `fmt ` chunk of `tag` and `bits`, and `data`
    /// of `frames` frames of silence.
    pub(crate) fn wav(tag: u16, channels: u16, rate: u32, bits: u16, frames: u32) -> Vec<u8> {
        let align = channels * (bits / 8);
        let data = frames * u32::from(align);
        let mut file = Vec::new();
        file.extend_from_slice(b"RIFF");
        file.extend_from_slice(&(36 + data).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16u32.to_le_bytes());
        file.extend_from_slice(&tag.to_le_bytes());
        file.extend_from_slice(&channels.to_le_bytes());
        file.extend_from_slice(&rate.to_le_bytes());
        file.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
        file.extend_from_slice(&align.to_le_bytes());
        file.extend_from_slice(&bits.to_le_bytes());
        file.extend_from_slice(b"data");
        file.extend_from_slice(&data.to_le_bytes());
        file.resize(file.len() + data as usize, 0);
        file
    }

    /// An Ogg page of the stream `serial` with the granule position `granule` and the body `body`, its checksum left
    /// at 0, which the header's read does not check.
    fn page(serial: u32, granule: u64, body: &[u8]) -> Vec<u8> {
        let mut page = b"OggS\0\0".to_vec();
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&serial.to_le_bytes());
        page.extend_from_slice(&[0; 8]);
        let mut lengths = vec![255u8; body.len() / 255];
        lengths.push(u8::try_from(body.len() % 255).unwrap());
        page.push(u8::try_from(lengths.len()).unwrap());
        page.extend_from_slice(&lengths);
        page.extend_from_slice(body);
        page
    }

    /// The pages of an OGG's header and its sound, Vorbis's identification header of `channels` at `rate` first, and
    /// the last page's granule position `samples`, as an encoder writes them; the sound itself is not Vorbis.
    fn ogg(channels: u8, rate: u32, samples: u64) -> Vec<u8> {
        let mut header = b"\x01vorbis\0\0\0\0".to_vec();
        header.push(channels);
        header.extend_from_slice(&rate.to_le_bytes());
        header.extend_from_slice(&[0; 13]);
        let mut file = page(7, 0, &header);
        file.extend(page(7, u64::MAX, &[1; 300]));
        file.extend(page(7, samples / 2, &[2; 40]));
        // A page of another stream, which says nothing of this one's length.
        file.extend(page(9, samples.saturating_mul(4), &[3; 10]));
        file.extend(page(7, samples, &[4; 40]));
        file
    }

    #[test]
    fn a_sound_gives_a_hash_or_a_tone_with_a_label_a_loop_and_a_volume() {
        for wire in [
            json!({"kind": "sound", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788"}),
            json!({"kind": "sound", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788", "label": "The take", "loop": true,
                   "volume": 0.5}),
            json!({"kind": "sound", "tone": {"shape": "sine", "hz": 440, "secs": 0.5}, "label": "A"}),
            json!({"kind": "sound", "tone": {"shape": "click"}, "volume": 0}),
            json!({"kind": "sound", "tone": {"shape": "triangle", "hz": 20, "secs": 60}}),
        ] {
            let read = content(wire.clone()).unwrap_or_else(|error| panic!("{wire}: {error}"));
            assert_eq!(read.check(), Ok(()), "{wire}");
            assert_eq!(read.kind(), "sound");
            assert_eq!(serde_json::to_value(&read).unwrap(), wire);
        }
        let Content::Sound(click) =
            content(json!({"kind": "sound", "tone": {"shape": "click"}})).unwrap()
        else {
            panic!("a sound reads as a sound");
        };
        let SoundSource::Tone(tone) = click.source else {
            panic!("a tone is a tone");
        };
        assert_eq!((tone.hz(), tone.secs()), (CLICK_HZ, CLICK_SECS));
        assert_eq!((click.looped, click.volume()), (false, 1.0));
    }

    #[test]
    fn a_sound_with_more_or_none_of_hash_tone_and_synth_or_a_field_of_another_kind_does_not_read() {
        let synth = json!({"patch": {"seed": 1}});
        for (wire, says) in [
            (
                json!({"kind": "sound"}),
                "a sound item needs `hash`, a WAV or an OGG the canvas's store holds, `tone`",
            ),
            (
                json!({"kind": "sound", "hash": "0e7d91c4b2f35a6819e2d3c4b5a69788", "tone": {"shape": "click"}}),
                "gives one of `hash`, a file the canvas's store holds, `tone` and `synth`, not more",
            ),
            (
                json!({"kind": "sound", "tone": {"shape": "click"}, "synth": synth}),
                "gives one of `hash`, a file the canvas's store holds, `tone` and `synth`, not more",
            ),
            (
                json!({"kind": "sound", "tone": {"shape": "click"}, "text": "hi"}),
                "a sound item has no `text`; its fields are tone, hash, synth, label, loop, volume",
            ),
            (
                json!({"kind": "sound", "synth": {"patch": {}, "pitch": 3}}),
                "unknown field `pitch`",
            ),
            (
                json!({"kind": "sound", "tone": {"shape": "saw"}}),
                "unknown variant `saw`",
            ),
            (
                json!({"kind": "sound", "tone": {"shape": "sine", "pitch": 3}}),
                "unknown field `pitch`",
            ),
            (
                json!({"kind": "sound", "tone": {"shape": "click"}, "loop": 1}),
                "invalid type",
            ),
        ] {
            let error = content(wire.clone()).unwrap_err();
            assert!(error.contains(says), "{wire}: {error}");
        }
    }

    #[test]
    fn a_synth_reads_back_as_it_was_put_and_its_names_read_held_to_their_ranges() {
        let wire = json!({
            "kind": "sound",
            "synth": {
                "patch": {"seed": 3, "graph": {"nodes": [], "output": 0}},
                "note": 72,
                "secs": "hold",
                "velocity": "loud"
            },
            "label": "C5",
            "loop": true
        });
        let read = content(wire.clone()).unwrap();
        assert_eq!(read.check(), Ok(()));
        assert_eq!(serde_json::to_value(&read).unwrap(), wire);
        let Content::Sound(sound) = read else {
            panic!("a sound reads as a sound");
        };
        let SoundSource::Synth(synth) = sound.source else {
            panic!("a synth is a synth");
        };
        let names: Vec<(&str, &str)> = synth
            .follows()
            .into_iter()
            .map(|(field, name)| (field, name.as_str()))
            .collect();
        assert_eq!(names, [("secs", "hold"), ("velocity", "loud")]);
        // Each name as its field's default where it holds no number, and held to its range where it holds one.
        let at = synth.at(&|_| None);
        assert_eq!(
            (at.note, at.secs, at.release, at.velocity),
            (72.0, SYNTH_SECS, 0.0, 1.0)
        );
        assert!((at.pitch() - 2.0).abs() < 1e-12, "{}", at.pitch());
        let at = synth.at(&|name| match name.as_str() {
            "hold" => Some(100.0),
            _ => Some(0.25),
        });
        assert_eq!((at.secs, at.velocity), (MAX_SYNTH_SECS, 0.25));
        assert_eq!(at.length(), MAX_SYNTH_SECS);
    }

    #[test]
    fn a_synth_keeps_its_patch_an_object_within_its_size_and_its_numbers_within_their_ranges() {
        let synth =
            |fields: serde_json::Value| -> Synth { serde_json::from_value(fields).unwrap() };
        let big = "x".repeat(MAX_SYNTH_PATCH);
        for (given, says) in [
            (
                json!({"patch": [1, 2]}),
                "a synth's `patch` is a JSON object",
            ),
            (
                json!({"patch": {"note": big}}),
                "a synth's `patch` is at most 65536 bytes written as JSON",
            ),
            (
                json!({"patch": {}, "note": 128}),
                "`synth.note` is 128, and it is a number from 0 to 127",
            ),
            (
                json!({"patch": {}, "secs": 0}),
                "`synth.secs` is 0, and it is a number from 0.01 to 30",
            ),
            (
                json!({"patch": {}, "release": 11}),
                "`synth.release` is 11, and it is a number from 0 to 10",
            ),
            (
                json!({"patch": {}, "velocity": -0.5}),
                "`synth.velocity` is -0.5, and it is a number from 0 to 1",
            ),
        ] {
            let failure = synth(given.clone()).check().unwrap_err();
            assert_eq!(failure.code, Code::BadContent, "{given}");
            assert!(
                failure.message.contains(says),
                "{given}: {}",
                failure.message
            );
        }
        assert_eq!(
            synth(json!({"patch": {}, "note": 0.5, "secs": 30, "release": 10, "velocity": 0}))
                .check(),
            Ok(())
        );
    }

    #[test]
    fn a_tone_and_a_volume_keep_to_their_ranges() {
        for (wire, says) in [
            (
                json!({"shape": "sine", "secs": 1}),
                "a sine tone needs `hz`; only a click may leave it out",
            ),
            (
                json!({"shape": "square", "hz": 440}),
                "a square tone needs `secs`",
            ),
            (
                json!({"shape": "sine", "hz": 19.9, "secs": 1}),
                "a tone's `hz` is from 20 to 20000, and this one's is 19.9",
            ),
            (
                json!({"shape": "sine", "hz": 20001, "secs": 1}),
                "a tone's `hz` is from 20 to 20000",
            ),
            (
                json!({"shape": "click", "secs": 0.009}),
                "a tone's `secs` is from 0.01 to 60",
            ),
            (
                json!({"shape": "triangle", "hz": 440, "secs": 60.5}),
                "a tone's `secs` is from 0.01 to 60",
            ),
        ] {
            let read = content(json!({"kind": "sound", "tone": wire})).unwrap();
            let failure = read.check().unwrap_err();
            assert_eq!(failure.code, Code::BadContent);
            assert!(
                failure.message.contains(says),
                "{wire}: {}",
                failure.message
            );
        }
        for volume in [-0.1, 1.01] {
            let read =
                content(json!({"kind": "sound", "tone": {"shape": "click"}, "volume": volume}))
                    .unwrap();
            let failure = read.check().unwrap_err();
            assert!(
                failure
                    .message
                    .contains("a sound's `volume` is a gain from 0 to 1"),
                "{failure:?}"
            );
        }
    }

    #[test]
    fn a_sound_takes_no_do_and_its_label_keeps_to_the_cap_of_a_label() {
        let item: Item =
            serde_json::from_value(json!({"id": "chime", "content": {"kind": "sound", "tone":
            {"shape": "click"}}, "do": [{"toggle": "on"}]}))
            .unwrap();
        let failure = item.check_do().unwrap_err();
        assert!(
            failure.message.contains("a sound takes no `do`"),
            "{failure:?}"
        );
        let long = "a".repeat(crate::MAX_LABEL_BYTES + 1);
        let item: Item =
            serde_json::from_value(json!({"id": "chime", "content": {"kind": "sound", "tone":
            {"shape": "click"}, "label": long}}))
            .unwrap();
        assert_eq!(item.check_labels().unwrap_err().code, Code::TooLarge);
    }

    #[test]
    fn a_wav_of_pcm_or_floats_reads_its_facts_from_its_header() {
        for (tag, channels, rate, bits, frames, secs) in [
            (1, 1, 8_000, 16, 2_000, 0.25),
            (1, 2, 44_100, 8, 44_100, 1.0),
            (1, 1, 48_000, 24, 4_800, 0.1),
            (1, 2, 22_050, 32, 11_025, 0.5),
            (3, 1, 48_000, 32, 24_000, 0.5),
        ] {
            let facts = read_sound(&wav(tag, channels, rate, bits, frames)).unwrap();
            assert_eq!(
                facts,
                SoundFacts {
                    format: SoundFormat::Wav,
                    secs,
                    rate,
                    channels
                },
                "{tag} {bits}"
            );
        }
        // WAVE_FORMAT_EXTENSIBLE: the sub-format names floats.
        let mut extensible = wav(3, 2, 48_000, 32, 4_800);
        extensible[20..22].copy_from_slice(&0xfffe_u16.to_le_bytes());
        // A `fmt ` chunk of 40 bytes, whose sub-format's first two bytes are 3.
        let (head, tail) = extensible.split_at(36);
        let mut longer = head.to_vec();
        longer[16..20].copy_from_slice(&40u32.to_le_bytes());
        longer.extend_from_slice(&[22, 0, 32, 0, 3, 0, 0, 0]);
        longer.extend_from_slice(&3u16.to_le_bytes());
        longer.extend_from_slice(&[0; 14]);
        longer.extend_from_slice(tail);
        assert_eq!(read_sound(&longer).unwrap().secs, 0.1);
        // A chunk before `fmt `, of an odd length with its pad byte, is passed over.
        let plain = wav(1, 1, 8_000, 16, 800);
        let mut listed = plain[..12].to_vec();
        listed.extend_from_slice(b"LIST\x03\0\0\0abc\0");
        listed.extend_from_slice(&plain[12..]);
        assert_eq!(read_sound(&listed).unwrap().secs, 0.1);
        // A `data` chunk that says it is longer than the file is as long as the file.
        let mut cut = wav(1, 1, 8_000, 16, 800);
        cut.truncate(44 + 400);
        assert_eq!(read_sound(&cut).unwrap().secs, 0.025);
    }

    #[test]
    fn a_file_that_is_no_sound_the_canvas_plays_is_refused_and_says_why() {
        let mut no_data = wav(1, 1, 8_000, 16, 10);
        no_data.truncate(36);
        let mut twelve = wav(1, 1, 8_000, 16, 10);
        twelve[34..36].copy_from_slice(&12u16.to_le_bytes());
        let mut mismatch = wav(1, 2, 8_000, 16, 10);
        mismatch[32..34].copy_from_slice(&2u16.to_le_bytes());
        for (bytes, says) in [
            (b"ID3\x03 an mp3".to_vec(), "it is neither a WAV nor an OGG"),
            (Vec::new(), "it is neither a WAV nor an OGG"),
            (b"RIFF\0\0\0\0WAVE".to_vec(), "the WAV has no `fmt ` chunk"),
            (no_data, "the WAV has no `data` chunk"),
            (wav(1, 1, 8_000, 16, 0), "the WAV holds no samples"),
            (twelve, "the WAV's samples are PCM of 12 bits"),
            (
                wav(3, 1, 8_000, 16, 10),
                "the WAV's samples are floats of 16 bits",
            ),
            (
                wav(2, 1, 8_000, 16, 10),
                "of the format 0x0002, neither PCM nor floats",
            ),
            (wav(1, 0, 8_000, 16, 10), "do not agree"),
            (mismatch, "do not agree"),
            (wav(1, 1, 0, 16, 10), "do not agree"),
            (b"OggS".to_vec(), "the OGG's first page does not read"),
            (page(1, 0, b"\x01opus head"), "the OGG holds no Vorbis"),
            (ogg(2, 44_100, 0), "the OGG holds no samples"),
            (
                ogg(0, 44_100, 100),
                "version 0, 0 channels and 44100 samples a second",
            ),
        ] {
            let failure = read_sound(&bytes).unwrap_err();
            assert_eq!(failure.code, Code::BadContent);
            assert!(
                failure.message.starts_with("the sound does not read: "),
                "{}",
                failure.message
            );
            assert!(
                failure.message.contains(says),
                "{says}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn a_sound_that_plays_longer_than_a_day_is_refused_as_it_is_read() {
        // An OGG whose last granule position claims more than a day at a rate of 1.
        let failure = read_sound(&ogg(1, 1, 86_401)).unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure.message.contains(
                "the sound plays 86401 seconds once, and a sound plays at most 86400 seconds"
            ),
            "{}",
            failure.message
        );
        let far = read_sound(&ogg(1, 1, u64::MAX - 1)).unwrap_err();
        assert_eq!(far.code, Code::BadContent);
        assert_eq!(read_sound(&ogg(1, 1, 86_400)).unwrap().secs, 86_400.0);
        // A WAV's longest is 4 GiB of one byte a frame at a rate of 1: past a day too.
        let mut long = wav(1, 1, 1, 8, 1);
        long[40..44].copy_from_slice(&100_000u32.to_le_bytes());
        long.resize(44 + 100_000, 0);
        assert_eq!(read_sound(&long).unwrap_err().code, Code::BadContent);
    }

    #[test]
    fn an_ogg_reads_its_rate_and_channels_from_vorbis_and_its_length_from_its_last_page() {
        assert_eq!(
            read_sound(&ogg(2, 44_100, 22_050)).unwrap(),
            SoundFacts {
                format: SoundFormat::Ogg,
                secs: 0.5,
                rate: 44_100,
                channels: 2
            }
        );
        // Bytes after the last whole page are passed over.
        let mut tail = ogg(1, 8_000, 4_000);
        tail.extend_from_slice(b"Og");
        assert_eq!(read_sound(&tail).unwrap().secs, 0.5);
    }

    #[test]
    fn a_sound_transport_plays_stops_and_flips() {
        assert!(SoundTransport::Play.plays(true) && SoundTransport::Play.plays(false));
        assert!(!SoundTransport::Stop.plays(true) && !SoundTransport::Stop.plays(false));
        assert!(SoundTransport::Toggle.plays(false) && !SoundTransport::Toggle.plays(true));
        let names = SoundTransport::ALL.map(SoundTransport::name);
        assert_eq!(names, ["play", "stop", "toggle"]);
    }

    #[test]
    fn sounding_is_true_while_its_sound_plays_and_false_for_one_that_is_no_sound() {
        let expression: Expression = serde_json::from_value(
            json!({"and": [{"sounding": "chime"}, {"not": {"sounding": "gone"}}]}),
        )
        .unwrap();
        assert_eq!(expression.sounds(), [&id("chime"), &id("gone")]);
        assert_eq!(
            expression.type_in(&|_| None),
            Ok(Some(crate::StateType::Bool))
        );
        let playing = |item: &Id| (item.as_str() == "chime").then_some(true);
        assert_eq!(
            expression.eval_with(&|_| None, &|_| None, &playing, &|_| false),
            Some(StateValue::Bool(true))
        );
        assert_eq!(
            expression.eval_with(&|_| None, &|_| None, &|_| Some(false), &|_| false),
            Some(StateValue::Bool(false))
        );
        // Without the board's sounds, as a check works it out, a sound is quiet.
        assert_eq!(expression.eval(&|_| None), Some(StateValue::Bool(false)));
    }

    #[test]
    fn what_names_a_sound_must_name_a_sound_item_of_the_board() {
        let actions: Vec<Action> = serde_json::from_value(json!([
            {"sound": "chime", "transport": "play"},
            {"set": {"on": {"sounding": "drum"}}},
        ]))
        .unwrap();
        let links: Links =
            serde_json::from_value(json!({"go": [{"sound": "bell", "transport": "stop"}]}))
                .unwrap();
        let live: Live = serde_json::from_value(json!({"shown": {"sounding": "chime"}})).unwrap();
        let named: Vec<(String, &Id)> = item_sounds(&actions, &links, &live);
        assert_eq!(
            named,
            [
                ("do[0].sound".to_owned(), &id("chime")),
                ("do[1].set.on".to_owned(), &id("drum")),
                ("links.go[0].sound".to_owned(), &id("bell")),
                ("live.shown".to_owned(), &id("chime")),
            ]
        );
        let (at, failure) =
            item_sound_failure(&actions, &links, &live, |item| item.as_str() != "drum").unwrap();
        assert_eq!(at, "do[1].set.on");
        assert_eq!(failure.code, Code::BadDocument);
        assert!(
            failure
                .message
                .contains("names the sound `drum`, which is no sound item of the board")
        );
        assert_eq!(item_sound_failure(&actions, &links, &live, |_| true), None);

        let keys: Keys =
            serde_json::from_value(json!({"Space": [{"sound": "chime", "transport": "toggle"}]}))
                .unwrap();
        let when: Vec<When> =
            serde_json::from_value(json!([{"changes": "on", "do": [{"sound": "x",
            "transport": "play"}]}]))
            .unwrap();
        let clocks: Clocks =
            serde_json::from_value(json!({"song": {"cues": [{"at": 1, "do": [{"sound": "y",
            "transport": "play"}]}]}}))
            .unwrap();
        let layout: Node =
            serde_json::from_value(json!({"column": [{"item": "chime", "live": {"shown":
            {"sounding": "z"}}}]}))
            .unwrap();
        let no_actions: [Action; 0] = [];
        let problems = sound_use_problems(
            [(2, &id("pad"), &no_actions[..], &links, &Live::default())],
            |item| item.as_str() == "chime",
            Some(&layout),
            &keys,
            &when,
            &clocks,
        );
        let places: Vec<&str> = problems.iter().map(|problem| problem.at.as_str()).collect();
        assert_eq!(
            places,
            [
                "items[2].links.go[0].sound",
                "layout",
                "when[0].do[0].sound",
                "clocks.song.cues[0].do[0].sound"
            ]
        );
        assert!(
            problems
                .iter()
                .all(|problem| problem.code == Code::BadDocument)
        );
        assert!(
            problems[1]
                .message
                .contains("the node at layout.column[0]: live.shown names the sound `z`")
        );

        // A node that holds nothing but the sound leaves the layout with it, and names it no more.
        let both: Node = serde_json::from_value(json!({"column": [
            {"item": "chime", "live": {"shown": {"sounding": "chime"}}},
            {"row": [{"item": "chime"}, {"item": "pad"}], "live": {"shown": {"sounding": "chime"}}}
        ]}))
        .unwrap();
        assert_eq!(
            layout_sounds_without(&both, &id("chime")),
            [("layout.column[1]".to_owned(), &id("chime"))]
        );
    }

    #[test]
    fn a_tempo_reads_no_sound() {
        let clocks: Clocks = serde_json::from_value(
            json!({"song": {"tempo": {"choose": [{"sounding": "chime"}, 60, 90]}}}),
        )
        .unwrap();
        let problems = crate::clock_problems(&clocks, |_| None);
        assert!(
            problems
                .iter()
                .any(|problem| problem.message.contains("a clock's `tempo` reads a sound")),
            "{problems:?}"
        );
    }
}
