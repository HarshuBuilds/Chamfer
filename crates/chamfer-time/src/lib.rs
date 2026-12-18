//! Exact integer time for Chamfer.
//!
//! Model time is an integer [`Tick`] at [`TICKS_PER_SECOND`] = 254,016,000,000
//! (ADR-007). Frame rates are rationals and audio rates are integers. All
//! conversions in this crate use integer arithmetic; floating point seconds are
//! confined to the explicit boundary helper [`FrameRate::as_f64`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Exact tick resolution: 254,016,000,000 ticks per second.
///
/// This base divides 23.976, 24, 25, 29.97, 30, 50, 59.94, 60 fps frame
/// durations and 44.1 kHz / 48 kHz audio sample durations exactly.
pub const TICKS_PER_SECOND: i64 = 254_016_000_000;

/// Exact ticks in one millisecond.
pub const TICKS_PER_MILLISECOND: i64 = TICKS_PER_SECOND / 1000;

/// Errors produced by time math.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TimeError {
    #[error("frame rate must have a positive numerator and denominator, got {num}/{den}")]
    InvalidFrameRate { num: u32, den: u32 },
    #[error("frame count {frame} at {num}/{den} fps does not land on an exact tick")]
    NonIntegralFrameDuration { num: u32, den: u32, frame: i64 },
    #[error("sample count {samples} at {sample_rate} Hz does not land on an exact tick")]
    NonIntegralSampleDuration { samples: i64, sample_rate: u32 },
    #[error("sample rate must be positive")]
    InvalidSampleRate,
    #[error("invalid time range: start {start} is after end {end}")]
    InvalidRange { start: i64, end: i64 },
    #[error("invalid timecode: {0}")]
    InvalidTimecode(String),
    #[error("drop-frame timecode is only defined for 29.97 and 59.94 fps, got {num}/{den}")]
    DropFrameUnsupported { num: u32, den: u32 },
    #[error("tick arithmetic overflow")]
    Overflow,
}

/// Integer model time in 1 / [`TICKS_PER_SECOND`] second units.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(transparent)]
pub struct Tick(pub i64);

impl Tick {
    pub const ZERO: Tick = Tick(0);

    #[must_use]
    pub const fn new(value: i64) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }

    pub fn from_seconds(seconds: i64) -> Result<Self, TimeError> {
        seconds
            .checked_mul(TICKS_PER_SECOND)
            .map(Self)
            .ok_or(TimeError::Overflow)
    }

    pub fn from_millis(millis: i64) -> Result<Self, TimeError> {
        millis
            .checked_mul(TICKS_PER_MILLISECOND)
            .map(Self)
            .ok_or(TimeError::Overflow)
    }

    #[must_use]
    pub fn checked_add(self, rhs: Tick) -> Option<Self> {
        self.0.checked_add(rhs.0).map(Self)
    }

    #[must_use]
    pub fn checked_sub(self, rhs: Tick) -> Option<Self> {
        self.0.checked_sub(rhs.0).map(Self)
    }

    #[must_use]
    pub fn saturating_add(self, rhs: Tick) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    #[must_use]
    pub fn saturating_sub(self, rhs: Tick) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }

    /// Seconds as `f64`. Boundary-only helper for APIs such as OTIO.
    #[must_use]
    pub fn as_seconds_f64(self) -> f64 {
        self.0 as f64 / TICKS_PER_SECOND as f64
    }
}

impl fmt::Display for Tick {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}t", self.0)
    }
}

impl std::ops::Add for Tick {
    type Output = Tick;

    fn add(self, rhs: Tick) -> Self::Output {
        Tick(self.0 + rhs.0)
    }
}

impl std::ops::Sub for Tick {
    type Output = Tick;

    fn sub(self, rhs: Tick) -> Self::Output {
        Tick(self.0 - rhs.0)
    }
}

impl std::ops::AddAssign for Tick {
    fn add_assign(&mut self, rhs: Tick) {
        self.0 += rhs.0;
    }
}

