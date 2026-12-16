//! A synth's note (canvas #65): a symbios-audio patch, read as its sound item is put, and baked into samples on the
//! canvas's pool ([`super::Grower`]): its note held and let go as symbios-audio's mixdown plays an event, retuned at
//! synthesis so that its length does not change with its pitch, at [`SYNTH_RATE`] in one channel, its end faded over
//! [`FADE_SAMPLES`] so that a note cut as it rings ends without a click, and written as a 16-bit WAV, which the sound
//! engine plays as it plays a file ([`crate::sound::Bake`]).
//!
//! A build without the feature `audio` reads no patch: a synth is refused as it is put, and one a board kept from an
//! earlier build does not bake, with the reason.

use serde_json::Value;
use symbios_canvas_protocol::{Code, Failure, Synth, SynthAt};

/// The rate a synth bakes at, in samples a second: the rate the canvas makes its tones at.
#[cfg(feature = "audio")]
pub const SYNTH_RATE: u32 = crate::sound::TONE_RATE;

/// How many samples a note's end fades over: 5 ms, as a tone's does, or a quarter of the note when that is shorter.
#[cfg(feature = "audio")]
pub const FADE_SAMPLES: usize = 240;

/// Whether the synth's patch reads as symbios-audio's `AudioPatch`: bounded by its envelope, a graph whose output is
/// one of its nodes, with no cycle, no two nodes of one id and no connection to a node it lacks; [`Code::BadContent`]
/// if not. A build without the feature `audio` refuses every synth.
pub fn check(synth: &Synth) -> Result<(), Failure> {
    patch_of(&synth.patch).map(drop).map_err(|why| {
        Failure::new(
            Code::BadContent,
            format!("`content.synth.patch` does not read as a patch: {why}"),
            "give the patch as symbios-audio writes an `AudioPatch`, {\"seed\": 0, \"graph\": {\"nodes\": [...], \
             \"output\": 0}}, its output one of its nodes, with no cycle; or run a canvas built with every feature, \
             as a full build is",
        )
    })
}

/// The patch `given` as symbios-audio reads it, bounded by its envelope, and why it does not read when it does not.
#[cfg(feature = "audio")]
fn patch_of(given: &Value) -> Result<symbios_audio::AudioPatch, String> {
    use symbios_audio::{AudioPatch, ClampToEnvelope, Envelope, topo_sort};
    let mut patch: AudioPatch =
        serde_json::from_value(given.clone()).map_err(|error| error.to_string())?;
    patch.clamp_to_envelope(&Envelope::default());
    topo_sort(&patch.graph).map_err(|error| format!("its graph is no graph to bake: {error}"))?;
    Ok(patch)
}

/// What a build without the feature `audio` says of a patch.
#[cfg(not(feature = "audio"))]
fn patch_of(_: &Value) -> Result<(), String> {
    Err("this canvas was built without its `audio` feature, so it bakes no synth".to_owned())
}

/// Bakes the patch `given` at `at`, its numbers read: its note held for `at.secs` seconds and let go to ring for
/// `at.release` seconds more, at `at.velocity`, its pitch moved by `at.note` as an event's pitch is, retuned so that
/// its length stays; its end faded ([`fade_end`]); written as a 16-bit WAV of one channel at [`SYNTH_RATE`]. Run on
/// the canvas's pool.
#[cfg(feature = "audio")]
pub fn bake(given: &Value, at: SynthAt) -> Result<Vec<u8>, String> {
    use symbios_audio::{
        Event, Instrument, PitchMode, SequenceRecipe, Track, bake_sequence,
        samples_to_wav_bytes_pcm16,
    };
    let patch = patch_of(given)?;
    // INTENTIONAL: each number is held to its range, far within an f32's, as the protocol reads it.
    #[allow(clippy::cast_possible_truncation)]
    let (secs, release, pitch, velocity) = (
        at.secs as f32,
        at.release as f32,
        at.pitch() as f32,
        at.velocity as f32,
    );
    // At 60 beats a minute a beat is a second, so the mixdown's beats are the synth's seconds.
    let recipe = SequenceRecipe {
        bpm: 60.0,
        sample_rate: SYNTH_RATE,
        duration_beats: secs + release,
        loop_start_beats: None,
        loop_crossfade_beats: 0.0,
        instruments: vec![Instrument {
            id: "note".to_owned(),
            patch,
        }],
        tracks: vec![Track {
            events: vec![Event {
                time_beats: 0.0,
                instrument_id: "note".to_owned(),
                pitch_multiplier: pitch,
                volume: velocity,
                gate_beats: secs,
                release_beats: release,
                pitch_mode: PitchMode::TimePreserving,
            }],
        }],
    };
    let mut samples = bake_sequence(&recipe);
    fade_end(&mut samples);
    Ok(samples_to_wav_bytes_pcm16(&samples, SYNTH_RATE))
}

