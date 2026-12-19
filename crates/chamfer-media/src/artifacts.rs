//! Content-hash keyed proxies, thumbnails, and waveforms (M1-03).

use crate::backend::{AudioBuffer, MediaAsset, MediaBackend};
use crate::error::MediaError;
use crate::sidecar::Sidecar;
use chamfer_time::{Tick, TimeRange, TICKS_PER_SECOND};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread::JoinHandle;

/// Magic header for waveform binaries.
pub const WAVEFORM_MAGIC: &[u8; 4] = b"CHWF";
/// Waveform binary format version.
pub const WAVEFORM_VERSION: u32 = 1;
/// Waveform bucket length in samples at 48 kHz (10 ms).
pub const WAVEFORM_BUCKET_SAMPLES: u32 = 480;
/// Proxy target height in pixels (540p).
pub const PROXY_HEIGHT: u32 = 540;
/// Thumbnail width in pixels.
pub const THUMBNAIL_WIDTH: u32 = 320;

/// BLAKE3 content hash of a file, as lowercase hex.
pub fn content_hash(path: &Path) -> Result<String, MediaError> {
    let mut file = fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

/// Paths for content-hash keyed artifacts under a project bundle root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactPaths {
    root: PathBuf,
}

impl ArtifactPaths {
    /// Create an artifact path helper rooted at a bundle directory.
    #[must_use]
    pub fn new(bundle_root: impl Into<PathBuf>) -> Self {
        Self {
            root: bundle_root.into(),
        }
    }

    /// Proxy path: `proxies/<hash>/540p.mp4`.
    #[must_use]
    pub fn proxy_path(&self, content_hash: &str) -> PathBuf {
        self.root
            .join("proxies")
            .join(content_hash)
            .join("540p.mp4")
    }

    /// Thumbnail path: `thumbs/<hash>/<tick>.jpg`.
    #[must_use]
    pub fn thumbnail_path(&self, content_hash: &str, at: Tick) -> PathBuf {
        self.root
            .join("thumbs")
            .join(content_hash)
            .join(format!("{}.jpg", at.get()))
    }

    /// Waveform path: `waveforms/<hash>.bin`.
    #[must_use]
    pub fn waveform_path(&self, content_hash: &str) -> PathBuf {
        self.root
            .join("waveforms")
            .join(format!("{content_hash}.bin"))
    }
}

/// Generated artifact locations for one asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifacts {
    pub content_hash: String,
    pub proxy: Option<PathBuf>,
    pub thumbnail: Option<PathBuf>,
    pub waveform: Option<PathBuf>,
}

/// Downsampled audio peaks (min/max per bucket).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Waveform {
    pub sample_rate: u32,
    pub channels: u16,
    pub bucket_samples: u32,
    /// `(min, max)` sample amplitude per bucket.
    pub peaks: Vec<(f32, f32)>,
}

impl Waveform {
    /// Compute min/max peaks from a decoded audio buffer.
    #[must_use]
    pub fn from_audio(buffer: &AudioBuffer) -> Self {
        let channels = usize::from(buffer.channels.max(1));
        let bucket_samples = WAVEFORM_BUCKET_SAMPLES;
        let frames = buffer.samples.len() / channels;
        let bucket_count = frames.div_ceil(bucket_samples as usize);
        let mut peaks = Vec::with_capacity(bucket_count);
        for bucket in 0..bucket_count {
            let start = bucket * bucket_samples as usize;
            let end = (start + bucket_samples as usize).min(frames);
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for frame in start..end {
                for channel in 0..channels {
                    let sample = buffer.samples[frame * channels + channel];
                    if sample < min {
                        min = sample;
                    }
                    if sample > max {
                        max = sample;
                    }
                }
            }
            if !min.is_finite() {
                min = 0.0;
            }
            if !max.is_finite() {
                max = 0.0;
            }
            peaks.push((min, max));
        }
        Self {
            sample_rate: buffer.sample_rate,
            channels: buffer.channels,
            bucket_samples,
            peaks,
        }
    }

    /// Peak amplitude in a time bucket, if present.
    #[must_use]
    pub fn peak_at(&self, tick: Tick) -> Option<(f32, f32)> {
        let samples =
            (i128::from(tick.0) * i128::from(self.sample_rate)) / i128::from(TICKS_PER_SECOND);
        let frame = usize::try_from(samples.max(0)).ok()?;
        let bucket = frame / self.bucket_samples.max(1) as usize;
        self.peaks.get(bucket).copied()
    }

    /// Serialize to the compact binary format.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(24 + self.peaks.len() * 8);
        bytes.extend_from_slice(WAVEFORM_MAGIC);
        bytes.extend_from_slice(&WAVEFORM_VERSION.to_le_bytes());
        bytes.extend_from_slice(&self.sample_rate.to_le_bytes());
        bytes.extend_from_slice(&u32::from(self.channels).to_le_bytes());
        bytes.extend_from_slice(&self.bucket_samples.to_le_bytes());
        bytes.extend_from_slice(&(self.peaks.len() as u32).to_le_bytes());
        for (min, max) in &self.peaks {
            bytes.extend_from_slice(&min.to_le_bytes());
            bytes.extend_from_slice(&max.to_le_bytes());
        }
        bytes
    }

    /// Parse the compact binary format.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MediaError> {
        if bytes.len() < 24 || &bytes[0..4] != WAVEFORM_MAGIC {
            return Err(MediaError::InvalidInput("invalid waveform header".into()));
        }
        let read_u32 = |offset: usize| -> u32 {
            let mut arr = [0u8; 4];
            arr.copy_from_slice(&bytes[offset..offset + 4]);
            u32::from_le_bytes(arr)
        };
        let version = read_u32(4);
        if version != WAVEFORM_VERSION {
            return Err(MediaError::InvalidInput(format!(
                "unsupported waveform version {version}"
            )));
        }
        let sample_rate = read_u32(8);
        let channels = u16::try_from(read_u32(12) & 0xffff)
            .map_err(|_| MediaError::InvalidInput("invalid waveform channels".into()))?;
        let bucket_samples = read_u32(16);
        let count = read_u32(20) as usize;
        let expected = 24 + count * 8;
        if bytes.len() < expected {
            return Err(MediaError::InvalidInput(
                "truncated waveform peak data".into(),
            ));
        }
        let mut peaks = Vec::with_capacity(count);
        for index in 0..count {
            let offset = 24 + index * 8;
            let mut min_arr = [0u8; 4];
            let mut max_arr = [0u8; 4];
            min_arr.copy_from_slice(&bytes[offset..offset + 4]);
            max_arr.copy_from_slice(&bytes[offset + 4..offset + 8]);
            peaks.push((f32::from_le_bytes(min_arr), f32::from_le_bytes(max_arr)));
        }
        Ok(Self {
            sample_rate,
            channels,
            bucket_samples,
            peaks,
        })
    }
}

