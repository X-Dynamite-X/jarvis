//! Echo cancellation through PipeWire/PulseAudio's WebRTC canceller, and whether the
//! speakers are private (headphones), so that talking over a reply can interrupt it.
//!
//! With open laptop speakers the microphone hears Jarvis itself. `[voice] echo_guard =
//! "aec"` loads `module-echo-cancel` (if it is not loaded already), and Jarvis then records
//! from its cancelled source and plays to its sink: the canceller subtracts what is being
//! played from what the microphone hears. Nothing system-wide changes: the module lives until
//! PipeWire restarts, and only Jarvis uses it.

use std::process::Command;

pub const SOURCE: &str = "jarvis_aec_source";
pub const SINK: &str = "jarvis_aec_sink";
/// Words in an output's name, description or port that mean only you hear it.
const PRIVATE: [&str; 6] = ["headphone", "headset", "earbud", "earpiece", "airpod", "in-ear"];

fn pactl(args: &[&str]) -> Result<String, String> {
    let out = Command::new(crate::tools::exec::resolve_binary("pactl"))
        .args(args)
        .output()
        .map_err(|e| format!("pactl: {e} (install pulseaudio-utils)"))?;
    let text = String::from_utf8_lossy(if out.stdout.is_empty() { &out.stderr } else { &out.stdout }).trim().to_string();
    if out.status.success() { Ok(text) } else { Err(text) }
}

fn present() -> bool {
    pactl(&["list", "short", "sources"]).is_ok_and(|out| out.lines().any(|line| line.split('\t').nth(1) == Some(SOURCE)))
}

/// Load the canceller if needed. Err says why it cannot be used.
pub fn ensure() -> Result<(), String> {
    if present() {
        return Ok(());
    }
    let loaded = pactl(&[
        "load-module",
        "module-echo-cancel",
        "aec_method=webrtc",
        &format!("source_name={SOURCE}"),
        &format!("sink_name={SINK}"),
        "source_properties=device.description=Jarvis-echo-cancelled-mic",
        "sink_properties=device.description=Jarvis-echo-cancelled-speaker",
    ]);
    match loaded {
        Ok(_) if present() => Ok(()),
        Ok(_) => Err("module-echo-cancel did not load".into()),
        Err(e) => Err(if e.is_empty() { "module-echo-cancel did not load".into() } else { e }),
    }
}

/// Whether the output `wanted` (a sink name or part of it; empty = the default) is one only
/// you hear, from `pactl list sinks` and the default sink's name.
fn private_in(listing: &str, default_sink: &str, wanted: &str) -> bool {
    let target = if wanted.trim().is_empty() { default_sink.trim() } else { wanted.trim() };
    if target.is_empty() {
        return false;
    }
    let target = target.to_lowercase();
    listing.split("\nSink #").any(|block| {
        let field = |name: &str| {
            block.lines().find_map(|line| line.trim().strip_prefix(name).map(|v| v.trim().to_lowercase())).unwrap_or_default()
        };
        let name = field("Name:");
        if name.is_empty() || !name.contains(&target) {
            return false;
        }
        let said = format!("{name} {} {}", field("Description:"), field("Active Port:"));
        PRIVATE.iter().any(|word| said.contains(word))
    })
}

/// Whether Jarvis's speaker output (`[voice] output_device`, else the default) is private.
pub fn private_output(output_device: &str) -> bool {
    let listing = pactl(&["list", "sinks"]).unwrap_or_default();
    let default_sink = pactl(&["get-default-sink"]).unwrap_or_default();
    private_in(&format!("\n{listing}"), &default_sink, output_device)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "
Sink #57
\tState: RUNNING
\tName: alsa_output.pci-0000_00_1f.3.analog-stereo
\tDescription: Built-in Audio Analog Stereo
\tActive Port: analog-output-headphones
Sink #80
\tName: bluez_output.AA_BB.1
\tDescription: Living room speaker
\tActive Port: speaker-output
";

    #[test]
    fn headphones_are_private_and_speakers_are_not() {
        let built_in = "alsa_output.pci-0000_00_1f.3.analog-stereo";
        assert!(private_in(LISTING, built_in, ""));
        assert!(!private_in(LISTING, built_in, "bluez_output"));
        assert!(!private_in(&LISTING.replace("analog-output-headphones", "analog-output-speaker"), built_in, ""));
        assert!(!private_in(LISTING, "", ""), "no default sink");
    }
}
