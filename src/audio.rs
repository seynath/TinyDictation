//! Microphone capture -> mono f32 @ 16 kHz chunks (TinyASR's audio contract).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::mpsc::{channel, Receiver, Sender};

pub struct Mic {
    _stream: cpal::Stream,
    pub rx: Receiver<Vec<f32>>,
    pub level_rx: Receiver<f32>,
    pub error_rx: Receiver<String>,
}

/// Names of available input devices, in host order, de-duplicated.
/// Empty when the host enumerates none (caller falls back to default).
pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let mut names: Vec<String> = Vec::new();
    if let Ok(devices) = host.input_devices() {
        for device in devices {
            if let Ok(name) = device.name() {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    names
}

/// Start capture. `gain` is the manual multiplier; `auto_gain` (whisper
/// mode) adds an adaptive stage targeting a ~0.45 peak, total gain
/// clamped to 1..=14; `device_name` selects an input by exact name
/// ("" or not found = system default device).
pub fn start(gain: f32, auto_gain: bool, device_name: &str) -> Result<Mic, String> {
    let host = cpal::default_host();
    let chosen = if device_name.is_empty() {
        None
    } else {
        host.input_devices().ok().and_then(|mut devices| {
            devices.find(|d| d.name().map(|n| n == device_name).unwrap_or(false))
        })
    };
    let device = chosen
        .or_else(|| host.default_input_device())
        .ok_or("No microphone found — plug one in or pick one in Settings → Microphone")?;
    let config = device
        .default_input_config()
        .map_err(|e| format!("mic config: {e}"))?;
    let channels = config.channels() as usize;
    let rate = config.sample_rate().0;
    let (tx, rx) = channel::<Vec<f32>>();
    let (ltx, level_rx) = channel::<f32>();

    let mut resampler = Resampler::new(rate, 16_000);
    // Auto-gain state, moved into the (single) stream callback below:
    // a peak envelope (fast attack, slow release) and the adaptive gain
    // derived from it (drops fast against clipping, rises slowly so
    // pauses don't pump room noise up between words).
    let mut envelope = 0f32;
    let mut agc_gain = 1f32;
    let mut make_cb = |tx: Sender<Vec<f32>>, ltx: Sender<f32>| {
        move |mono: &[f32]| {
            let peak = mono.iter().fold(0f32, |a, s| a.max(s.abs()));
            let total_gain = if auto_gain {
                let coeff = if peak > envelope { 0.6 } else { 0.02 };
                envelope += (peak - envelope) * coeff;
                if envelope > 0.003 {
                    // Below ~-50 dBFS treat as silence: hold the gain
                    // instead of chasing noise up to maximum.
                    let desired = (0.45 / envelope).clamp(1.0, 14.0);
                    let gcoeff = if desired < agc_gain { 0.5 } else { 0.08 };
                    agc_gain += (desired - agc_gain) * gcoeff;
                    agc_gain = agc_gain.clamp(1.0, 14.0);
                }
                (gain * agc_gain).clamp(1.0, 14.0)
            } else {
                gain
            };
            let gained: Vec<f32> =
                mono.iter().map(|s| soft_clamp(s * total_gain)).collect();
            // Report the post-gain level so the pill meter matches what
            // the recogniser hears (matters most in whisper mode).
            let level = gained.iter().fold(0f32, |a, s| a.max(s.abs()));
            let _ = ltx.send(level);
            let out = resampler.process(&gained);
            if !out.is_empty() {
                let _ = tx.send(out);
            }
        }
    };

    let (etx, error_rx) = channel::<String>();
    let err_fn = move |e| {
        eprintln!("mic stream error: {e}");
        let _ = etx.send(format!("Microphone stopped ({e}) — check the device, then dictate again"));
    };
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => {
            let mut cb = make_cb(tx, ltx);
            device.build_input_stream(
                &config.into(),
                move |data: &[f32], _| cb(&downmix(data, channels)),
                err_fn,
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let mut cb = make_cb(tx, ltx);
            device.build_input_stream(
                &config.into(),
                move |data: &[i16], _| {
                    let f: Vec<f32> = data.iter().map(|s| *s as f32 / 32768.0).collect();
                    cb(&downmix(&f, channels))
                },
                err_fn,
                None,
            )
        }
        cpal::SampleFormat::U16 => {
            let mut cb = make_cb(tx, ltx);
            device.build_input_stream(
                &config.into(),
                move |data: &[u16], _| {
                    let f: Vec<f32> = data
                        .iter()
                        .map(|s| (*s as f32 - 32768.0) / 32768.0)
                        .collect();
                    cb(&downmix(&f, channels))
                },
                err_fn,
                None,
            )
        }
        other => return Err(format!("unsupported mic sample format {other:?}")),
    }
    .map_err(|e| format!("mic stream: {e}"))?;

    stream.play().map_err(|e| format!("mic play: {e}"))?;
    Ok(Mic { _stream: stream, rx, level_rx, error_rx })
}

/// Soft-knee limiter: linear below 0.85, asymptotic to ±1 above it, so
/// auto-gain overshoot rounds off instead of hard-clipping consonants.
fn soft_clamp(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.85 {
        x
    } else {
        x.signum() * (0.85 + 0.149 * (1.0 - (-(a - 0.85) / 0.15).exp()))
    }
}

fn downmix(data: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return data.to_vec();
    }
    data.chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Simple linear resampler with carried phase; plenty for 16 kHz ASR input.
struct Resampler {
    ratio: f64, // input samples per output sample
    pos: f64,
    last: f32,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Resampler { ratio: from as f64 / to as f64, pos: 0.0, last: 0.0 }
    }
    fn process(&mut self, input: &[f32]) -> Vec<f32> {
        if (self.ratio - 1.0).abs() < 0.001 {
            return input.to_vec();
        }
        let mut out = Vec::with_capacity((input.len() as f64 / self.ratio) as usize + 2);
        let mut i = self.pos;
        while i < input.len() as f64 {
            let idx = i.floor() as usize;
            let frac = (i - idx as f64) as f32;
            let a = if idx == 0 { self.last } else { input[idx - 1] };
            let b = input[idx];
            out.push(a + (b - a) * frac);
            i += self.ratio;
        }
        self.pos = i - input.len() as f64;
        if let Some(l) = input.last() {
            self.last = *l;
        }
        out
    }
}

/// Read a WAV file (PCM16 / float32, any rate/channels) -> mono f32 @16k.
pub fn read_wav_16k(path: &std::path::Path) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read wav: {e}"))?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" {
        return Err("not a WAV file".into());
    }
    let mut rate = 16000u32;
    let mut channels = 1usize;
    let mut bits = 16u16;
    let mut fmt = 1u16;
    let mut data: Option<&[u8]> = None;
    let mut off = 12;
    while off + 8 <= bytes.len() {
        let id = &bytes[off..off + 4];
        let size = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        let body = &bytes[off + 8..(off + 8 + size).min(bytes.len())];
        match id {
            b"fmt " if body.len() >= 16 => {
                fmt = u16::from_le_bytes(body[0..2].try_into().unwrap());
                channels = u16::from_le_bytes(body[2..4].try_into().unwrap()) as usize;
                rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                bits = u16::from_le_bytes(body[14..16].try_into().unwrap());
            }
            b"data" => data = Some(body),
            _ => {}
        }
        off += 8 + size + (size % 2);
    }
    let data = data.ok_or("wav has no data chunk")?;
    let mono: Vec<f32> = match (fmt, bits) {
        (1, 16) => {
            let samples: Vec<f32> = data
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes(b.try_into().unwrap()) as f32 / 32768.0)
                .collect();
            downmix(&samples, channels)
        }
        (3, 32) => {
            let samples: Vec<f32> = data
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect();
            downmix(&samples, channels)
        }
        _ => return Err(format!("unsupported wav fmt={fmt} bits={bits}")),
    };
    let mut r = Resampler::new(rate, 16_000);
    Ok(r.process(&mono))
}

