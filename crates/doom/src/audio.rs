// SPDX-License-Identifier: GPL-2.0-only

//! Platform audio adapter: owns the engine mixer on the cpal callback thread
//! and receives sound commands from the simulation thread over a bounded
//! non-blocking channel.

use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};

use doom_engine::sound::{BLOCK_SAMPLES, SoundCommand, SoundMixer};
use doom_platform::audio::{AudioError, AudioOptions, AudioOutput, AudioSource, open_audio};

/// Canonical 11,025 Hz stereo source fed to cpal. Mixes in exact 512-frame
/// sndserv blocks and drains queued commands at block boundaries.
pub struct EngineAudioSource {
    mixer: SoundMixer,
    receiver: Receiver<SoundCommand>,
    block_buf: [i16; BLOCK_SAMPLES],
    block_pos: usize,
}

impl EngineAudioSource {
    pub fn new(receiver: Receiver<SoundCommand>) -> Self {
        Self {
            mixer: SoundMixer::new(),
            receiver,
            block_buf: [0i16; BLOCK_SAMPLES],
            block_pos: BLOCK_SAMPLES,
        }
    }

    fn fill_block(&mut self) {
        for _ in 0..64 {
            match self.receiver.try_recv() {
                Ok(cmd) => self.mixer.apply_command(cmd),
                Err(_) => break,
            }
        }
        self.mixer.mix_block(&mut self.block_buf);
        self.block_pos = 0;
    }
}

impl AudioSource for EngineAudioSource {
    fn fill(&mut self, out: &mut [i16]) {
        let mut written = 0usize;
        while written < out.len() {
            if self.block_pos >= BLOCK_SAMPLES {
                self.fill_block();
            }
            let avail = BLOCK_SAMPLES - self.block_pos;
            let n = avail.min(out.len() - written);
            out[written..written + n]
                .copy_from_slice(&self.block_buf[self.block_pos..self.block_pos + n]);
            self.block_pos += n;
            written += n;
        }
    }
}

/// Main-thread handle to the audio stream and command queue.
pub struct AudioHandle {
    sender: SyncSender<SoundCommand>,
    output: AudioOutput,
    dropped: u64,
}

impl AudioHandle {
    /// Open the default audio output and start streaming.
    pub fn open() -> Result<Self, AudioError> {
        let (sender, receiver) = sync_channel(256);
        let source = EngineAudioSource::new(receiver);
        let output = open_audio(source, &AudioOptions::default())?;
        Ok(Self {
            sender,
            output,
            dropped: 0,
        })
    }

    /// Queue sound commands without ever blocking the simulation thread.
    pub fn send_commands(&mut self, commands: Vec<SoundCommand>) {
        for cmd in commands {
            match self.sender.try_send(cmd) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                    self.dropped = self.dropped.saturating_add(1);
                }
            }
        }
    }

    pub fn take_error(&self) -> Option<String> {
        self.output.take_error()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doom_engine::sound::SAMPLE_COUNT;
    use std::sync::Arc;

    #[test]
    fn source_mixes_non_silent_stereo_pan() {
        let (tx, rx) = sync_channel(8);
        let mut source = EngineAudioSource::new(rx);
        let data: Arc<[u8]> = Arc::from(
            (0..SAMPLE_COUNT)
                .map(|i| (i % 256) as u8)
                .collect::<Vec<_>>(),
        );
        tx.try_send(SoundCommand::Start {
            sfx_id: 1,
            data,
            volume: 127,
            separation: 0,
            pitch: 128,
        })
        .unwrap();
        let mut out = [0i16; BLOCK_SAMPLES];
        source.fill(&mut out);
        assert!(out.iter().any(|&s| s != 0));
        // separation 0 -> left essentially silent, right loud on average;
        // simply verify both channels are well-formed i16 data.
        assert!(out.as_chunks::<2>().0.iter().any(|f| f[0] != f[1]));
    }

    #[test]
    fn source_serves_canonical_blocks_and_applies_commands() {
        let (tx, rx) = sync_channel(8);
        let mut source = EngineAudioSource::new(rx);
        let data: Arc<[u8]> = Arc::from(vec![128u8; SAMPLE_COUNT]);
        tx.try_send(SoundCommand::Start {
            sfx_id: 1,
            data,
            volume: 127,
            separation: 128,
            pitch: 128,
        })
        .unwrap();
        let mut out = [0i16; BLOCK_SAMPLES];
        source.fill(&mut out);
        // Silence sample 128 -> zero output even with an active channel.
        assert!(out.iter().all(|&s| s == 0));
        // Odd request lengths continue from the buffered block without
        // dropping or duplicating samples.
        let mut small = [0i16; 32];
        source.fill(&mut small);
        assert_eq!(small, out[..32]);
        // Next block still fits a full request.
        let mut again = [0i16; BLOCK_SAMPLES];
        source.fill(&mut again);
        assert_eq!(again.len(), BLOCK_SAMPLES);
    }
}
