//! Playback clock, transport state, and J/K/L shuttle.
//!
//! The audio sample clock is the master clock: playback position is advanced by
//! the number of 48 kHz audio samples that elapsed, then converted to exact
//! integer ticks. Wall-clock delta is used only at this UI boundary.

use chamfer_time::{Tick, TICKS_PER_SECOND};
use serde::{Deserialize, Serialize};

/// Audio mix sample rate the clock is slaved to (plan §9).
pub const CLOCK_SAMPLE_RATE: i64 = 48_000;
/// Maximum shuttle speed in either direction.
pub const MAX_SHUTTLE: i32 = 4;

/// Transport / playback state owned by the UI.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlaybackClock {
    /// Current playhead in exact ticks.
    pub position: Tick,
    /// Playing when true.
    pub playing: bool,
    /// J/K/L shuttle rate: negative reverse, zero paused, positive forward.
    pub shuttle: i32,
    /// Fractional audio samples carried between wall-clock ticks.
    fractional_samples: f64,
    /// Total sequence duration (limits the playhead).
    pub duration: Tick,
    /// Optional loop range marked with I/O.
    pub loop_range: Option<(Tick, Tick)>,
    /// Loop playback toggle.
    pub loop_enabled: bool,
    /// Audio clock position sampled at the last tick, in samples.
    pub audio_samples: i64,
}

impl Default for PlaybackClock {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackClock {
    #[must_use]
    pub fn new() -> Self {
        Self {
            position: Tick::ZERO,
            playing: false,
            shuttle: 0,
            fractional_samples: 0.0,
            duration: Tick::ZERO,
            loop_range: None,
            loop_enabled: false,
            audio_samples: 0,
        }
    }

    /// Set the transport playhead, clamped to `[0, duration]`.
    pub fn seek(&mut self, tick: Tick) {
        self.position = clamp_tick(tick, self.duration);
        self.audio_samples = ticks_to_audio_samples(self.position);
    }

    /// Start normal (1x forward) playback.
    pub fn play(&mut self) {
        if self.duration <= Tick::ZERO {
            return;
        }
        self.playing = true;
        self.shuttle = 1;
    }

    /// Pause and reset shuttle speed.
    pub fn pause(&mut self) {
        self.playing = false;
        self.shuttle = 0;
    }