/// Write mono f32 @ 16 kHz samples as a PCM16 WAV (the exact format
/// `read_wav_16k` and TinyASR expect). Useful for saving a dictation
/// clip to re-transcribe or attach to a bug report.
pub fn write_wav_16k(path: &std::path::Path, samples: &[f32]) -> Result<(), String> {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&16_000u32.to_le_bytes());
    bytes.extend_from_slice(&32_000u32.to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, bytes).map_err(|e| format!("write wav: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_clamp_is_linear_then_bounded() {
        assert_eq!(soft_clamp(0.5), 0.5);
        assert_eq!(soft_clamp(-0.85), -0.85);
        assert!(soft_clamp(2.0) < 1.0 && soft_clamp(2.0) > 0.99);
        assert!(soft_clamp(-10.0) > -1.0);
    }

    #[test]
    fn wav_roundtrip() {
        let samples: Vec<f32> = (0..1600).map(|i| (i as f32 / 1600.0) * 0.8 - 0.4).collect();
        let path = std::env::temp_dir()
            .join(format!("tinydictation-wav-test-{}.wav", std::process::id()));
        write_wav_16k(&path, &samples).unwrap();
        let back = read_wav_16k(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.len(), samples.len());
        for (a, b) in samples.iter().zip(&back) {
            assert!((a - b).abs() < 0.001, "{a} vs {b}");
        }
    }
}