impl std::ops::SubAssign for Tick {
    fn sub_assign(&mut self, rhs: Tick) {
        self.0 -= rhs.0;
    }
}

/// Rational frame rate `num / den` in frames per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct FrameRate {
    pub num: u32,
    pub den: u32,
}

impl FrameRate {
    pub const FPS_23_976: FrameRate = FrameRate {
        num: 24_000,
        den: 1001,
    };
    pub const FPS_24: FrameRate = FrameRate { num: 24, den: 1 };
    pub const FPS_25: FrameRate = FrameRate { num: 25, den: 1 };
    pub const FPS_29_97: FrameRate = FrameRate {
        num: 30_000,
        den: 1001,
    };
    pub const FPS_30: FrameRate = FrameRate { num: 30, den: 1 };
    pub const FPS_50: FrameRate = FrameRate { num: 50, den: 1 };
    pub const FPS_59_94: FrameRate = FrameRate {
        num: 60_000,
        den: 1001,
    };
    pub const FPS_60: FrameRate = FrameRate { num: 60, den: 1 };

    pub fn new(num: u32, den: u32) -> Result<Self, TimeError> {
        if num == 0 || den == 0 {
            return Err(TimeError::InvalidFrameRate { num, den });
        }
        let g = gcd(num, den);
        Ok(Self {
            num: num / g,
            den: den / g,
        })
    }

    #[must_use]
    pub const fn as_pair(self) -> (u32, u32) {
        (self.num, self.den)
    }

    /// Nominal integer rate used for timecode counting (30 for 29.97, 60 for 59.94).
    #[must_use]
    pub fn nominal_fps(self) -> u32 {
        self.num.div_ceil(self.den)
    }

    /// Exact duration of `frames` frames in ticks.
    pub fn frame_to_ticks(self, frames: i64) -> Result<Tick, TimeError> {
        if self.num == 0 || self.den == 0 {
            return Err(TimeError::InvalidFrameRate {
                num: self.num,
                den: self.den,
            });
        }
        let numerator = i128::from(frames)
            .checked_mul(i128::from(TICKS_PER_SECOND))
            .and_then(|v| v.checked_mul(i128::from(self.den)))
            .ok_or(TimeError::Overflow)?;
        let divisor = i128::from(self.num);
        if numerator % divisor != 0 {
            return Err(TimeError::NonIntegralFrameDuration {
                num: self.num,
                den: self.den,
                frame: frames,
            });
        }
        let ticks = numerator / divisor;
        i64::try_from(ticks)
            .map(Tick)
            .map_err(|_| TimeError::Overflow)
    }

    /// Alias for [`FrameRate::frame_to_ticks`].
    pub fn frames_to_ticks(self, frames: i64) -> Result<Tick, TimeError> {
        self.frame_to_ticks(frames)
    }

    /// Number of whole frames elapsed at `tick` (floor, Euclidean).
    #[must_use]
    pub fn ticks_to_frame(self, tick: Tick) -> i64 {
        if self.num == 0 || self.den == 0 {
            return 0;
        }
        let numerator = i128::from(tick.0) * i128::from(self.num);
        let divisor = i128::from(TICKS_PER_SECOND) * i128::from(self.den);
        let frame = numerator.div_euclid(divisor);
        i64::try_from(frame).unwrap_or(if frame < 0 { i64::MIN } else { i64::MAX })
    }

    /// Nearest frame index to `tick`.
    #[must_use]
    pub fn ticks_to_frame_rounded(self, tick: Tick) -> i64 {
        self.ticks_to_frame(
            tick + Tick(TICKS_PER_SECOND * i64::from(self.den) / (2 * i64::from(self.num))),
        )
    }

    /// Number of frames needed to reach or pass `tick`.
    #[must_use]
    pub fn ticks_to_frame_ceil(self, tick: Tick) -> i64 {
        if self.num == 0 || self.den == 0 {
            return 0;
        }
        let numerator = i128::from(tick.0) * i128::from(self.num);
        let divisor = i128::from(TICKS_PER_SECOND) * i128::from(self.den);
        let frame = numerator.div_euclid(divisor);
        let rem = numerator.rem_euclid(divisor);
        let frame = if rem == 0 { frame } else { frame + 1 };
        i64::try_from(frame).unwrap_or(if frame < 0 { i64::MIN } else { i64::MAX })
    }