    /// Toggle play/pause (space bar).
    pub fn toggle(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    /// J key: shuttle backward (pauses, then -1..-4).
    pub fn shuttle_reverse(&mut self) {
        if self.playing && self.shuttle < 0 {
            self.shuttle = (self.shuttle - 1).max(-MAX_SHUTTLE);
        } else {
            self.shuttle = -1;
        }
        self.playing = self.duration > Tick::ZERO;
    }

    /// L key: shuttle forward (pauses, then +1..+4).
    pub fn shuttle_forward(&mut self) {
        if self.playing && self.shuttle > 0 {
            self.shuttle = (self.shuttle + 1).min(MAX_SHUTTLE);
        } else {
            self.shuttle = 1;
        }
        self.playing = self.duration > Tick::ZERO;
    }

    /// K key: pause.
    pub fn shuttle_pause(&mut self) {
        self.pause();
    }

    /// Advance the audio clock by a wall-clock delta in seconds.
    ///
    /// Returns the new playhead. Video frames read this clock; the clock never
    /// reads wall time by itself.
    pub fn advance(&mut self, delta_seconds: f64) -> Tick {
        if !self.playing || self.shuttle == 0 || delta_seconds <= 0.0 || self.duration <= Tick::ZERO
        {
            return self.position;
        }
        let speed = f64::from(self.shuttle);
        self.fractional_samples += delta_seconds * CLOCK_SAMPLE_RATE as f64 * speed.abs();
        let whole = self.fractional_samples.trunc();
        self.fractional_samples -= whole;
        self.audio_samples = self.audio_samples.saturating_add(whole as i64);
        let _ = audio_samples_to_ticks(self.audio_samples);
        let delta = ticks_from_samples(whole as i64);
        if speed < 0.0 {
            let next = self.position.saturating_sub(delta);
            self.position = if let Some((start, end)) = self.wrap_range() {
                if next < start && self.position >= start {
                    let undershoot = start.get().saturating_sub(next.get());
                    offset_from(end, undershoot, start)
                } else if next < Tick::ZERO {
                    self.pause();
                    Tick::ZERO
                } else {
                    next
                }
            } else if next < Tick::ZERO {
                self.pause();
                Tick::ZERO
            } else {
                next
            };
        } else {
            let next = self.position.saturating_add(delta);
            self.position = if let Some((start, end)) = self.wrap_range() {
                if next >= end {
                    let overshoot = next.get().saturating_sub(end.get());
                    let range = end.get().saturating_sub(start.get()).max(1);
                    start.saturating_add(Tick(overshoot % range))
                } else {
                    next
                }
            } else if next >= self.duration {
                self.pause();
                self.duration
            } else {
                next
            };
        }
        self.audio_samples = ticks_to_audio_samples(self.position);
        self.position
    }

    fn wrap_range(&self) -> Option<(Tick, Tick)> {
        if !self.loop_enabled {
            return None;
        }
        self.loop_range
            .filter(|(start, end)| end > start && *start >= Tick::ZERO && *end <= self.duration)
    }

    /// Mark an in/out loop range.
    pub fn set_loop_range(&mut self, start: Tick, end: Tick) {
        if end > start {
            self.loop_range = Some((start.min(self.duration), end.min(self.duration)));
            self.loop_enabled = true;
        }
    }

    /// Move by whole frames (positive forward, negative backward).
    pub fn step_frames(&mut self, frames: i64, frame_ticks: Tick) {
        let delta = Tick(frame_ticks.get().saturating_mul(frames));
        self.seek(self.position.saturating_add(delta));
    }
}

fn ticks_from_samples(samples: i64) -> Tick {
    let ticks =
        (i128::from(samples) * i128::from(TICKS_PER_SECOND)) / i128::from(CLOCK_SAMPLE_RATE);
    Tick(i64::try_from(ticks).unwrap_or(i64::MAX))
}

fn ticks_to_audio_samples(tick: Tick) -> i64 {
    let samples =
        (i128::from(tick.get()) * i128::from(CLOCK_SAMPLE_RATE)) / i128::from(TICKS_PER_SECOND);
    i64::try_from(samples).unwrap_or(i64::MAX)
}

fn audio_samples_to_ticks(samples: i64) -> Tick {
    ticks_from_samples(samples)
}

fn offset_from(end: Tick, overshoot: i64, start: Tick) -> Tick {
    let range = end.get().saturating_sub(start.get()).max(1);
    let wrapped = overshoot % range;
    start.saturating_add(Tick(wrapped))
}

fn clamp_tick(tick: Tick, duration: Tick) -> Tick {
    if tick < Tick::ZERO {
        Tick::ZERO
    } else if duration > Tick::ZERO && tick > duration {
        duration
    } else {
        tick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_clock_advances_exactly_and_pauses() {
        let mut clock = PlaybackClock::new();
        clock.duration = Tick::from_seconds(10).unwrap();
        clock.play();
        let after_one = clock.advance(1.0);
        assert_eq!(after_one, Tick::from_seconds(1).unwrap());
        assert_eq!(clock.audio_samples, 48_000);
        clock.pause();
        assert_eq!(clock.advance(1.0), Tick::from_seconds(1).unwrap());
    }

    #[test]
    fn jkl_shuttle_clamps_and_reverses() {
        let mut clock = PlaybackClock::new();
        clock.duration = Tick::from_seconds(10).unwrap();
        clock.seek(Tick::from_seconds(5).unwrap());
        clock.shuttle_forward();
        assert_eq!(clock.shuttle, 1);
        for _ in 0..10 {
            clock.shuttle_forward();
        }
        assert_eq!(clock.shuttle, MAX_SHUTTLE);
        clock.shuttle_reverse();
        assert_eq!(clock.shuttle, -1);
        clock.shuttle_reverse();
        assert_eq!(clock.shuttle, -2);
        clock.shuttle_pause();
        assert_eq!(clock.shuttle, 0);
        assert!(!clock.playing);
    }

    #[test]
    fn loop_range_wraps_and_negative_clamps() {
        let mut clock = PlaybackClock::new();
        clock.duration = Tick::from_seconds(4).unwrap();
        clock.set_loop_range(
            Tick::from_seconds(1).unwrap(),
            Tick::from_seconds(2).unwrap(),
        );
        clock.seek(Tick::from_seconds(1).unwrap());
        clock.play();
        let at = clock.advance(1.5);
        assert!(at >= Tick::from_seconds(1).unwrap() && at < Tick::from_seconds(2).unwrap());
        clock.seek(Tick::from_seconds(0).unwrap());
        clock.shuttle_reverse();
        assert_eq!(clock.advance(1.0), Tick::ZERO);
        clock.play();
        clock.seek(Tick::from_seconds(10).unwrap());
        assert_eq!(clock.position, Tick::from_seconds(4).unwrap());
    }

    #[test]
    fn steps_frames_with_exact_ticks() {
        let mut clock = PlaybackClock::new();
        clock.duration = Tick::from_seconds(10).unwrap();
        let frame = chamfer_time::FrameRate::FPS_30.frame_to_ticks(1).unwrap();
        clock.step_frames(1, frame);
        clock.step_frames(9, frame);
        let ten_frames = Tick(frame.get() * 10);
        assert_eq!(clock.position, ten_frames);
        clock.step_frames(-1, frame);
        assert_eq!(clock.position, Tick(frame.get() * 9));
        clock.step_frames(100_000, frame);
        assert_eq!(clock.position, Tick::from_seconds(10).unwrap());
    }
}
