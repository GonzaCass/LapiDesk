use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use lapidesk_protocol::SessionMessage;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

// --- Pure-Rust IMA-ADPCM Codec (4:1 compression, ultra-low latency, zero external DLLs) ---

const INDEX_TABLE: [i8; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

pub fn encode_adpcm(samples: &[i16]) -> (i16, u8, Vec<u8>) {
    if samples.is_empty() {
        return (0, 0, Vec::new());
    }
    let init_pred = samples[0];
    let mut predictor = init_pred as i32;
    let mut index: i32 = 0;
    let mut out = Vec::with_capacity((samples.len() + 1) / 2);
    let mut byte_acc = 0u8;
    let mut high_nibble = false;

    for &sample in &samples[1..] {
        let mut step = STEP_TABLE[index as usize];
        let mut diff = sample as i32 - predictor;
        let mut nibble: u8 = 0;
        if diff < 0 {
            nibble = 8;
            diff = -diff;
        }
        let mut vpdiff = step >> 3;
        if diff >= step {
            nibble |= 4;
            diff -= step;
            vpdiff += step;
        }
        step >>= 1;
        if diff >= step {
            nibble |= 2;
            diff -= step;
            vpdiff += step;
        }
        step >>= 1;
        if diff >= step {
            nibble |= 1;
            vpdiff += step;
        }

        if (nibble & 8) != 0 {
            predictor -= vpdiff;
        } else {
            predictor += vpdiff;
        }
        predictor = predictor.clamp(-32768, 32767);
        index = (index + INDEX_TABLE[nibble as usize] as i32).clamp(0, 88);

        if !high_nibble {
            byte_acc = nibble & 0x0F;
            high_nibble = true;
        } else {
            byte_acc |= (nibble & 0x0F) << 4;
            out.push(byte_acc);
            high_nibble = false;
        }
    }
    if high_nibble {
        out.push(byte_acc);
    }

    (init_pred, 0, out)
}

pub fn decode_adpcm(
    init_pred: i16,
    init_index: u8,
    sample_count: usize,
    data: &[u8],
) -> Vec<i16> {
    if sample_count == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(sample_count);
    out.push(init_pred);
    let mut predictor = init_pred as i32;
    let mut index = (init_index as i32).clamp(0, 88);

    for &b in data {
        for shift in [0u8, 4u8] {
            if out.len() >= sample_count {
                break;
            }
            let nibble = (b >> shift) & 0x0F;
            let step = STEP_TABLE[index as usize];
            let mut vpdiff = step >> 3;
            if (nibble & 4) != 0 {
                vpdiff += step;
            }
            if (nibble & 2) != 0 {
                vpdiff += step >> 1;
            }
            if (nibble & 1) != 0 {
                vpdiff += step >> 2;
            }
            if (nibble & 8) != 0 {
                predictor -= vpdiff;
            } else {
                predictor += vpdiff;
            }
            predictor = predictor.clamp(-32768, 32767);
            index = (index + INDEX_TABLE[nibble as usize] as i32).clamp(0, 88);
            out.push(predictor as i16);
        }
    }
    out
}

fn resample_mono(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64) / ratio).round() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let a = input[idx.min(input.len() - 1)];
        let b = input[(idx + 1).min(input.len() - 1)];
        out.push(a + (b - a) * frac);
    }
    out
}

/// Holds a background audio capture thread (`Send + Sync`); stops cleanly when dropped.
pub struct AudioCaptureHandle {
    stop: Arc<AtomicBool>,
}

impl Drop for AudioCaptureHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Starts capturing Windows system audio (WASAPI Loopback) or microphone input on a dedicated
/// thread and sends compressed IMA-ADPCM frames into `out_tx`.
pub fn start_capture(
    is_system_loopback: bool,
    enabled: Arc<AtomicBool>,
    out_tx: mpsc::Sender<SessionMessage>,
) -> Option<AudioCaptureHandle> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);

    std::thread::spawn(move || {
        if let Some(_stream) = build_capture_stream(is_system_loopback, enabled, out_tx) {
            while !stop_c.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    });

    Some(AudioCaptureHandle { stop })
}

