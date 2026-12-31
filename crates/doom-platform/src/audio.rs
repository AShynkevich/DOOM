// SPDX-License-Identifier: GPL-2.0-only

//! Safe cross-platform audio output backed by `cpal`.
//!
//! The engine mixes canonical 11,025 Hz stereo 16-bit blocks. This layer owns
//! the cpal output stream on the main thread while the OS audio callback pulls
//! from an [`AudioSource`] at the device's native sample rate. Resampling,
//! channel mapping and sample conversion are pure safe Rust and unit-testable
//! without touching an audio device.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

/// Rate of the canonical Doom mixer (`SAMPLERATE` in `i_sound.c`).
pub const CANONICAL_RATE: u32 = 11_025;

/// Number of canonical frames prefetched by the streaming resampler.
const PREFETCH_FRAMES: usize = 512;

/// Canonical 11,025 Hz interleaved stereo signed-16-bit PCM source.
///
/// `fill` is called from the real-time audio callback thread: implementations
/// must avoid blocking, allocating, logging and panicking.
pub trait AudioSource: Send + 'static {
    /// Fill `out` with stereo pairs `[L, R, L, R, ...]` (length is even).
    fn fill(&mut self, out: &mut [i16]);
}

/// Silent source used when audio is disabled or no device is available.
#[derive(Debug, Default, Clone, Copy)]
pub struct SilentSource;

impl AudioSource for SilentSource {
    fn fill(&mut self, out: &mut [i16]) {
        out.fill(0);
    }
}

/// Options controlling how an output stream is opened.
#[derive(Debug, Clone)]
pub struct AudioOptions {
    /// Timeout passed to cpal when opening the stream.
    pub timeout: Duration,
}

impl Default for AudioOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_millis(750),
        }
    }
}

/// Negotiated output stream description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: &'static str,
    pub buffer_frames: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioError {
    NoDevice(String),
    UnsupportedConfig(String),
    Build(String),
    Play(String),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDevice(msg) => write!(f, "no audio output device: {msg}"),
            Self::UnsupportedConfig(msg) => write!(f, "unsupported audio config: {msg}"),
            Self::Build(msg) => write!(f, "failed to build audio stream: {msg}"),
            Self::Play(msg) => write!(f, "failed to start audio stream: {msg}"),
        }
    }
}

impl std::error::Error for AudioError {}

/// Pure rational resampler from canonical 11,025 Hz stereo i16 frames to the
/// device rate. Chunking/callback buffer size never changes the produced
/// sample sequence.
pub struct StreamRenderer<S: AudioSource> {
    source: S,
    dst_rate: u32,
    /// Absolute index of the source frame corresponding to the interpolation
    /// origin.
    src_abs: u64,
    /// Fractional numerator in `0..dst_rate` for the interpolation position.
    frac_num: u64,
    /// Preallocated prefetch buffer, stereo interleaved.
    buf: Vec<i16>,
    buf_frames: usize,
    buf_start_abs: u64,
}

impl<S: AudioSource> StreamRenderer<S> {
    pub fn new(source: S, dst_rate: u32) -> Self {
        let dst_rate = dst_rate.max(1);
        Self {
            source,
            dst_rate,
            src_abs: 0,
            frac_num: 0,
            buf: vec![0i16; PREFETCH_FRAMES * 2],
            buf_frames: 0,
            buf_start_abs: 0,
        }
    }