fn run_ffmpeg_file(ffmpeg: &Path, args: &[String]) -> Result<(), MediaError> {
    let output = Command::new(ffmpeg)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|source| MediaError::Spawn {
            program: ffmpeg.display().to_string(),
            source,
        })?;
    if !output.status.success() {
        return Err(MediaError::ToolFailed {
            program: ffmpeg.display().to_string(),
            message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(())
}

/// Generate a 540p all-intra proxy (`-g 1`) for a video file.
pub fn generate_proxy(ffmpeg: &Path, source: &Path, destination: &Path) -> Result<(), MediaError> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let args = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        source.display().to_string(),
        "-vf".into(),
        format!("scale=-2:{PROXY_HEIGHT}"),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "veryfast".into(),
        "-crf".into(),
        "23".into(),
        "-g".into(),
        "1".into(),
        "-keyint_min".into(),
        "1".into(),
        "-sc_threshold".into(),
        "0".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-an".into(),
        destination.display().to_string(),
    ];
    run_ffmpeg_file(ffmpeg, &args)
}

/// Generate a JPEG thumbnail at a source time.
pub fn generate_thumbnail(
    ffmpeg: &Path,
    source: &Path,
    at: Tick,
    destination: &Path,
) -> Result<(), MediaError> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut args = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
    ];
    if at > Tick::ZERO {
        args.push("-ss".into());
        args.push(crate::backend::ticks_to_ffmpeg_seconds(at));
    }
    args.extend([
        "-i".into(),
        source.display().to_string(),
        "-frames:v".into(),
        "1".into(),
        "-vf".into(),
        format!("scale={THUMBNAIL_WIDTH}:-2"),
        "-q:v".into(),
        "3".into(),
        destination.display().to_string(),
    ]);
    run_ffmpeg_file(ffmpeg, &args)
}

/// Decode an asset's audio and write a waveform binary.
pub fn generate_waveform(
    backend: &dyn MediaBackend,
    asset: &MediaAsset,
    destination: &Path,
) -> Result<Waveform, MediaError> {
    let duration = asset.probe.duration.max(
        asset
            .probe
            .audio
            .as_ref()
            .map_or(Tick::ZERO, |a| a.duration),
    );
    let range = TimeRange {
        start: Tick::ZERO,
        end: if duration > Tick::ZERO {
            duration
        } else {
            Tick::from_seconds(1)?
        },
    };
    let audio = backend.decode_audio(asset, range)?;
    let waveform = Waveform::from_audio(&audio);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = destination.with_extension("bin.tmp");
    {
        let mut file = fs::File::create(&temp)?;
        file.write_all(&waveform.to_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&temp, destination)?;
    Ok(waveform)
}

/// Generate any missing artifacts for a source file under `bundle_root`.
///
/// Paths are keyed by the source's BLAKE3 content hash, so identical content
/// always maps to the same artifacts. Existing artifacts are reused.
pub fn ensure_artifacts(
    bundle_root: &Path,
    source: &Path,
    backend: &dyn MediaBackend,
) -> Result<Artifacts, MediaError> {
    let sidecar = Sidecar::discover()?;
    let hash = content_hash(source)?;
    let paths = ArtifactPaths::new(bundle_root);
    let probe = backend.probe(source)?;
    let asset = MediaAsset {
        path: source.to_path_buf(),
        probe: probe.clone(),
    };

    let proxy = if probe.video.is_some() {
        let path = paths.proxy_path(&hash);
        if !path.is_file() {
            generate_proxy(&sidecar.ffmpeg, source, &path)?;
        }
        Some(path)
    } else {
        None
    };

    let thumbnail = if probe.video.is_some() {
        let path = paths.thumbnail_path(&hash, Tick::ZERO);
        if !path.is_file() {
            generate_thumbnail(&sidecar.ffmpeg, source, Tick::ZERO, &path)?;
        }
        Some(path)
    } else {
        None
    };

    let waveform = if probe.audio.is_some() {
        let path = paths.waveform_path(&hash);
        if !path.is_file() {
            generate_waveform(backend, &asset, &path)?;
        }
        Some(path)
    } else {
        None
    };

    Ok(Artifacts {
        content_hash: hash,
        proxy,
        thumbnail,
        waveform,
    })
}

/// Spawn artifact generation for a source file on a background thread.
pub fn spawn_artifact_generation(
    bundle_root: PathBuf,
    source: PathBuf,
    backend: Arc<dyn MediaBackend>,
) -> JoinHandle<Result<Artifacts, MediaError>> {
    std::thread::spawn(move || ensure_artifacts(&bundle_root, &source, backend.as_ref()))
}
