//! Streaming MP4 encoding through the FFmpeg sidecar.

use crate::backend::{frame_rate_argument, FrameEncoder};
use crate::decode::Frame;
use crate::error::MediaError;
use chamfer_time::{FrameRate, TimeRange};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

/// Which H.264 encoder export should use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncoderChoice {
    /// Prefer a working hardware encoder, falling back to `libx264`.
    #[default]
    Auto,
    /// Require a hardware encoder (fails if none is usable).
    Hardware,
    /// Always use `libx264` (deterministic CPU encoding).
    Software,
}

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
    /// Hardware/software encoder preference.
    #[serde(default)]
    pub encoder: EncoderChoice,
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
            encoder: EncoderChoice::Auto,
            frames: Vec::new(),
        }
    }
}

/// Hardware H.264 candidates in preference order per platform.
#[must_use]
pub fn hardware_candidates() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["h264_nvenc", "h264_qsv", "h264_amf"]
    }
    #[cfg(target_os = "macos")]
    {
        &["h264_videotoolbox"]
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        &["h264_nvenc", "h264_qsv", "h264_vaapi"]
    }
}

/// Probe whether `ffmpeg` can encode a tiny H.264 test stream with `codec`.
#[must_use]
pub fn probe_encoder(ffmpeg: &Path, codec: &str) -> bool {
    Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=black:s=640x360:r=10:d=0.2",
            "-c:v",
            codec,
            "-frames:v",
            "2",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn best_hardware_encoder(ffmpeg: &Path) -> Option<&'static str> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<&'static str>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = ffmpeg.to_path_buf();
    if let Ok(guard) = cache.lock() {
        if let Some(found) = guard.get(&key) {
            return *found;
        }
    }
    let found = hardware_candidates()
        .iter()
        .copied()
        .find(|codec| probe_encoder(ffmpeg, codec));
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, found);
    }
    found
}

/// Resolve which H.264 encoder name to pass to FFmpeg.
pub fn resolve_video_encoder(ffmpeg: &Path, choice: EncoderChoice) -> Result<String, MediaError> {
    match choice {
        EncoderChoice::Software => Ok("libx264".into()),
        EncoderChoice::Hardware => {
            best_hardware_encoder(ffmpeg)
                .map(str::to_owned)
                .ok_or_else(|| {
                    MediaError::InvalidInput(
                        "no working hardware H.264 encoder is available on this machine".into(),
                    )
                })
        }
        EncoderChoice::Auto => Ok(best_hardware_encoder(ffmpeg)
            .unwrap_or("libx264")
            .to_owned()),
    }
}

/// Convert packed RGBA8 to NV12 (BT.601 limited range, matching FFmpeg's
/// default swscale matrix for RGB→YUV420P) so FFmpeg does not need to run a
/// CPU colour-conversion filter on every 1080p frame.
fn rgba_to_nv12(rgba: &[u8], width: usize, height: usize, out: &mut [u8]) {
    let y_size = width * height;
    let (y_plane, uv_plane) = out.split_at_mut(y_size);
    let rows_per_thread = {
        let parallelism = std::thread::available_parallelism().map_or(4, |value| value.get());
        let threads = parallelism.clamp(1, 8);
        let mut rows = height.div_ceil(threads).max(2);
        rows = (rows + 1) & !1;
        rows
    };
    let uv_rows_per_thread = rows_per_thread / 2;
    let convert = |y_start: usize, y_chunk: &mut [u8], uv_chunk: &mut [u8]| {
        let row_count = y_chunk.len() / width;
        for local_row in 0..row_count {
            let y = y_start + local_row;
            let src_row = &rgba[y * width * 4..(y + 1) * width * 4];
            let y_row = &mut y_chunk[local_row * width..(local_row + 1) * width];
            for x in 0..width {
                let px = &src_row[x * 4..x * 4 + 3];
                let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
                let luma = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
                y_row[x] = luma.clamp(0, 255) as u8;
            }
            if local_row % 2 == 0 && y + 1 < height {
                let next_row = &rgba[(y + 1) * width * 4..(y + 2) * width * 4];
                let uv_row = &mut uv_chunk[(local_row / 2) * width..(local_row / 2 + 1) * width];
                for x in (0..width).step_by(2) {
                    let p00 = &src_row[x * 4..x * 4 + 3];
                    let p10 = &src_row[x * 4 + 4..x * 4 + 7];
                    let p01 = &next_row[x * 4..x * 4 + 3];
                    let p11 = &next_row[x * 4 + 4..x * 4 + 7];
                    let r = (i32::from(p00[0])
                        + i32::from(p10[0])
                        + i32::from(p01[0])
                        + i32::from(p11[0])
                        + 2)
                        / 4;
                    let g = (i32::from(p00[1])
                        + i32::from(p10[1])
                        + i32::from(p01[1])
                        + i32::from(p11[1])
                        + 2)
                        / 4;
                    let b = (i32::from(p00[2])
                        + i32::from(p10[2])
                        + i32::from(p01[2])
                        + i32::from(p11[2])
                        + 2)
                        / 4;
                    let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
                    let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
                    uv_row[x] = u.clamp(0, 255) as u8;
                    uv_row[x + 1] = v.clamp(0, 255) as u8;
                }
            }
        }
    };
    if rows_per_thread >= height {
        convert(0, y_plane, uv_plane);
        return;
    }
    std::thread::scope(|scope| {
        let y_chunks = y_plane.chunks_mut(rows_per_thread * width);
        let uv_chunks = uv_plane.chunks_mut(uv_rows_per_thread * width);
        for (index, (y_chunk, uv_chunk)) in y_chunks.zip(uv_chunks).enumerate() {
            let y_start = index * rows_per_thread;
            scope.spawn(move || convert(y_start, y_chunk, uv_chunk));
        }
    });
}

