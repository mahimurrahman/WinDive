/// Events emitted by [`SpeechVAD`] as audio frames are processed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadEvent {
    SpeechStart,
    EndpointCandidate,
    EndpointRevoked,
    UtteranceCompleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VadState {
    Idle,
    Speaking,
    EndpointPending,
}

/// Energy-based Voice Activity Detector with 200 ms trailing-silence endpointing.
#[derive(Debug, Clone)]
pub struct SpeechVAD {
    sample_rate: u32,
    energy_threshold: f32,
    endpoint_silence_ms: u64,
    complete_silence_ms: u64,
    state: VadState,
    silence_samples: u64,
}

impl SpeechVAD {
    /// Default trailing silence before emitting [`VadEvent::EndpointCandidate`].
    pub const DEFAULT_ENDPOINT_SILENCE_MS: u64 = 200;
    /// Default trailing silence before finalizing [`VadEvent::UtteranceCompleted`].
    pub const DEFAULT_COMPLETE_SILENCE_MS: u64 = 600;
    /// Default RMS energy threshold for speech detection.
    pub const DEFAULT_ENERGY_THRESHOLD: f32 = 0.015;

    /// Create a VAD instance using standard defaults for `sample_rate` Hz mono PCM.
    pub fn new(sample_rate: u32) -> Self {
        Self::with_config(
            sample_rate,
            Self::DEFAULT_ENERGY_THRESHOLD,
            Self::DEFAULT_ENDPOINT_SILENCE_MS,
            Self::DEFAULT_COMPLETE_SILENCE_MS,
        )
    }

    /// Create a VAD instance with explicit thresholds and silence durations.
    pub fn with_config(
        sample_rate: u32,
        energy_threshold: f32,
        endpoint_silence_ms: u64,
        complete_silence_ms: u64,
    ) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            energy_threshold,
            endpoint_silence_ms,
            complete_silence_ms: complete_silence_ms.max(endpoint_silence_ms),
            state: VadState::Idle,
            silence_samples: 0,
        }
    }

    /// Reset the VAD state machine to idle.
    pub fn reset(&mut self) {
        self.state = VadState::Idle;
        self.silence_samples = 0;
    }

    /// Compute the root-mean-square energy of a PCM frame.
    pub fn rms(samples: &[f32]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
        (sum_sq / samples.len() as f32).sqrt()
    }

    /// Process a mono f32 audio frame and return an optional state transition event.
    pub fn process_frame(&mut self, samples: &[f32]) -> Option<VadEvent> {
        if samples.is_empty() {
            return None;
        }

        let is_speech = Self::rms(samples) >= self.energy_threshold;

        match self.state {
            VadState::Idle => {
                if is_speech {
                    self.state = VadState::Speaking;
                    self.silence_samples = 0;
                    Some(VadEvent::SpeechStart)
                } else {
                    None
                }
            }
            VadState::Speaking => {
                if is_speech {
                    self.silence_samples = 0;
                    None
                } else {
                    self.silence_samples += samples.len() as u64;
                    if self.silence_ms() >= self.endpoint_silence_ms {
                        self.state = VadState::EndpointPending;
                        Some(VadEvent::EndpointCandidate)
                    } else {
                        None
                    }
                }
            }
            VadState::EndpointPending => {
                if is_speech {
                    self.silence_samples = 0;
                    self.state = VadState::Speaking;
                    Some(VadEvent::EndpointRevoked)
                } else {
                    self.silence_samples += samples.len() as u64;
                    if self.silence_ms() >= self.complete_silence_ms {
                        self.reset();
                        Some(VadEvent::UtteranceCompleted)
                    } else {
                        None
                    }
                }
            }
        }
    }

    fn silence_ms(&self) -> u64 {
        (self.silence_samples * 1000) / u64::from(self.sample_rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech_frame(len: usize) -> Vec<f32> {
        vec![0.1; len]
    }

    fn silence_frame(len: usize) -> Vec<f32> {
        vec![0.0; len]
    }

    #[test]
    fn emits_start_endpoint_candidate_and_completed() {
        // 16 kHz -> 1600 samples = 100 ms per frame
        let mut vad = SpeechVAD::new(16_000);
        let frame_100ms = 1600;

        assert_eq!(vad.process_frame(&silence_frame(frame_100ms)), None);
        assert_eq!(
            vad.process_frame(&speech_frame(frame_100ms)),
            Some(VadEvent::SpeechStart)
        );
        assert_eq!(vad.process_frame(&speech_frame(frame_100ms)), None);

        // 100 ms silence -> not yet 200 ms
        assert_eq!(vad.process_frame(&silence_frame(frame_100ms)), None);
        // 200 ms silence -> EndpointCandidate
        assert_eq!(
            vad.process_frame(&silence_frame(frame_100ms)),
            Some(VadEvent::EndpointCandidate)
        );

        // Continue silence to 600 ms -> UtteranceCompleted
        assert_eq!(vad.process_frame(&silence_frame(frame_100ms)), None);
        assert_eq!(vad.process_frame(&silence_frame(frame_100ms)), None);
        assert_eq!(vad.process_frame(&silence_frame(frame_100ms)), None);
        assert_eq!(
            vad.process_frame(&silence_frame(frame_100ms)),
            Some(VadEvent::UtteranceCompleted)
        );
    }

    #[test]
    fn revokes_endpoint_when_speech_resumes() {
        let mut vad = SpeechVAD::new(16_000);
        let frame_200ms = 3200;

        assert_eq!(
            vad.process_frame(&speech_frame(frame_200ms)),
            Some(VadEvent::SpeechStart)
        );
        assert_eq!(
            vad.process_frame(&silence_frame(frame_200ms)),
            Some(VadEvent::EndpointCandidate)
        );
        assert_eq!(
            vad.process_frame(&speech_frame(frame_200ms)),
            Some(VadEvent::EndpointRevoked)
        );
    }
}
