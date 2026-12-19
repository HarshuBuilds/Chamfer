//! Streaming MP4 encoding through the FFmpeg sidecar.

use crate::backend::{frame_rate_argument, FrameEncoder};
use crate::decode::Frame;
use crate::error::MediaError;
use chamfer_time::{FrameRate, TimeRange};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;

/// A request to encode frames to MP4 (H.264/AAC).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EncodeJob {
    pub output_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    #[serde(default)]
    pub range: Option<TimeRange>,
    /// Optional 48 kHz stereo float WAV file to mux as AAC.
    #[serde(default)]
    pub audio_wav: Option<PathBuf>,
    /// Constant-rate-factor quality (lower is better).
    #[serde(default)]
    pub crf: Option<u32>,
    /// Frames to encode when using the one-shot trait method.
    #[serde(skip)]
    pub frames: Vec<Frame>,
}

impl EncodeJob {
    /// Create an encode job for an output file.
    #[must_use]
    pub fn new(output_path: PathBuf, width: u32, height: u32, frame_rate: FrameRate) -> Self {
        Self {
            output_path,
            width,
            height,
            frame_rate,
            range: None,
            audio_wav: None,
            crf: None,
            frames: Vec::new(),
        }
    }
}

fn encoder_args(job: &EncodeJob) -> Vec<String> {
    let mut args = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgba".into(),
        "-s".into(),
        format!("{}x{}", job.width, job.height),
        "-r".into(),
        frame_rate_argument(job.frame_rate),
        "-i".into(),
        "pipe:0".into(),
    ];
    if let Some(audio) = &job.audio_wav {
        args.push("-i".into());
        args.push(audio.display().to_string());
    }
    args.push("-c:v".into());
    args.push("libx264".into());
    args.push("-preset".into());
    args.push("veryfast".into());
    args.push("-crf".into());
    args.push(job.crf.unwrap_or(20).to_string());
    args.push("-pix_fmt".into());
    args.push("yuv420p".into());
    if job.audio_wav.is_some() {
        args.push("-c:a".into());
        args.push("aac".into());
        args.push("-b:a".into());
        args.push("160k".into());
        args.push("-ar".into());
        args.push(crate::backend::MIX_SAMPLE_RATE.to_string());
        args.push("-shortest".into());
    }
    args.push("-movflags".into());
    args.push("+faststart".into());
    args.push(job.output_path.display().to_string());
    args
}

/// An FFmpeg child process that consumes raw RGBA frames on stdin.
pub struct Mp4Encoder {
    child: Child,
    stderr_reader: Option<JoinHandle<String>>,
    width: u32,
    height: u32,
    frames_written: u64,
    finished: bool,
}

impl Mp4Encoder {
    /// Spawn FFmpeg for the job. Frames are written to stdin.
    pub fn start(ffmpeg: &Path, job: &EncodeJob) -> Result<Self, MediaError> {
        if let Some(parent) = job.output_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut child = Command::new(ffmpeg)
            .args(encoder_args(job))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| MediaError::Spawn {
                program: ffmpeg.display().to_string(),
                source,
            })?;
        // Drain stderr on a thread so the child never blocks on a full pipe.
        let stderr_reader = child.stderr.take().map(|mut stderr| {
            std::thread::spawn(move || {
                let mut buffer = String::new();
                let _ = stderr.read_to_string(&mut buffer);
                buffer
            })
        });
        Ok(Self {
            child,
            stderr_reader,
            width: job.width,
            height: job.height,
            frames_written: 0,
            finished: false,
        })
    }

    /// Number of frames written so far.
    #[must_use]
    pub fn frames_written(&self) -> u64 {
        self.frames_written
    }
}

impl FrameEncoder for Mp4Encoder {
    fn write_frame(&mut self, frame: &Frame) -> Result<(), MediaError> {
        if frame.width != self.width || frame.height != self.height {
            return Err(MediaError::InvalidInput(format!(
                "frame is {}x{} but encoder expects {}x{}",
                frame.width, frame.height, self.width, self.height
            )));
        }
        let expected = self.width as usize * self.height as usize * 4;
        if frame.data.len() != expected {
            return Err(MediaError::UnexpectedFrameSize {
                got: frame.data.len(),
                expected,
            });
        }
        let stdin = self
            .child
            .stdin
            .as_mut()
            .ok_or_else(|| MediaError::InvalidInput("encoder stdin is closed".into()))?;
        stdin.write_all(&frame.data)?;
        self.frames_written += 1;
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<(), MediaError> {
        // Close stdin so FFmpeg flushes the trailer.
        drop(self.child.stdin.take());
        let status = self.child.wait()?;
        let stderr = self
            .stderr_reader
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        self.finished = true;
        if !status.success() {
            return Err(MediaError::ToolFailed {
                program: "ffmpeg".into(),
                message: stderr.trim().to_owned(),
            });
        }
        Ok(())
    }

    fn cancel(mut self: Box<Self>) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.stderr_reader.take() {
            let _ = handle.join();
        }
        self.finished = true;
    }
}

impl Drop for Mp4Encoder {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Concatenate MP4 video segments (same codec/size/rate) and mux optional WAV.
///
/// Uses the FFmpeg concat demuxer with stream copy for video, re-encoding only
/// the optional audio track to AAC. Segment files are left in place; the caller
/// removes them after success.
pub fn concat_segments(
    ffmpeg: &Path,
    segments: &[PathBuf],
    audio_wav: Option<&Path>,
    output: &Path,
) -> Result<(), MediaError> {
    if segments.is_empty() {
        return Err(MediaError::InvalidInput(
            "concat requires at least one segment".into(),
        ));
    }
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let list_path = output.with_extension("concat.txt");
    let mut list = String::new();
    for segment in segments {
        let escaped = segment.display().to_string().replace('\'', "'\\''");
        list.push_str(&format!("file '{escaped}'\n"));
    }
    std::fs::write(&list_path, list)?;

    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        list_path.display().to_string(),
    ];
    if let Some(audio) = audio_wav {
        args.push("-i".into());
        args.push(audio.display().to_string());
    }
    args.push("-map".into());
    args.push("0:v:0".into());
    if audio_wav.is_some() {
        args.push("-map".into());
        args.push("1:a:0".into());
        args.push("-c:a".into());
        args.push("aac".into());
        args.push("-b:a".into());
        args.push("160k".into());
        args.push("-ar".into());
        args.push(crate::backend::MIX_SAMPLE_RATE.to_string());
        args.push("-shortest".into());
    } else {
        args.push("-an".into());
    }
    args.push("-c:v".into());
    args.push("copy".into());
    args.push("-movflags".into());
    args.push("+faststart".into());
    args.push(output.display().to_string());

    let result = Command::new(ffmpeg)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    let _ = std::fs::remove_file(&list_path);
    let output_result = result.map_err(|source| MediaError::Spawn {
        program: ffmpeg.display().to_string(),
        source,
    })?;
    if !output_result.status.success() {
        return Err(MediaError::ToolFailed {
            program: "ffmpeg".into(),
            message: String::from_utf8_lossy(&output_result.stderr)
                .trim()
                .to_owned(),
        });
    }
    Ok(())
}