fn push_video_encoder_args(args: &mut Vec<String>, codec: &str, crf: u32) {
    args.push("-c:v".into());
    args.push(codec.to_owned());
    match codec {
        "libx264" => {
            args.push("-preset".into());
            args.push("veryfast".into());
            args.push("-crf".into());
            args.push(crf.to_string());
        }
        "h264_nvenc" => {
            args.push("-preset".into());
            args.push("p4".into());
            args.push("-rc".into());
            args.push("vbr".into());
            args.push("-cq".into());
            args.push(crf.to_string());
            args.push("-b:v".into());
            args.push("0".into());
        }
        "h264_qsv" => {
            args.push("-preset".into());
            args.push("medium".into());
            args.push("-global_quality".into());
            args.push(crf.to_string());
        }
        "h264_amf" => {
            args.push("-quality".into());
            args.push("balanced".into());
            args.push("-rc".into());
            args.push("cqp".into());
            args.push("-qp_i".into());
            args.push(crf.to_string());
            args.push("-qp_p".into());
            args.push(crf.to_string());
        }
        "h264_videotoolbox" => {
            args.push("-q:v".into());
            args.push(crf.to_string());
        }
        _ => {}
    }
    // Input is NV12 (converted in `Mp4Encoder::write_frame`), so no forced
    // output pix_fmt filter is needed; H.264 encoders emit yuv420p streams.
}

fn encoder_args(job: &EncodeJob, codec: &str, input_nv12: bool) -> Vec<String> {
    let mut args = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        if input_nv12 { "nv12" } else { "rgba" }.into(),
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
    push_video_encoder_args(&mut args, codec, job.crf.unwrap_or(20));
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
    sender: Option<mpsc::Sender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
    write_error: Arc<Mutex<Option<String>>>,
    width: u32,
    height: u32,
    input_nv12: bool,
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
        let codec = resolve_video_encoder(ffmpeg, job.encoder)?;
        let input_nv12 = job.width.is_multiple_of(2) && job.height.is_multiple_of(2);
        let mut child = Command::new(ffmpeg)
            .args(encoder_args(job, &codec, input_nv12))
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
        // Pipe frames to FFmpeg on a dedicated writer thread so color conversion
        // overlaps with encoder consumption instead of serializing per frame.
        let (sender, receiver) = mpsc::channel::<Vec<u8>>();
        let write_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let error_slot = Arc::clone(&write_error);
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| MediaError::InvalidInput("failed to capture encoder stdin".into()))?;
        let writer = std::thread::spawn(move || {
            while let Ok(bytes) = receiver.recv() {
                if let Err(err) = stdin.write_all(&bytes) {
                    if let Ok(mut slot) = error_slot.lock() {
                        *slot = Some(err.to_string());
                    }
                    break;
                }
            }
        });
        Ok(Self {
            child,
            stderr_reader,
            sender: Some(sender),
            writer: Some(writer),
            write_error,
            width: job.width,
            height: job.height,
            input_nv12,
            frames_written: 0,
            finished: false,
        })
    }

    fn join_writer(&mut self) {
        drop(self.sender.take());
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
    }

    fn take_write_error(&self) -> Option<String> {
        self.write_error
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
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
        let bytes = if self.input_nv12 {
            let mut converted = vec![0u8; self.width as usize * self.height as usize * 3 / 2];
            rgba_to_nv12(
                &frame.data,
                self.width as usize,
                self.height as usize,
                &mut converted,
            );
            converted
        } else {
            frame.data.clone()
        };
        let sender = self
            .sender
            .as_ref()
            .ok_or_else(|| MediaError::InvalidInput("encoder stdin is closed".into()))?;
        sender.send(bytes).map_err(|_| {
            let detail = self
                .take_write_error()
                .unwrap_or_else(|| "encoder writer stopped".into());
            MediaError::ToolFailed {
                program: "ffmpeg".into(),
                message: detail,
            }
        })?;
        self.frames_written += 1;
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<(), MediaError> {
        // Close stdin so FFmpeg flushes the trailer.
        self.join_writer();
        let status = self.child.wait()?;
        let stderr = self
            .stderr_reader
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        let write_error = self.take_write_error();
        self.finished = true;
        if !status.success() {
            return Err(MediaError::ToolFailed {
                program: "ffmpeg".into(),
                message: stderr.trim().to_owned(),
            });
        }
        if let Some(message) = write_error {
            return Err(MediaError::ToolFailed {
                program: "ffmpeg".into(),
                message,
            });
        }
        Ok(())
    }

    fn cancel(mut self: Box<Self>) {
        let _ = self.child.kill();
        self.join_writer();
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
            self.join_writer();
            let _ = self.child.wait();
            if let Some(handle) = self.stderr_reader.take() {
                let _ = handle.join();
            }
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
