//! Voice: who speaks and how (identity, dialects, personas, grammar, speech text), and
//! the audio side (microphone, wake word, speech-to-text, text-to-speech, the voice loop).

pub mod grammar;
pub mod identity;
pub mod speech_text;
pub mod edge_token;
pub mod audio;
pub mod tts;
pub mod wake;
pub mod stt;
pub mod quick_stt;
pub mod listen;
pub mod endpoint;
pub mod pipeline;
pub mod speaker;
pub mod credits;
pub mod aec;
pub mod dsp;