    /// Rational rate as `f64`. Boundary-only helper (for example, OTIO export).
    #[must_use]
    pub fn as_f64(self) -> f64 {
        f64::from(self.num) / f64::from(self.den)
    }
}

impl fmt::Display for FrameRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.num, self.den)
    }
}

impl FromStr for FrameRate {
    type Err = TimeError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let s = input.trim();
        if s.is_empty() {
            return Err(TimeError::InvalidFrameRate { num: 0, den: 0 });
        }
        match s {
            "23.976" | "23.98" => return Ok(Self::FPS_23_976),
            "29.97" => return Ok(Self::FPS_29_97),
            "59.94" => return Ok(Self::FPS_59_94),
            _ => {}
        }
        if let Some((num, den)) = s.split_once('/') {
            let num = num
                .trim()
                .parse::<u32>()
                .map_err(|_| TimeError::InvalidFrameRate { num: 0, den: 0 })?;
            let den = den
                .trim()
                .parse::<u32>()
                .map_err(|_| TimeError::InvalidFrameRate { num: 0, den: 0 })?;
            return Self::new(num, den);
        }
        if let Some((whole, frac)) = s.split_once('.') {
            let whole = whole
                .parse::<u64>()
                .map_err(|_| TimeError::InvalidFrameRate { num: 0, den: 0 })?;
            if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return Err(TimeError::InvalidFrameRate { num: 0, den: 0 });
            }
            let den = 10u64
                .checked_pow(frac.len() as u32)
                .ok_or(TimeError::Overflow)?;
            let frac_value = frac
                .parse::<u64>()
                .map_err(|_| TimeError::InvalidFrameRate { num: 0, den: 0 })?;
            let num = whole
                .checked_mul(den)
                .and_then(|v| v.checked_add(frac_value))
                .ok_or(TimeError::Overflow)?;
            let num = u32::try_from(num).map_err(|_| TimeError::Overflow)?;
            let den = u32::try_from(den).map_err(|_| TimeError::Overflow)?;
            return Self::new(num, den);
        }
        let num = s
            .parse::<u32>()
            .map_err(|_| TimeError::InvalidFrameRate { num: 0, den: 0 })?;
        Self::new(num, 1)
    }
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

/// Half-open time range `[start, end)` in ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct TimeRange {
    pub start: Tick,
    pub end: Tick,
}

impl TimeRange {
    pub fn new(start: Tick, end: Tick) -> Result<Self, TimeError> {
        if end < start {
            return Err(TimeError::InvalidRange {
                start: start.0,
                end: end.0,
            });
        }
        Ok(Self { start, end })
    }

    pub fn from_start_duration(start: Tick, duration: Tick) -> Result<Self, TimeError> {
        if duration < Tick::ZERO {
            return Err(TimeError::InvalidRange {
                start: start.0,
                end: start.0.saturating_add(duration.0),
            });
        }
        let end = start.checked_add(duration).ok_or(TimeError::Overflow)?;
        Ok(Self { start, end })
    }

    #[must_use]
    pub const fn zero(start: Tick) -> Self {
        Self { start, end: start }
    }

    #[must_use]
    pub fn duration(self) -> Tick {
        Tick(self.end.0.saturating_sub(self.start.0))
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.end <= self.start
    }

    #[must_use]
    pub fn contains(self, tick: Tick) -> bool {
        self.start <= tick && tick < self.end
    }

