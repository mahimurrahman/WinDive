use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use hound::{SampleFormat as WavSampleFormat, WavSpec, WavWriter};

const TARGET_SAMPLE_RATE: u32 = 16_000;

pub struct MicRecorder {
    samples: Arc<Mutex<Vec<f32>>>,
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<()>>>,
    source_sample_rate: u32,
}

impl MicRecorder {
    /// Lists available audio input device names (useful for `windive doctor`).
    pub fn list_input_devices() -> Vec<String> {
        let host = cpal::default_host();
        let Ok(devices) = host.input_devices() else {
            return Vec::new();
        };
        devices
            .filter_map(|d| d.name().ok())
            .collect()
    }

    /// Starts recording from the default WASAPI input device in a background thread.
    pub fn start() -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .context("No default audio input device found")?;
        let supported_config = device
            .default_input_config()
            .context("Failed to get default input audio config")?;

        let sample_format = supported_config.sample_format();
        let config: StreamConfig = supported_config.into();
        let channels = config.channels as usize;
        let source_sample_rate = config.sample_rate.0;

        let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
        let stop_flag = Arc::new(AtomicBool::new(false));

        let samples_clone = Arc::clone(&samples);
        let stop_clone = Arc::clone(&stop_flag);

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();

        let handle = std::thread::spawn(move || -> Result<()> {
            let err_fn = |err| {
                tracing::error!("Audio input stream error: {err}");
            };

            let stream = match sample_format {
                SampleFormat::F32 => device.build_input_stream(
                    &config,
                    move |data: &[f32], _| {
                        push_downmixed_f32(data, channels, &samples_clone);
                    },
                    err_fn,
                    None,
                ),
                SampleFormat::I16 => device.build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        let converted: Vec<f32> =
                            data.iter().map(|&s| s as f32 / i16::MAX as f32).collect();
                        push_downmixed_f32(&converted, channels, &samples_clone);
                    },
                    err_fn,
                    None,
                ),
                SampleFormat::U16 => device.build_input_stream(
                    &config,
                    move |data: &[u16], _| {
                        let converted: Vec<f32> = data
                            .iter()
                            .map(|&s| (s as f32 - 32768.0) / 32768.0)
                            .collect();
                        push_downmixed_f32(&converted, channels, &samples_clone);
                    },
                    err_fn,
                    None,
                ),
                other => {
                    let msg = format!("Unsupported audio sample format: {other:?}");
                    let _ = ready_tx.send(Err(anyhow::anyhow!(msg.clone())));
                    bail!(msg);
                }
            };

            let stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    let err = anyhow::anyhow!("Failed to build input stream: {e}");
                    let _ = ready_tx.send(Err(err));
                    return Ok(());
                }
            };

            if let Err(e) = stream.play() {
                let err = anyhow::anyhow!("Failed to start input stream: {e}");
                let _ = ready_tx.send(Err(err));
                return Ok(());
            }

            let _ = ready_tx.send(Ok(()));

            while !stop_clone.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
            }
            drop(stream);
            Ok(())
        });

        ready_rx
            .recv()
            .context("Audio thread exited unexpectedly")??;

        Ok(Self {
            samples,
            stop_flag,
            handle: Some(handle),
            source_sample_rate,
        })
    }

    /// Stops recording, resamples mono audio linearly to 16 kHz, and encodes 16-bit PCM WAV bytes.
    pub fn stop_and_encode_wav(&mut self) -> Result<Vec<u8>> {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            match handle.join() {
                Ok(res) => res?,
                Err(_) => bail!("Audio recording thread panicked"),
            }
        }

        let raw_samples = {
            let guard = self
                .samples
                .lock()
                .map_err(|_| anyhow::anyhow!("Audio sample buffer mutex poisoned"))?;
            guard.clone()
        };

        let resampled = resample_linear(&raw_samples, self.source_sample_rate, TARGET_SAMPLE_RATE);
        encode_pcm16_wav(&resampled, TARGET_SAMPLE_RATE)
    }
}

impl Drop for MicRecorder {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn push_downmixed_f32(data: &[f32], channels: usize, target: &Arc<Mutex<Vec<f32>>>) {
    if channels == 0 {
        return;
    }
    let Ok(mut buf) = target.lock() else {
        return;
    };
    if channels == 1 {
        buf.extend_from_slice(data);
    } else {
        for frame in data.chunks(channels) {
            let sum: f32 = frame.iter().copied().sum();
            buf.push(sum / frame.len() as f32);
        }
    }
}

pub(crate) fn resample_linear(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }

    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64) / ratio).floor().max(1.0) as usize;
    let mut output = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = input[idx.min(input.len() - 1)];
        let s1 = input[(idx + 1).min(input.len() - 1)];
        output.push(s0 + (s1 - s0) * frac);
    }
    output
}

pub(crate) fn encode_pcm16_wav(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>> {
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: WavSampleFormat::Int,
    };

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer =
            WavWriter::new(&mut cursor, spec).context("Failed to create WavWriter")?;
        for &sample in samples {
            let clamped = sample.clamp(-1.0, 1.0);
            let pcm = (clamped * i16::MAX as f32) as i16;
            writer
                .write_sample(pcm)
                .context("Failed to write WAV sample")?;
        }
        writer.finalize().context("Failed to finalize WAV")?;
    }

    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_linear_48k_to_16k_reduces_by_third() {
        let input: Vec<f32> = (0..480).map(|i| (i as f32) / 480.0).collect();
        let out = resample_linear(&input, 48_000, 16_000);
        assert_eq!(out.len(), 160);
        assert!((out[0] - 0.0).abs() < 1e-5);
    }

    #[test]
    fn encode_pcm16_wav_produces_valid_riff_header() {
        let samples = vec![0.0, 0.5, -0.5, 1.0, -1.0];
        let wav = encode_pcm16_wav(&samples, 16_000).unwrap();
        assert!(wav.starts_with(b"RIFF"));
        assert_eq!(&wav[8..12], b"WAVE");
    }
}