/// What a build without the feature `audio` bakes: nothing, with the reason.
#[cfg(not(feature = "audio"))]
pub fn bake(given: &Value, _: SynthAt) -> Result<Vec<u8>, String> {
    patch_of(given).map(|()| Vec::new())
}

/// Fades the last [`FADE_SAMPLES`] of `samples` out, or the last quarter of them when that is fewer, to silence at
/// their end.
#[cfg(feature = "audio")]
pub fn fade_end(samples: &mut [f32]) {
    let fade = FADE_SAMPLES.min(samples.len() / 4).max(1);
    for (from_end, sample) in samples.iter_mut().rev().take(fade).enumerate() {
        // INTENTIONAL: both counts are at most FADE_SAMPLES.
        #[allow(clippy::cast_precision_loss)]
        let gain = from_end as f32 / fade as f32;
        *sample *= gain;
    }
}

#[cfg(all(test, feature = "audio"))]
mod tests {
    use serde_json::json;
    use symbios_canvas_protocol::Synth;

    use super::*;

    fn synth(patch: Value) -> Synth {
        serde_json::from_value(json!({ "patch": patch })).unwrap()
    }

    #[test]
    fn a_notes_end_fades_to_silence_and_a_short_one_over_its_last_quarter() {
        let mut long = vec![1.0_f32; 1000];
        fade_end(&mut long);
        assert_eq!(long[999], 0.0);
        assert!(long[1000 - FADE_SAMPLES] < 1.0);
        assert!(
            long[..1000 - FADE_SAMPLES]
                .iter()
                .all(|sample| *sample == 1.0)
        );
        let mut short = vec![1.0_f32; 8];
        fade_end(&mut short);
        assert_eq!(short, [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 0.0]);
        fade_end(&mut []);
    }

    #[test]
    fn a_patch_reads_as_symbios_audio_writes_it_and_one_that_is_no_graph_is_refused() {
        let sine = json!({
            "seed": 1,
            "graph": {"nodes": [{"id": 0, "kind": {"kind": "Sine", "freq_hz": 440.0, "amplitude": 0.5}}], "output": 0}
        });
        assert_eq!(check(&synth(sine)), Ok(()));
        for (patch, says) in [
            (
                json!({"graph": {"nodes": [], "output": 3}}),
                "its graph is no graph to bake",
            ),
            (json!({"graph": {"nodes": "many"}}), "invalid type"),
        ] {
            let failure = check(&synth(patch.clone())).unwrap_err();
            assert_eq!(failure.code, Code::BadContent, "{patch}");
            assert!(
                failure.message.contains(says),
                "{patch}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn a_note_bakes_its_length_as_a_wav_and_its_pitch_moves_its_tone() {
        let sine = json!({
            "seed": 1,
            "graph": {"nodes": [{"id": 0, "kind": {"kind": "Sine", "freq_hz": 440.0, "amplitude": 0.5}}], "output": 0}
        });
        let at = |note: f64| SynthAt {
            note,
            secs: 0.25,
            release: 0.25,
            velocity: 1.0,
        };
        let wav = bake(&sine, at(60.0)).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        // A 16-bit WAV of one channel: a 44-byte header and two bytes a sample, half a second of them.
        assert_eq!(wav.len(), 44 + 2 * 24_000);
        // An octave up crosses zero twice as often.
        let crossings = |wav: &[u8]| {
            let samples: Vec<i16> = wav[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| i16::from_le_bytes(*pair))
                .collect();
            samples
                .windows(2)
                .filter(|pair| (pair[0] < 0) != (pair[1] < 0))
                .count()
        };
        let (low, high) = (crossings(&wav), crossings(&bake(&sine, at(72.0)).unwrap()));
        assert!(
            (f64::from(u32::try_from(high).unwrap()) / f64::from(u32::try_from(low).unwrap())
                - 2.0)
                .abs()
                < 0.05,
            "{low} and {high} crossings"
        );
    }
}