    #[must_use]
    pub fn overlaps(self, other: TimeRange) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        self.start < other.end && other.start < self.end
    }

    #[must_use]
    pub fn intersect(self, other: TimeRange) -> Option<TimeRange> {
        let start = self.start.max(other.start);
        let end = self.end.min(other.end);
        if start < end {
            Some(TimeRange { start, end })
        } else {
            None
        }
    }

    #[must_use]
    pub fn shifted(self, delta: Tick) -> Self {
        Self {
            start: self.start + delta,
            end: self.end + delta,
        }
    }

    pub fn with_start(self, start: Tick) -> Result<Self, TimeError> {
        Self::from_start_duration(start, self.duration())
    }

    pub fn with_duration(self, duration: Tick) -> Result<Self, TimeError> {
        Self::from_start_duration(self.start, duration)
    }
}

/// Integer audio sample rate in Hz.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SampleRate(pub u32);

impl SampleRate {
    pub const HZ_44_100: SampleRate = SampleRate(44_100);
    pub const HZ_48_000: SampleRate = SampleRate(48_000);

    pub fn new(hz: u32) -> Result<Self, TimeError> {
        if hz == 0 {
            return Err(TimeError::InvalidSampleRate);
        }
        Ok(Self(hz))
    }

    pub fn samples_to_ticks(self, samples: i64) -> Result<Tick, TimeError> {
        if self.0 == 0 {
            return Err(TimeError::InvalidSampleRate);
        }
        let numerator = i128::from(samples)
            .checked_mul(i128::from(TICKS_PER_SECOND))
            .ok_or(TimeError::Overflow)?;
        let divisor = i128::from(self.0);
        if numerator % divisor != 0 {
            return Err(TimeError::NonIntegralSampleDuration {
                samples,
                sample_rate: self.0,
            });
        }
        let ticks = numerator / divisor;
        i64::try_from(ticks)
            .map(Tick)
            .map_err(|_| TimeError::Overflow)
    }

    /// Sample index at the start of the tick containing `tick`.
    #[must_use]
    pub fn ticks_to_samples_floor(self, tick: Tick) -> i64 {
        if self.0 == 0 {
            return 0;
        }
        let numerator = i128::from(tick.0) * i128::from(self.0);
        let divisor = i128::from(TICKS_PER_SECOND);
        let samples = numerator.div_euclid(divisor);
        i64::try_from(samples).unwrap_or(if samples < 0 { i64::MIN } else { i64::MAX })
    }

    /// Nearest sample index to `tick`.
    #[must_use]
    pub fn ticks_to_samples_rounded(self, tick: Tick) -> i64 {
        if self.0 == 0 {
            return 0;
        }
        let numerator = i128::from(tick.0) * i128::from(self.0);
        let divisor = i128::from(TICKS_PER_SECOND);
        let half = divisor / 2;
        let samples = (numerator + half).div_euclid(divisor);
        i64::try_from(samples).unwrap_or(if samples < 0 { i64::MIN } else { i64::MAX })
    }
}

/// SMPTE-style timecode formatter/parser for a rational frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Timecode {
    pub rate: FrameRate,
    pub drop_frame: bool,
}

impl Timecode {
    #[must_use]
    pub const fn non_drop(rate: FrameRate) -> Self {
        Self {
            rate,
            drop_frame: false,
        }
    }

    pub fn drop_frame(rate: FrameRate) -> Result<Self, TimeError> {
        if !is_drop_frame_rate(rate) {
            return Err(TimeError::DropFrameUnsupported {
                num: rate.num,
                den: rate.den,
            });
        }
        Ok(Self {
            rate,
            drop_frame: true,
        })
    }

    /// Format `tick` as `HH:MM:SS:FF` (or `HH:MM:SS;FF` for drop-frame).
    pub fn format(&self, tick: Tick) -> Result<String, TimeError> {
        if tick < Tick::ZERO {
            return Err(TimeError::InvalidTimecode(
                "timecode cannot be negative".into(),
            ));
        }
        let nominal = u64::from(self.rate.nominal_fps());
        if nominal == 0 {
            return Err(TimeError::InvalidFrameRate {
                num: self.rate.num,
                den: self.rate.den,
            });
        }
        let frame = self.rate.ticks_to_frame(tick);
        let mut counted = u64::try_from(frame).map_err(|_| TimeError::Overflow)?;
        let mut separator = ':';
        if self.drop_frame {
            let drop = nominal / 15;
            let frames_per_10_min = nominal * 600 - drop * 9;
            let frames_per_min = nominal * 60 - drop;
            let tens = counted / frames_per_10_min;
            let rem = counted % frames_per_10_min;
            counted += drop * 9 * tens;
            if rem >= drop {
                counted += drop * ((rem - drop) / frames_per_min);
            }
            separator = ';';
        }
        let ff = counted % nominal;
        counted /= nominal;
        let ss = counted % 60;
        counted /= 60;
        let mm = counted % 60;
        let hh = counted / 60;
        Ok(format!("{hh:02}:{mm:02}:{ss:02}{separator}{ff:02}"))
    }