fn build_capture_stream(
    is_system_loopback: bool,
    enabled: Arc<AtomicBool>,
    out_tx: mpsc::Sender<SessionMessage>,
) -> Option<Stream> {
    let host = cpal::default_host();
    let device = if is_system_loopback {
        // On Windows WASAPI, opening an input stream on an output device captures loopback audio!
        host.default_output_device()?
    } else {
        host.default_input_device()?
    };

    let config = if is_system_loopback {
        device.default_output_config().ok()?
    } else {
        device.default_input_config().ok()?
    };

    let src_rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    let target_rate: u32 = if is_system_loopback { 24_000 } else { 16_000 };
    let chunk_samples = (target_rate as usize) / 25; // 40ms packets

    let pending = Arc::new(Mutex::new(Vec::<f32>::with_capacity(chunk_samples * 2)));
    let pending_c = Arc::clone(&pending);

    let process_mono = move |mono: Vec<f32>| {
        if !enabled.load(Ordering::Relaxed) {
            if let Ok(mut buf) = pending_c.lock() {
                buf.clear();
            }
            return;
        }
        let resampled = resample_mono(&mono, src_rate, target_rate);
        let mut buf = pending_c.lock().unwrap();
        buf.extend_from_slice(&resampled);

        while buf.len() >= chunk_samples {
            let chunk: Vec<f32> = buf.drain(..chunk_samples).collect();
            // Skip near-silent chunks to save bandwidth
            let peak = chunk.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
            if peak < 0.002 {
                continue;
            }
            let pcm: Vec<i16> = chunk
                .iter()
                .map(|&s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
                .collect();
            let sample_count = pcm.len() as u32;
            let (predictor, step_index, adpcm_data) = encode_adpcm(&pcm);
            let _ = out_tx.try_send(SessionMessage::AudioFrame {
                is_system: is_system_loopback,
                sample_rate: target_rate,
                predictor,
                step_index,
                sample_count,
                adpcm_data,
            });
        }
    };

    let stream_cfg: StreamConfig = config.clone().into();
    let err_fn = |err| {
        tracing::debug!("Audio capture stream error: {}", err);
    };

    let stream = match config.sample_format() {
        SampleFormat::F32 => {
            let cb = process_mono;
            device
                .build_input_stream(
                    &stream_cfg,
                    move |data: &[f32], _| {
                        let mono = downmix_f32(data, channels);
                        cb(mono);
                    },
                    err_fn,
                    None,
                )
                .ok()?
        }
        SampleFormat::I16 => {
            let cb = process_mono;
            device
                .build_input_stream(
                    &stream_cfg,
                    move |data: &[i16], _| {
                        let f32s: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                        let mono = downmix_f32(&f32s, channels);
                        cb(mono);
                    },
                    err_fn,
                    None,
                )
                .ok()?
        }
        SampleFormat::U16 => {
            let cb = process_mono;
            device
                .build_input_stream(
                    &stream_cfg,
                    move |data: &[u16], _| {
                        let f32s: Vec<f32> = data
                            .iter()
                            .map(|&s| (s as f32 / 32768.0) - 1.0)
                            .collect();
                        let mono = downmix_f32(&f32s, channels);
                        cb(mono);
                    },
                    err_fn,
                    None,
                )
                .ok()?
        }
        _ => return None,
    };

    stream.play().ok()?;
    Some(stream)
}

fn downmix_f32(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    let frames = interleaved.len() / channels;
    let mut out = Vec::with_capacity(frames);
    let inv = 1.0 / channels as f32;
    for chunk in interleaved.chunks_exact(channels) {
        let sum: f32 = chunk.iter().sum();
        out.push(sum * inv);
    }
    out
}

/// Low-latency audio player (`Send + Sync`) that plays decoded remote system audio and voice mic.
pub struct AudioPlayer {
    stop: Arc<AtomicBool>,
    out_rate: Arc<std::sync::atomic::AtomicU32>,
    ring: Arc<Mutex<VecDeque<f32>>>,
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl AudioPlayer {
    pub fn new() -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let out_rate = Arc::new(std::sync::atomic::AtomicU32::new(48_000));
        let ring = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(48_000)));

        let stop_c = Arc::clone(&stop);
        let rate_c = Arc::clone(&out_rate);
        let ring_c = Arc::clone(&ring);

        std::thread::spawn(move || {
            let Some(host_dev) = cpal::default_host().default_output_device() else {
                return;
            };
            let Ok(config) = host_dev.default_output_config() else {
                return;
            };
            let sr = config.sample_rate().0;
            let channels = config.channels() as usize;
            rate_c.store(sr, Ordering::Relaxed);

            let stream_cfg: StreamConfig = config.clone().into();
            let err_fn = |err| {
                tracing::debug!("Audio playback error: {}", err);
            };

            let stream = match config.sample_format() {
                SampleFormat::F32 => host_dev
                    .build_output_stream(
                        &stream_cfg,
                        move |out: &mut [f32], _| {
                            let mut q = ring_c.lock().unwrap();
                            for frame in out.chunks_mut(channels) {
                                let s = q.pop_front().unwrap_or(0.0);
                                for ch in frame.iter_mut() {
                                    *ch = s;
                                }
                            }
                        },
                        err_fn,
                        None,
                    )
                    .ok(),
                SampleFormat::I16 => host_dev
                    .build_output_stream(
                        &stream_cfg,
                        move |out: &mut [i16], _| {
                            let mut q = ring_c.lock().unwrap();
                            for frame in out.chunks_mut(channels) {
                                let s = (q.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0)
                                    as i16;
                                for ch in frame.iter_mut() {
                                    *ch = s;
                                }
                            }
                        },
                        err_fn,
                        None,
                    )
                    .ok(),
                _ => None,
            };

            if let Some(s) = stream {
                if s.play().is_ok() {
                    while !stop_c.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
            }
        });

        Some(Self {
            stop,
            out_rate,
            ring,
        })
    }

    pub fn push_adpcm(
        &self,
        src_rate: u32,
        predictor: i16,
        step_index: u8,
        sample_count: u32,
        data: &[u8],
    ) {
        let pcm = decode_adpcm(predictor, step_index, sample_count as usize, data);
        let f32s: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
        let target_rate = self.out_rate.load(Ordering::Relaxed);
        let resampled = resample_mono(&f32s, src_rate, target_rate);

        let mut q = self.ring.lock().unwrap();
        let max_buffered = (target_rate as usize) / 4; // cap at 250ms to prevent lag buildup
        if q.len() > max_buffered {
            let excess = q.len() - max_buffered / 2;
            q.drain(..excess);
        }
        q.extend(resampled);
    }
}