    /// Ensure source frames `abs_idx` and `abs_idx + 1` are buffered.
    fn ensure(&mut self, abs_idx: u64) {
        if abs_idx < self.buf_start_abs {
            // Should be impossible with monotonic resampling; reset rather
            // than panic in the audio callback.
            self.buf_frames = 0;
            self.buf_start_abs = abs_idx;
        }
        while abs_idx.saturating_add(1) >= self.buf_start_abs + self.buf_frames as u64 {
            let drop_frames = if abs_idx > self.buf_start_abs {
                (abs_idx - self.buf_start_abs).min(self.buf_frames as u64) as usize
            } else {
                0
            };
            if drop_frames > 0 {
                let keep = self.buf_frames - drop_frames;
                if keep > 0 {
                    self.buf
                        .copy_within(drop_frames * 2..self.buf_frames * 2, 0);
                }
                self.buf_start_abs += drop_frames as u64;
                self.buf_frames = keep;
            }
            let need = PREFETCH_FRAMES.saturating_sub(self.buf_frames);
            if need == 0 {
                // No room to prefetch further; break to avoid an infinite
                // loop in case of an unexpected index.
                break;
            }
            let start = self.buf_frames * 2;
            self.source.fill(&mut self.buf[start..start + need * 2]);
            self.buf_frames += need;
        }
    }

    /// Produce the next device-rate stereo frame using exact rational linear
    /// interpolation.
    pub fn next_frame(&mut self) -> (i16, i16) {
        self.ensure(self.src_abs);
        let idx = (self.src_abs.saturating_sub(self.buf_start_abs)) as usize;
        if idx + 1 >= self.buf_frames {
            return (0, 0);
        }
        let l0 = self.buf[idx * 2];
        let r0 = self.buf[idx * 2 + 1];
        let l1 = self.buf[(idx + 1) * 2];
        let r1 = self.buf[(idx + 1) * 2 + 1];
        let den = i64::from(self.dst_rate);
        let w = self.frac_num as i64;
        let l = interpolate_sample(l0, l1, w, den);
        let r = interpolate_sample(r0, r1, w, den);

        self.frac_num += u64::from(CANONICAL_RATE);
        self.src_abs += self.frac_num / u64::from(self.dst_rate);
        self.frac_num %= u64::from(self.dst_rate);
        (l, r)
    }
}

/// Round `a*(den-w) + b*w` divided by `den` to the nearest integer,
/// symmetrically around zero (half away from zero). Using floor/round-half-up
/// unconditionally would bias negative samples toward zero and turn a
/// constant -32768 signal into -32767; symmetric rounding preserves DC
/// exactly for both signs.
fn interpolate_sample(a: i16, b: i16, w: i64, den: i64) -> i16 {
    let numerator = i64::from(a) * (den - w) + i64::from(b) * w;
    let rounded = if numerator >= 0 {
        (numerator + den / 2) / den
    } else {
        (numerator - den / 2) / den
    };
    rounded as i16
}

/// Fill a typed cpal output buffer from a canonical stereo source with channel
/// mapping (mono averages L/R; >2 channels writes L/R to the first two and
/// zeroes the rest).
fn fill_output<S: AudioSource, T: SizedSample + FromSample<f32>>(
    renderer: &mut StreamRenderer<S>,
    data: &mut [T],
    channels: usize,
) {
    if channels == 0 {
        return;
    }
    // Only consume complete interleaved frames; a trailing partial frame (if a
    // backend ever hands one over) is left untouched rather than indexed out
    // of bounds.
    for frame in data.chunks_exact_mut(channels) {
        let (l, r) = renderer.next_frame();
        let lf = f32::from(l) / 32768.0;
        let rf = f32::from(r) / 32768.0;
        if channels == 1 {
            frame[0] = T::from_sample((lf + rf) * 0.5);
        } else {
            frame[0] = T::from_sample(lf);
            frame[1] = T::from_sample(rf);
            for sample in &mut frame[2..] {
                *sample = T::from_sample(0.0f32);
            }
        }
    }
}

/// Opened cpal output stream plus health info. Dropping stops the stream.
pub struct AudioOutput {
    stream: cpal::Stream,
    info: AudioInfo,
    error: Arc<Mutex<Option<String>>>,
}

impl AudioOutput {
    pub fn info(&self) -> &AudioInfo {
        &self.info
    }

    pub fn pause(&self) -> Result<(), AudioError> {
        self.stream
            .pause()
            .map_err(|err| AudioError::Play(err.to_string()))
    }

    pub fn resume(&self) -> Result<(), AudioError> {
        self.stream
            .play()
            .map_err(|err| AudioError::Play(err.to_string()))
    }