    /// Parse `HH:MM:SS:FF` (or `HH:MM:SS;FF` for drop-frame) into ticks.
    pub fn parse(&self, input: &str) -> Result<Tick, TimeError> {
        let s = input.trim();
        let separators: Vec<char> = s.chars().filter(|c| *c == ':' || *c == ';').collect();
        if separators.len() != 3 {
            return Err(TimeError::InvalidTimecode(format!(
                "'{input}' must have four fields separated by ':' or ';'"
            )));
        }
        let has_semicolon = separators[2] == ';';
        if has_semicolon != self.drop_frame {
            return Err(TimeError::InvalidTimecode(format!(
                "'{input}' uses {} separators but the timecode is configured as {}",
                if has_semicolon {
                    "drop-frame"
                } else {
                    "non-drop"
                },
                if self.drop_frame {
                    "drop-frame"
                } else {
                    "non-drop"
                }
            )));
        }
        if separators[0] != ':' || separators[1] != ':' {
            return Err(TimeError::InvalidTimecode(format!(
                "'{input}' must separate hours, minutes, and seconds with ':'"
            )));
        }
        let fields: Vec<&str> = s.split([':', ';']).collect();
        if fields.len() != 4 {
            return Err(TimeError::InvalidTimecode(format!(
                "malformed timecode '{input}'"
            )));
        }
        let mut nums = [0u64; 4];
        for (i, field) in fields.iter().enumerate() {
            if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
                return Err(TimeError::InvalidTimecode(format!(
                    "non-numeric timecode field in '{input}'"
                )));
            }
            nums[i] = field
                .parse::<u64>()
                .map_err(|_| TimeError::InvalidTimecode(format!("malformed timecode '{input}'")))?;
        }
        let nominal = u64::from(self.rate.nominal_fps());
        let (hh, mm, ss, ff) = (nums[0], nums[1], nums[2], nums[3]);
        if mm >= 60 || ss >= 60 || ff >= nominal {
            return Err(TimeError::InvalidTimecode(format!(
                "field out of range in '{input}'"
            )));
        }
        let total_minutes = hh
            .checked_mul(60)
            .and_then(|v| v.checked_add(mm))
            .ok_or(TimeError::Overflow)?;
        let base_frames = hh
            .checked_mul(3600)
            .and_then(|v| v.checked_add(mm * 60))
            .and_then(|v| v.checked_add(ss))
            .and_then(|v| v.checked_mul(nominal))
            .and_then(|v| v.checked_add(ff))
            .ok_or(TimeError::Overflow)?;
        let frame = if self.drop_frame {
            let drop = nominal / 15;
            let dropped = drop * (total_minutes - total_minutes / 10);
            let adjusted = base_frames
                .checked_sub(dropped)
                .ok_or(TimeError::Overflow)?;
            // A dropped timecode label is invalid (e.g. 00:01:00;00 at 29.97).
            if total_minutes % 10 != 0 && ss == 0 && ff < drop {
                return Err(TimeError::InvalidTimecode(format!(
                    "'{input}' is a dropped frame label"
                )));
            }
            adjusted
        } else {
            base_frames
        };
        let frame = i64::try_from(frame).map_err(|_| TimeError::Overflow)?;
        self.rate.frame_to_ticks(frame)
    }
}

