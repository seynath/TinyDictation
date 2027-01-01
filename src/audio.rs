//! Microphone capture -> mono f32 @ 16 kHz chunks (TinyASR's audio contract).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::mpsc::{channel, Receiver, Sender};

pub struct Mic {
    _stream: cpal::Stream,
    pub rx: Receiver<Vec<f32>>,
    pub level_rx: Receiver<f32>,
}

pub fn start(gain: f32) -> Result<Mic, String> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or("no microphone found")?;
    let config = device
        .default_input_config()
        .map_err(|e| format!("mic config: {e}"))?;
    let channels = config.channels() as usize;
    let rate = config.sample_rate().0;
    let (tx, rx) = channel::<Vec<f32>>();
    let (ltx, level_rx) = channel::<f32>();

    let mut resampler = Resampler::new(rate, 16_000);
    let mut make_cb = |tx: Sender<Vec<f32>>, ltx: Sender<f32>| {
        move |mono: &[f32]| {
            let peak = mono.iter().fold(0f32, |a, s| a.max(s.abs()));
            let _ = ltx.send(peak);
            let gained: Vec<f32> = mono
                .iter()
                .map(|s| (s * gain).clamp(-1.0, 1.0))
                .collect();
            let out = resampler.process(&gained);
            if !out.is_empty() {
                let _ = tx.send(out);
            }
        }
    };

    let err_fn = |e| eprintln!("mic stream error: {e}");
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
    Ok(Mic { _stream: stream, rx, level_rx })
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