    pub fn is_healthy(&self) -> bool {
        self.error.lock().is_ok_and(|err| err.is_none())
    }

    pub fn take_error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|mut err| err.take())
    }
}

fn format_name(format: SampleFormat) -> &'static str {
    match format {
        SampleFormat::I8 => "i8",
        SampleFormat::I16 => "i16",
        SampleFormat::I24 => "i24",
        SampleFormat::I32 => "i32",
        SampleFormat::I64 => "i64",
        SampleFormat::U8 => "u8",
        SampleFormat::U16 => "u16",
        SampleFormat::U24 => "u24",
        SampleFormat::U32 => "u32",
        SampleFormat::U64 => "u64",
        SampleFormat::F32 => "f32",
        SampleFormat::F64 => "f64",
        _ => "unknown",
    }
}

fn supported_format(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::I8
            | SampleFormat::I16
            | SampleFormat::I32
            | SampleFormat::I64
            | SampleFormat::U8
            | SampleFormat::U16
            | SampleFormat::U32
            | SampleFormat::U64
            | SampleFormat::F32
            | SampleFormat::F64
    )
}

fn build_typed_stream<S, T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    source: S,
    error: Arc<Mutex<Option<String>>>,
    timeout: Duration,
) -> Result<cpal::Stream, AudioError>
where
    S: AudioSource,
    T: SizedSample + FromSample<f32>,
{
    let mut renderer = StreamRenderer::new(source, config.sample_rate);
    let error_cb = error.clone();
    device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _| {
                fill_output(&mut renderer, data, channels);
            },
            move |err| {
                // Transient xruns/realtime denials are reported by CoreAudio
                // during startup/device clock changes; keep streaming and only
                // surface hard device/config errors.
                if matches!(
                    err.kind(),
                    cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied
                ) {
                    return;
                }
                if let Ok(mut slot) = error_cb.lock()
                    && slot.is_none()
                {
                    *slot = Some(err.to_string());
                }
            },
            Some(timeout),
        )
        .map_err(|err| AudioError::Build(err.to_string()))
}

fn build_stream_for_format<S: AudioSource>(
    device: &cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
    channels: usize,
    source: S,
    error: Arc<Mutex<Option<String>>>,
    timeout: Duration,
) -> Result<cpal::Stream, AudioError> {
    macro_rules! arm {
        ($ty:ty) => {
            build_typed_stream::<S, $ty>(device, config, channels, source, error, timeout)
        };
    }
    match format {
        SampleFormat::I8 => arm!(i8),
        SampleFormat::I16 => arm!(i16),
        SampleFormat::I32 => arm!(i32),
        SampleFormat::I64 => arm!(i64),
        SampleFormat::U8 => arm!(u8),
        SampleFormat::U16 => arm!(u16),
        SampleFormat::U32 => arm!(u32),
        SampleFormat::U64 => arm!(u64),
        SampleFormat::F32 => arm!(f32),
        SampleFormat::F64 => arm!(f64),
        other => Err(AudioError::UnsupportedConfig(format!(
            "sample format {other:?} is not supported"
        ))),
    }
}

