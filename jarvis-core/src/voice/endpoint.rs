//! When an utterance is over: after a silence, or when only a steady noise is left.
//!
//! To a level gate a fan close to the microphone is never silence, so it would keep the
//! recording open to its limit. Speech rises and falls from syllable to syllable; sound that
//! stays well under the loudest speech, at one level, is the room. (The idea and its measured
//! limits come from Freefall's `audio/vad.py`, MIT.)

use super::audio::{rms, BLOCK, BLOCK_MS};

/// Steady sound this long after speech ends the utterance.
const NOISE_MS: u32 = 750;
/// At least this far under the loudest speech (10 dB)…
const UNDER_PEAK: f32 = 3.16;
/// …and within this range the whole time (6 dB).
const STEADY: f32 = 2.0;

#[derive(Debug, PartialEq)]
pub enum End {
    Silence,
    /// Only the room is left, this loud.
    Noise(f32),
}

pub struct Endpoint {
    silence_ms: u32,
    silent: u32,
    steady: u32,
    lowest: f32,
    highest: f32,
    peak: f32,
}

impl Endpoint {
    /// `heard` is speech recorded before this point, for its loudness.
    pub fn new(silence_ms: u32, heard: &[i16]) -> Self {
        let peak = heard.chunks(BLOCK).map(rms).fold(0.0, f32::max);
        Self { silence_ms, silent: 0, steady: 0, lowest: 0.0, highest: 0.0, peak }
    }

    /// One more frame, at `level`; `loud` when it is above the speech threshold.
    pub fn frame(&mut self, level: f32, loud: bool) -> Option<End> {
        if !loud {
            if self.peak > 0.0 {
                self.silent += BLOCK_MS;
            }
            // Silence neither extends nor breaks a run of steady noise.
            return (self.silent >= self.silence_ms && self.peak > 0.0).then_some(End::Silence);
        }
        self.silent = 0;
        self.peak = self.peak.max(level);
        if level * UNDER_PEAK > self.peak {
            self.steady = 0;
            return None;
        }
        let (lowest, highest) = (self.lowest.min(level), self.highest.max(level));
        if self.steady > 0 && highest <= lowest * STEADY {
            (self.lowest, self.highest) = (lowest, highest);
            self.steady += BLOCK_MS;
        } else {
            (self.lowest, self.highest) = (level, level);
            self.steady = BLOCK_MS;
        }
        (self.steady >= NOISE_MS).then_some(End::Noise(self.highest))
    }

    /// Has anybody spoken yet?
    pub fn speech(&self) -> bool {
        self.peak > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frame that ends it, with a speech threshold of 0.02.
    fn end(levels: impl IntoIterator<Item = f32>) -> Option<(usize, End)> {
        let mut endpoint = Endpoint::new(700, &[]);
        levels.into_iter().enumerate().find_map(|(i, level)| endpoint.frame(level, level > 0.02).map(|end| (i, end)))
    }

    #[test]
    fn silence_ends_speech_only() {
        assert_eq!(end([0.001; 50]), None, "nobody spoke yet");
        let said = [0.2, 0.1].into_iter().chain([0.001; 20]);
        assert_eq!(end(said), Some((10, End::Silence)));
    }

    #[test]
    fn a_fan_does_not_keep_it_open() {
        let fan = [0.3, 0.2, 0.25].into_iter().chain([0.03, 0.035].into_iter().cycle().take(200));
        assert_eq!(end(fan), Some((12, End::Noise(0.035))));
    }

    #[test]
    fn quiet_words_are_not_noise() {
        // Syllables far under the loudest word, but up and down by more than 6 dB.
        let words = [0.3].into_iter().chain([0.03, 0.08, 0.025, 0.07].into_iter().cycle().take(200));
        assert_eq!(end(words), None);
        assert_eq!(end([0.1; 200]), None, "one long loud sound");
    }

    #[test]
    fn what_was_heard_before_counts() {
        let mut endpoint = Endpoint::new(160, &[8000; BLOCK]);
        assert!(endpoint.speech());
        assert_eq!(endpoint.frame(0.0, false), None);
        assert_eq!(endpoint.frame(0.0, false), Some(End::Silence));
    }
}