fn is_drop_frame_rate(rate: FrameRate) -> bool {
    let g = gcd(rate.num, rate.den);
    let (num, den) = (rate.num / g, rate.den / g);
    (num == 30_000 && den == 1001) || (num == 60_000 && den == 1001)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_constants_and_basic_conversions() {
        assert_eq!(TICKS_PER_SECOND, 254_016_000_000);
        assert_eq!(TICKS_PER_MILLISECOND, 254_016_000);
        assert_eq!(Tick::from_seconds(1).unwrap(), Tick(TICKS_PER_SECOND));
        assert_eq!(Tick::from_millis(1000).unwrap(), Tick(TICKS_PER_SECOND));
        assert_eq!(Tick::ZERO + Tick(5) - Tick(2), Tick(3));
    }

    #[test]
    fn frame_rate_new_reduces_and_validates() {
        assert_eq!(FrameRate::new(60, 2).unwrap(), FrameRate::FPS_30);
        assert_eq!(FrameRate::new(30000, 1001).unwrap(), FrameRate::FPS_29_97);
        assert!(FrameRate::new(0, 1).is_err());
        assert!(FrameRate::new(1, 0).is_err());
        assert_eq!(
            "23.976".parse::<FrameRate>().unwrap(),
            FrameRate::FPS_23_976
        );
        assert_eq!("29.97".parse::<FrameRate>().unwrap(), FrameRate::FPS_29_97);
        assert_eq!("59.94".parse::<FrameRate>().unwrap(), FrameRate::FPS_59_94);
        assert_eq!("25".parse::<FrameRate>().unwrap(), FrameRate::FPS_25);
        assert_eq!(
            "49/5".parse::<FrameRate>().unwrap(),
            FrameRate { num: 49, den: 5 }
        );
    }

    #[test]
    fn ntsc_23_976_exact_frame_math() {
        let rate = FrameRate::FPS_23_976;
        let frame_ticks = 10_594_584_000i64;
        for frame in [-3, 0, 1, 23, 24, 1001, 24_000] {
            let ticks = rate.frame_to_ticks(frame).unwrap();
            assert_eq!(ticks.0, frame * frame_ticks);
        }
        // 1001 frames at 24000/1001 fps is exactly 1001/1001 seconds = 1 second.
        let one_second_frame = rate.frame_to_ticks(1001).unwrap();
        assert_eq!(rate.ticks_to_frame(one_second_frame), 1001);
        assert_eq!(rate.ticks_to_frame(Tick(TICKS_PER_SECOND)), 23);
        assert_eq!(rate.ticks_to_frame_ceil(Tick(TICKS_PER_SECOND)), 24);
        // Frame boundaries are exact both ways.
        let f24 = rate.frame_to_ticks(24).unwrap();
        assert!(f24 > Tick(TICKS_PER_SECOND));
        assert_eq!(rate.ticks_to_frame(f24 - Tick(1)), 23);
        assert_eq!(rate.ticks_to_frame(f24), 24);
    }

    #[test]
    fn ntsc_29_97_exact_frame_math() {
        let rate = FrameRate::FPS_29_97;
        let frame_ticks = 8_475_667_200i64;
        for frame in [0, 1, 29, 30, 30000, 29_970] {
            assert_eq!(rate.frame_to_ticks(frame).unwrap().0, frame * frame_ticks);
        }
        assert_eq!(rate.ticks_to_frame(Tick(TICKS_PER_SECOND)), 29);
        let f30 = rate.frame_to_ticks(30).unwrap();
        assert_eq!(rate.ticks_to_frame(f30), 30);
        assert_eq!(rate.ticks_to_frame(f30 - Tick(1)), 29);
    }

    #[test]
    fn ntsc_59_94_exact_frame_math() {
        let rate = FrameRate::FPS_59_94;
        let frame_ticks = 4_237_833_600i64;
        for frame in [0, 1, 59, 60, 60000, 59_940] {
            assert_eq!(rate.frame_to_ticks(frame).unwrap().0, frame * frame_ticks);
        }
        assert_eq!(rate.ticks_to_frame(Tick(TICKS_PER_SECOND)), 59);
        let f60 = rate.frame_to_ticks(60).unwrap();
        assert_eq!(rate.ticks_to_frame(f60), 60);
        assert_eq!(rate.ticks_to_frame(f60 - Tick(1)), 59);
    }

    #[test]
    fn integer_rational_rates_are_exact() {
        for rate in [
            FrameRate::FPS_24,
            FrameRate::FPS_25,
            FrameRate::FPS_30,
            FrameRate::FPS_50,
            FrameRate::FPS_60,
        ] {
            let one_sec_frames = i64::from(rate.num / rate.den);
            assert_eq!(
                rate.frame_to_ticks(one_sec_frames).unwrap(),
                Tick(TICKS_PER_SECOND)
            );
        }
    }

    #[test]
    fn non_exact_frame_duration_is_rejected() {
        let rate = FrameRate::new(17, 1).unwrap();
        let err = rate.frame_to_ticks(1).unwrap_err();
        assert!(matches!(err, TimeError::NonIntegralFrameDuration { .. }));
    }

    #[test]
    fn audio_sample_rates_48k_and_44k() {
        let rate = SampleRate::HZ_48_000;
        assert_eq!(
            rate.samples_to_ticks(48_000).unwrap(),
            Tick(TICKS_PER_SECOND)
        );
        assert_eq!(rate.samples_to_ticks(1).unwrap(), Tick(5_292_000));
        assert_eq!(
            rate.samples_to_ticks(48_000 * 3600).unwrap(),
            Tick::from_seconds(3600).unwrap()
        );
        assert_eq!(
            rate.ticks_to_samples_floor(Tick::from_seconds(1).unwrap()),
            48_000
        );
        assert_eq!(rate.ticks_to_samples_rounded(Tick(5_291_999)), 1);
        assert_eq!(rate.ticks_to_samples_floor(Tick(5_292_000)), 1);

        let rate = SampleRate::HZ_44_100;
        assert_eq!(
            rate.samples_to_ticks(44_100).unwrap(),
            Tick(TICKS_PER_SECOND)
        );
        assert_eq!(rate.samples_to_ticks(1).unwrap(), Tick(5_760_000));
        assert_eq!(
            rate.ticks_to_samples_floor(Tick::from_seconds(1).unwrap()),
            44_100
        );
        assert_eq!(
            SampleRate::new(0).unwrap_err(),
            TimeError::InvalidSampleRate
        );
        let odd = SampleRate::new(49_999).unwrap();
        assert!(odd.samples_to_ticks(1).is_err());
    }

    #[test]
    fn time_range_invariants() {
        let a = TimeRange::new(Tick(10), Tick(30)).unwrap();
        assert_eq!(a.duration(), Tick(20));
        assert!(!a.is_empty());
        assert!(a.contains(Tick(10)));
        assert!(!a.contains(Tick(30)));
        let b = TimeRange::from_start_duration(Tick(20), Tick(20)).unwrap();
        assert!(a.overlaps(b));
        assert_eq!(
            a.intersect(b),
            Some(TimeRange::new(Tick(20), Tick(30)).unwrap())
        );
        let c = TimeRange::from_start_duration(Tick(30), Tick(5)).unwrap();
        assert!(!a.overlaps(c));
        assert_eq!(a.intersect(c), None);
        let empty = TimeRange::zero(Tick(15));
        assert!(empty.is_empty());
        assert!(!empty.overlaps(a));
        assert!(TimeRange::new(Tick(5), Tick(4)).is_err());
        assert!(TimeRange::from_start_duration(Tick(5), Tick(-1)).is_err());
    }

    #[test]
    fn non_drop_timecode_round_trip_all_rates() {
        for rate in [
            FrameRate::FPS_23_976,
            FrameRate::FPS_24,
            FrameRate::FPS_25,
            FrameRate::FPS_29_97,
            FrameRate::FPS_30,
            FrameRate::FPS_50,
            FrameRate::FPS_59_94,
            FrameRate::FPS_60,
        ] {
            let tc = Timecode::non_drop(rate);
            let nominal = i64::from(rate.nominal_fps());
            for frame in [
                0,
                1,
                nominal - 1,
                nominal,
                nominal * 59 + 7,
                nominal * 3600 + 11,
            ] {
                let ticks = rate.frame_to_ticks(frame).unwrap();
                let text = tc.format(ticks).unwrap();
                assert!(!text.contains(';'));
                assert_eq!(
                    tc.parse(&text).unwrap(),
                    ticks,
                    "rate {rate} frame {frame} text {text}"
                );
            }
            assert_eq!(tc.format(Tick::from_seconds(1).unwrap()).unwrap().len(), 11);
        }
        let tc = Timecode::non_drop(FrameRate::FPS_30);
        assert_eq!(
            tc.format(FrameRate::FPS_30.frame_to_ticks(30).unwrap())
                .unwrap(),
            "00:00:01:00"
        );
        assert_eq!(
            tc.parse("01:02:03:04").unwrap(),
            FrameRate::FPS_30.frame_to_ticks(3_723 * 30 + 4).unwrap()
        );
    }

    #[test]
    fn drop_frame_timecode_29_97_and_59_94() {
        let tc = Timecode::drop_frame(FrameRate::FPS_29_97).unwrap();
        let rate = FrameRate::FPS_29_97;
        let cases = [
            (0, "00:00:00;00"),
            (1799, "00:00:59;29"),
            (1800, "00:01:00;02"),
            (3597, "00:01:59;29"),
            (3598, "00:02:00;02"),
            (17_982, "00:10:00;00"),
            (17_983, "00:10:00;01"),
            (107_892, "01:00:00;00"),
        ];
        for (frame, expected) in cases {
            let ticks = rate.frame_to_ticks(frame).unwrap();
            assert_eq!(tc.format(ticks).unwrap(), expected, "frame {frame}");
            assert_eq!(tc.parse(expected).unwrap(), ticks, "text {expected}");
        }
        // Dropped labels are rejected.
        assert!(tc.parse("00:01:00;00").is_err());
        assert!(tc.parse("00:01:00;01").is_err());
        assert!(tc.parse("00:01:00:02").is_err());

        let tc60 = Timecode::drop_frame(FrameRate::FPS_59_94).unwrap();
        let rate60 = FrameRate::FPS_59_94;
        let cases60 = [
            (0, "00:00:00;00"),
            (3599, "00:00:59;59"),
            (3600, "00:01:00;04"),
            (35_964, "00:10:00;00"),
        ];
        for (frame, expected) in cases60 {
            let ticks = rate60.frame_to_ticks(frame).unwrap();
            assert_eq!(tc60.format(ticks).unwrap(), expected, "frame {frame}");
            assert_eq!(tc60.parse(expected).unwrap(), ticks, "text {expected}");
        }
        assert!(Timecode::drop_frame(FrameRate::FPS_25).is_err());
    }

    #[test]
    fn timecode_rejects_malformed_input() {
        let tc = Timecode::non_drop(FrameRate::FPS_30);
        for bad in [
            "",
            "00:00:00",
            "00:00:00:60",
            "00:60:00:00",
            "aa:00:00:00",
            "00:00:00:00:00",
        ] {
            assert!(tc.parse(bad).is_err(), "expected error for {bad:?}");
        }
        assert!(tc.format(Tick(-1)).is_err());
    }

    #[test]
    fn serde_round_trip() {
        let tick = Tick::from_seconds(2).unwrap();
        let encoded = serde_json::to_string(&tick).unwrap();
        assert_eq!(encoded, "508032000000");
        assert_eq!(serde_json::from_str::<Tick>(&encoded).unwrap(), tick);

        let range = TimeRange::new(Tick(1), Tick(2)).unwrap();
        let encoded = serde_json::to_string(&range).unwrap();
        let decoded: TimeRange = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, range);

        let rate = FrameRate::FPS_23_976;
        let encoded = serde_json::to_string(&rate).unwrap();
        assert_eq!(serde_json::from_str::<FrameRate>(&encoded).unwrap(), rate);
    }
}