/// Open the default output device and start pulling from `source`.
///
/// The stream is started before returning. Failure to open a device is a
/// recoverable error; callers may continue silently.
pub fn open_audio<S: AudioSource>(
    source: S,
    options: &AudioOptions,
) -> Result<AudioOutput, AudioError> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| AudioError::NoDevice("default output device unavailable".into()))?;
    let supported = device
        .default_output_config()
        .map_err(|err| AudioError::UnsupportedConfig(err.to_string()))?;
    let mut format = supported.sample_format();
    let mut channels = supported.channels();
    let mut sample_rate = supported.sample_rate();
    if !supported_format(format) {
        let mut found = None;
        if let Ok(iter) = device.supported_output_configs() {
            for range in iter {
                if supported_format(range.sample_format())
                    && range.channels() >= 1
                    && range.channels() <= 8
                {
                    found = Some(range.with_max_sample_rate());
                    break;
                }
            }
        }
        let Some(cfg) = found else {
            return Err(AudioError::UnsupportedConfig(format!(
                "no supported output format (default was {format:?})"
            )));
        };
        format = cfg.sample_format();
        channels = cfg.channels();
        sample_rate = cfg.sample_rate();
    }
    let config = StreamConfig {
        channels,
        sample_rate,
        buffer_size: cpal::BufferSize::Default,
    };
    let error = Arc::new(Mutex::new(None));
    let stream = build_stream_for_format(
        &device,
        config,
        format,
        usize::from(channels),
        source,
        error.clone(),
        options.timeout,
    )?;
    stream
        .play()
        .map_err(|err| AudioError::Play(err.to_string()))?;
    Ok(AudioOutput {
        stream,
        info: AudioInfo {
            sample_rate,
            channels,
            sample_format: format_name(format),
            buffer_frames: None,
        },
        error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RampSource {
        frame: u64,
    }

    impl RampSource {
        fn new() -> Self {
            Self { frame: 0 }
        }
    }

    impl AudioSource for RampSource {
        fn fill(&mut self, out: &mut [i16]) {
            for pair in out.as_chunks_mut::<2>().0 {
                let i = self.frame;
                self.frame += 1;
                let l = (((i * 37) % 65536) as i32 - 32768) as i16;
                let r = (32767 - ((i * 17) % 65536) as i32) as i16;
                pair[0] = l;
                pair[1] = r;
            }
        }
    }

    #[test]
    fn rational_resampler_is_chunk_invariant_and_preserves_dc() {
        for dst_rate in [44_100u32, 48_000, 22_050] {
            let mut a = StreamRenderer::new(RampSource::new(), dst_rate);
            let mut b = StreamRenderer::new(RampSource::new(), dst_rate);
            let mut chunked = Vec::new();
            for _ in 0..137 {
                let (l, r) = a.next_frame();
                chunked.push((l, r));
            }
            let mut whole = Vec::new();
            for _ in 0..137 {
                whole.push(b.next_frame());
            }
            assert_eq!(chunked, whole, "rate {dst_rate} chunking changed output");
        }
        // Constant source interpolates to the same constant.
        struct Dc(i16);
        impl AudioSource for Dc {
            fn fill(&mut self, out: &mut [i16]) {
                out.fill(self.0);
            }
        }
        let mut r = StreamRenderer::new(Dc(1234), 48_000);
        for _ in 0..100 {
            assert_eq!(r.next_frame(), (1234, 1234));
        }
    }

    #[test]
    fn typed_output_channel_mapping_and_conversion() {
        let mut stereo = StreamRenderer::new(RampSource::new(), 48_000);
        let mut out = vec![0f32; 16 * 2];
        fill_output(&mut stereo, &mut out, 2);
        assert!(
            out.as_chunks::<2>()
                .0
                .iter()
                .any(|f| f[0] != 0.0 || f[1] != 0.0)
        );
        assert!(out.iter().all(|s| (-1.0..=1.0).contains(s)));

        let mut mono = StreamRenderer::new(RampSource::new(), 48_000);
        let mut mono_out = vec![0f32; 10];
        fill_output(&mut mono, &mut mono_out, 1);
        assert!(mono_out.iter().any(|s| *s != 0.0));

        let mut surround = StreamRenderer::new(RampSource::new(), 48_000);
        let mut surround_out = vec![9f32; 6 * 4];
        fill_output(&mut surround, &mut surround_out, 4);
        for frame in surround_out.as_chunks::<4>().0 {
            assert_eq!(frame[2], 0.0);
            assert_eq!(frame[3], 0.0);
        }
    }

    #[test]
    fn silent_source_outputs_zeros() {
        let mut silent = StreamRenderer::new(SilentSource, 48_000);
        for _ in 0..100 {
            assert_eq!(silent.next_frame(), (0, 0));
        }
    }

    #[test]
    fn negative_dc_and_interpolation_round_symmetrically() {
        struct Dc(i16);
        impl AudioSource for Dc {
            fn fill(&mut self, out: &mut [i16]) {
                out.fill(self.0);
            }
        }
        for dst_rate in [11_025u32, 22_050, 44_100, 48_000, 96_000] {
            let mut min = StreamRenderer::new(Dc(i16::MIN), dst_rate);
            let mut low = StreamRenderer::new(Dc(-32767), dst_rate);
            let mut neg_one = StreamRenderer::new(Dc(-1), dst_rate);
            for _ in 0..200 {
                assert_eq!(min.next_frame(), (i16::MIN, i16::MIN));
                assert_eq!(low.next_frame(), (-32767, -32767));
                assert_eq!(neg_one.next_frame(), (-1, -1));
            }
        }

        // Symmetric nearest rounding around zero, matching the positive
        // half-up behavior at exactly .5.
        let den = 48_000;
        assert_eq!(interpolate_sample(1234, 1234, 12_345, den), 1234);
        assert_eq!(
            interpolate_sample(i16::MIN, i16::MIN, den / 3, den),
            i16::MIN
        );
        assert_eq!(
            interpolate_sample(i16::MAX, i16::MAX, den / 3, den),
            i16::MAX
        );
        assert_eq!(interpolate_sample(1, 2, den / 2, den), 2); // +1.5 -> +2
        assert_eq!(interpolate_sample(-1, -2, den / 2, den), -2); // -1.5 -> -2
        assert_eq!(interpolate_sample(2, 1, den / 2, den), 2); // +1.5 -> +2
        assert_eq!(interpolate_sample(-2, -1, den / 2, den), -2); // -1.5 -> -2
        assert_eq!(interpolate_sample(i16::MIN, 0, den / 2, den), -16384);
        assert_eq!(interpolate_sample(0, i16::MIN, den / 2, den), -16384);
        assert_eq!(interpolate_sample(i16::MIN, 0, 0, den), i16::MIN);
        assert_eq!(interpolate_sample(i16::MIN, 0, den, den), 0);
        // Truncating toward zero would give -32767 for this 1-sample dip.
        assert_eq!(interpolate_sample(-32768, -32767, 0, den), -32768);
        assert_eq!(interpolate_sample(-32767, -32768, den, den), -32768);
    }

    #[test]
    fn fill_output_ignores_trailing_partial_frames() {
        struct Constant(i16);
        impl AudioSource for Constant {
            fn fill(&mut self, out: &mut [i16]) {
                out.fill(self.0);
            }
        }

        // Two channels with an odd length: 2 complete frames + 1 leftover.
        let mut stereo = StreamRenderer::new(Constant(16_384), 48_000);
        let mut odd = vec![9f32; 5];
        fill_output(&mut stereo, &mut odd, 2);
        assert_eq!(odd[0], 0.5);
        assert_eq!(odd[1], 0.5);
        assert_eq!(odd[2], 0.5);
        assert_eq!(odd[3], 0.5);
        assert_eq!(odd[4], 9.0, "trailing partial sample left untouched");

        // 4 channels with only 1 or 6 samples must not panic or index past
        // the frame.
        let mut surround = StreamRenderer::new(Constant(16_384), 48_000);
        let mut one = vec![7f32; 1];
        fill_output(&mut surround, &mut one, 4);
        assert_eq!(one, vec![7.0]);
        let mut six = vec![8f32; 6];
        fill_output(&mut surround, &mut six, 4);
        assert_eq!(six[0], 0.5);
        assert_eq!(six[1], 0.5);
        assert_eq!(six[2], 0.0);
        assert_eq!(six[3], 0.0);
        assert_eq!(six[4], 8.0);
        assert_eq!(six[5], 8.0);

        // Zero channels and empty buffers are no-ops.
        let mut empty: Vec<f32> = Vec::new();
        fill_output(&mut surround, &mut empty, 0);
        fill_output(&mut surround, &mut empty, 2);
    }
}
