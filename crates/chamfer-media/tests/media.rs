//! Integration tests for M1-01..M1-04: probe, decode, artifacts, decode service.

use chamfer_media::artifacts::{
    content_hash, ensure_artifacts, generate_proxy, spawn_artifact_generation, ArtifactPaths,
    Waveform,
};
use chamfer_media::service::{DecodeService, FrameCache, FrameCacheKey};
use chamfer_media::{
    decode::DecodeOpts, resolve_video_encoder, AudioBuffer, DecodeStats, EncodeJob, EncoderChoice,
    FfmpegBackend, Frame, FrameEncoder, MediaAsset, MediaBackend, MediaError, MediaProbe, Sidecar,
};
use chamfer_time::{FrameRate, Tick, TimeRange, TICKS_PER_SECOND};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn backend_or_skip() -> Option<FfmpegBackend> {
    match FfmpegBackend::discover() {
        Ok(backend) => Some(backend),
        Err(err) => {
            eprintln!("skipping ffmpeg-backed test: {err}");
            None
        }
    }
}

fn run_ffmpeg(args: &[&str]) {
    let sidecar = match Sidecar::discover() {
        Ok(sidecar) => sidecar,
        Err(err) => panic!("ffmpeg required for test fixture: {err}"),
    };
    let output = Command::new(&sidecar.ffmpeg)
        .args(args)
        .output()
        .expect("spawn ffmpeg");
    assert!(
        output.status.success(),
        "ffmpeg {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn tick_ms(ms: i64) -> Tick {
    Tick::from_millis(ms).unwrap()
}

fn make_base_mp4(dir: &Path) -> PathBuf {
    let path = dir.join("base.mp4");
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x240:rate=30:duration=2",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=2",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-ac",
        "2",
        "-shortest",
        path.to_str().unwrap(),
    ]);
    path
}

fn make_tone_wav(dir: &Path) -> PathBuf {
    let path = dir.join("tone.wav");
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=1",
        "-c:a",
        "pcm_s16le",
        path.to_str().unwrap(),
    ]);
    path
}

#[test]
fn probe_parses_decimal_seconds_exactly() {
    let tick = chamfer_media::parse_seconds_to_ticks("2.5").unwrap();
    assert_eq!(tick, Tick::from_millis(2500).unwrap());
    let one_frame = chamfer_media::parse_seconds_to_ticks("0.0333667").unwrap();
    assert_eq!(one_frame, Tick(8_475_675_667));
    assert!(chamfer_media::parse_seconds_to_ticks("N/A").is_err());
    assert!(chamfer_media::parse_seconds_to_ticks("abc").is_err());
}

#[test]
fn probes_h264_aac_mp4_and_rejects_unsupported_media() {
    let Some(backend) = backend_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let base = make_base_mp4(dir.path());

    let probe = backend.probe(&base).unwrap();
    assert!(probe.container.contains("mp4"));
    assert_eq!(probe.duration, Tick::from_seconds(2).unwrap());
    let video = probe.video.as_ref().expect("video stream");
    assert_eq!(video.codec, "h264");
    assert_eq!((video.width, video.height), (320, 240));
    assert_eq!(video.frame_rate, Some(FrameRate::FPS_30));
    assert!(!video.is_vfr);
    let audio = probe.audio.as_ref().expect("audio stream");
    assert_eq!(audio.codec, "aac");
    assert_eq!(audio.sample_rate, 48_000);
    assert_eq!(audio.channels, 2);

    // Unsupported video codec has a clear error.
    let bad = dir.path().join("bad.mp4");
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=160x120:rate=10:duration=1",
        "-c:v",
        "mpeg4",
        bad.to_str().unwrap(),
    ]);
    let err = backend.probe(&bad).unwrap_err();
    assert!(
        matches!(err, MediaError::UnsupportedVideoCodec { .. }),
        "expected unsupported codec, got {err}"
    );

    // Non-media bytes produce a clear error.
    let junk = dir.path().join("junk.mp4");
    std::fs::write(&junk, b"not a video").unwrap();
    assert!(backend.probe(&junk).is_err());

    // Missing file produces an invalid-input error.
    let missing = dir.path().join("missing.mp4");
    assert!(matches!(
        backend.probe(&missing),
        Err(MediaError::InvalidInput(_))
    ));
}

#[test]
fn decodes_frames_with_rotation_and_vfr_normalization() {
    let Some(backend) = backend_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let base = make_base_mp4(dir.path());
    let asset = MediaAsset::open(&backend, &base).unwrap();
    let frame = backend
        .decode_frame(&asset, tick_ms(500), &DecodeOpts::default())
        .unwrap();
    assert_eq!((frame.width, frame.height), (320, 240));
    assert_eq!(frame.data.len(), 320 * 240 * 4);
    assert!(frame.data.iter().any(|byte| *byte != 0));

    // Rotated source: probe reports rotation and decode normalizes dimensions.
    let rotated = dir.path().join("rotated.mp4");
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-display_rotation",
        "90",
        "-i",
        base.to_str().unwrap(),
        "-t",
        "1",
        "-c",
        "copy",
        rotated.to_str().unwrap(),
    ]);
    let rotated_asset = MediaAsset::open(&backend, &rotated).unwrap();
    let video = rotated_asset.probe.video.as_ref().unwrap();
    assert_eq!(video.rotation_degrees, 90);
    assert_eq!(video.display_dimensions(), (240, 320));
    let rotated_frame = backend
        .decode_frame(&rotated_asset, tick_ms(200), &DecodeOpts::default())
        .unwrap();
    assert_eq!((rotated_frame.width, rotated_frame.height), (240, 320));
    assert_eq!(rotated_frame.data.len(), 240 * 320 * 4);

    // VFR source: probe flags it and fps normalization produces frames.
    let vfr = dir.path().join("vfr.mp4");
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=160x120:rate=10:duration=2",
        "-vf",
        "setpts='if(eq(N,0),0,N*N*0.01/TB)'",
        "-fps_mode",
        "vfr",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        vfr.to_str().unwrap(),
    ]);
    let vfr_asset = MediaAsset::open(&backend, &vfr).unwrap();
    assert!(vfr_asset.probe.video.as_ref().unwrap().is_vfr);
    let opts = DecodeOpts {
        target_frame_rate: Some(FrameRate::FPS_30),
    };
    for ms in [0, 400, 1200] {
        let frame = backend
            .decode_frame(&vfr_asset, tick_ms(ms), &opts)
            .unwrap();
        assert_eq!((frame.width, frame.height), (160, 120));
        assert_eq!(frame.data.len(), 160 * 120 * 4);
    }
}

#[test]
fn decodes_audio_to_48k_stereo_float_pcm() {
    let Some(backend) = backend_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let wav = make_tone_wav(dir.path());
    let asset = MediaAsset::open(&backend, &wav).unwrap();
    let range =
        TimeRange::from_start_duration(Tick::ZERO, Tick::from_millis(1000).unwrap()).unwrap();
    let audio = backend.decode_audio(&asset, range).unwrap();
    assert_eq!(audio.sample_rate, 48_000);
    assert_eq!(audio.channels, 2);
    let frames = audio.samples.len() / 2;
    assert!(
        (frames as i64 - 48_000).abs() < 200,
        "expected ~48000 frames, got {frames}"
    );
    let peak = audio
        .samples
        .iter()
        .fold(0.0f32, |acc, sample| acc.max(sample.abs()));
    assert!(peak > 0.05 && peak <= 1.0, "peak {peak}");

    // MP4 AAC audio also decodes to 48 kHz stereo.
    let base = make_base_mp4(dir.path());
    let video_asset = MediaAsset::open(&backend, &base).unwrap();
    let audio = backend
        .decode_audio(
            &video_asset,
            TimeRange::from_start_duration(Tick::ZERO, Tick::from_millis(500).unwrap()).unwrap(),
        )
        .unwrap();
    assert_eq!(audio.channels, 2);
    assert!(audio.samples.len() > 40_000);
}

#[test]
fn encodes_and_muxes_frames_with_audio() {
    let Some(backend) = backend_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("out.mp4");
    let wav = make_tone_wav(dir.path());
    let mut job = EncodeJob::new(output.clone(), 160, 120, FrameRate::FPS_30);
    job.audio_wav = Some(wav);
    let mut encoder = backend.open_encoder(&job).unwrap();
    for index in 0..30u32 {
        let color = [(index * 8) as u8, 64, (255 - index * 8) as u8, 255];
        encoder
            .write_frame(&Frame::solid(160, 120, color, Tick::ZERO))
            .unwrap();
    }
    encoder.finish().unwrap();
    let probe = backend.probe(&output).unwrap();
    assert_eq!(probe.video.as_ref().unwrap().codec, "h264");
    assert_eq!(probe.audio.as_ref().unwrap().codec, "aac");
    assert_eq!(
        (
            probe.video.as_ref().unwrap().width,
            probe.video.as_ref().unwrap().height
        ),
        (160, 120)
    );

    // One-shot encode trait method also works.
    let output2 = dir.path().join("out2.mp4");
    let mut job2 = EncodeJob::new(output2.clone(), 64, 64, FrameRate::FPS_30);
    job2.frames = vec![
        Frame::solid(64, 64, [255, 0, 0, 255], Tick::ZERO),
        Frame::solid(64, 64, [0, 255, 0, 255], Tick::ZERO),
    ];
    backend.encode(&job2).unwrap();
    assert!(output2.is_file());
}

#[test]
fn generates_content_hash_keyed_proxy_thumbnail_and_waveform() {
    let Some(backend) = backend_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let base = make_base_mp4(dir.path());
    let bundle = dir.path().join("Project.chamfer");
    std::fs::create_dir_all(&bundle).unwrap();

    let artifacts = ensure_artifacts(&bundle, &base, &backend).unwrap();
    let hash = content_hash(&base).unwrap();
    assert_eq!(artifacts.content_hash, hash);
    assert_eq!(hash.len(), 64);
    let paths = ArtifactPaths::new(&bundle);
    let proxy = artifacts.proxy.as_ref().expect("proxy");
    assert_eq!(proxy, &paths.proxy_path(&hash));
    assert!(proxy.is_file());
    let thumb = artifacts.thumbnail.as_ref().expect("thumbnail");
    assert_eq!(thumb, &paths.thumbnail_path(&hash, Tick::ZERO));
    assert!(thumb.is_file());
    assert!(std::fs::metadata(thumb).unwrap().len() > 100);
    let waveform_path = artifacts.waveform.as_ref().expect("waveform");
    assert_eq!(waveform_path, &paths.waveform_path(&hash));
    assert!(waveform_path.is_file());

    // Content hash keys identical content to the same artifact path.
    let copy = dir.path().join("copy.mp4");
    std::fs::copy(&base, &copy).unwrap();
    assert_eq!(content_hash(&copy).unwrap(), hash);

    // Proxy is 540p and all-intra.
    let probe = backend.probe(proxy).unwrap();
    assert_eq!(probe.video.as_ref().unwrap().height, 540);
    let sidecar = Sidecar::discover().unwrap();
    let output = Command::new(&sidecar.ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_frames",
            "-show_entries",
            "frame=key_frame",
            "-of",
            "csv=p=0",
            proxy.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let frames: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    assert!(!frames.is_empty());
    assert!(
        frames.iter().all(|line| line.starts_with('1')),
        "proxy not all-intra: {frames:?}"
    );

    // Waveform binary round-trips and has non-zero peaks.
    let bytes = std::fs::read(waveform_path).unwrap();
    let waveform = Waveform::from_bytes(&bytes).unwrap();
    assert_eq!(waveform.sample_rate, 48_000);
    assert!(waveform.peaks.len() > 100);
    let max_peak = waveform
        .peaks
        .iter()
        .fold(0.0f32, |acc, (min, max)| acc.max(min.abs()).max(max.abs()));
    assert!(max_peak > 0.05);
    assert!(waveform.peak_at(tick_ms(300)).is_some());

    // A second ensure call reuses existing files.
    let second = ensure_artifacts(&bundle, &base, &backend).unwrap();
    assert_eq!(second, artifacts);

    // Background generation completes on a thread.
    let bundle2 = dir.path().join("Bg.chamfer");
    std::fs::create_dir_all(&bundle2).unwrap();
    let bg_backend: Arc<dyn MediaBackend> = Arc::new(FfmpegBackend::discover().unwrap());
    let handle = spawn_artifact_generation(bundle2.clone(), base.clone(), bg_backend);
    let generated = handle.join().unwrap().unwrap();
    assert!(generated.proxy.unwrap().is_file());

    // Standalone proxy generation writes a file.
    let standalone = dir.path().join("standalone.mp4");
    generate_proxy(&sidecar.ffmpeg, &base, &standalone).unwrap();
    assert!(standalone.is_file());
}

// --- Decode service tests with a controllable fake backend ---

struct FakeBackend {
    delay_ms: u64,
    decodes: AtomicU64,
    frames: Mutex<Vec<(Tick, [u8; 4])>>,
}

impl FakeBackend {
    fn new(delay_ms: u64) -> Self {
        Self {
            delay_ms,
            decodes: AtomicU64::new(0),
            frames: Mutex::new(Vec::new()),
        }
    }

    fn decodes(&self) -> u64 {
        self.decodes.load(Ordering::SeqCst)
    }
}

impl MediaBackend for FakeBackend {
    fn probe(&self, _path: &Path) -> Result<MediaProbe, MediaError> {
        Err(MediaError::InvalidInput("fake".into()))
    }

    fn decode_frame(
        &self,
        _asset: &MediaAsset,
        source_time: Tick,
        _opts: &DecodeOpts,
    ) -> Result<Frame, MediaError> {
        self.decodes.fetch_add(1, Ordering::SeqCst);
        if self.delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(self.delay_ms));
        }
        let value = (source_time.0 % 251) as u8;
        let color = [value, value.wrapping_add(1), value.wrapping_add(2), 255];
        self.frames.lock().unwrap().push((source_time, color));
        Ok(Frame::solid(2, 2, color, source_time))
    }

    fn decode_audio(
        &self,
        _asset: &MediaAsset,
        _range: TimeRange,
    ) -> Result<AudioBuffer, MediaError> {
        Ok(AudioBuffer {
            sample_rate: 48_000,
            channels: 2,
            samples: vec![0.0; 0],
        })
    }

    fn encode(&self, _job: &EncodeJob) -> Result<(), MediaError> {
        Ok(())
    }

    fn open_encoder(&self, _job: &EncodeJob) -> Result<Box<dyn FrameEncoder>, MediaError> {
        Err(MediaError::InvalidInput("fake".into()))
    }
}

fn fake_asset() -> MediaAsset {
    let path = PathBuf::from("fake.mp4");
    let probe = chamfer_media::decode::synthetic_probe(
        &path,
        2,
        2,
        FrameRate::FPS_30,
        Tick::from_seconds(10).unwrap(),
    );
    MediaAsset { path, probe }
}

#[test]
fn frame_cache_lru_evicts_oldest_and_counts_hits() {
    let mut cache = FrameCache::new(2);
    let opts = DecodeOpts::default();
    let key = |tick: i64| FrameCacheKey::new("hash", Tick(tick), 0, &opts);
    cache.insert(
        key(1),
        Arc::new(Frame::solid(1, 1, [1, 0, 0, 255], Tick(1))),
    );
    cache.insert(
        key(2),
        Arc::new(Frame::solid(1, 1, [2, 0, 0, 255], Tick(2))),
    );
    assert_eq!(cache.len(), 2);
    // Touch key 1 so key 2 becomes the least-recently used.
    assert!(cache.get(&key(1)).is_some());
    assert_eq!(
        cache.insert(
            key(3),
            Arc::new(Frame::solid(1, 1, [3, 0, 0, 255], Tick(3)))
        ),
        1
    );
    assert!(cache.get(&key(2)).is_none());
    assert!(cache.get(&key(1)).is_some());
    assert!(cache.get(&key(3)).is_some());
}

#[test]
fn decode_service_caches_hits_and_prefetches() {
    let backend = Arc::new(FakeBackend::new(0));
    let service = DecodeService::new(backend.clone(), 2, 8);
    let asset = fake_asset();
    let opts = DecodeOpts::default();

    let first = service
        .request_frame(&asset, "hash", Tick(10), &opts)
        .unwrap();
    assert_eq!(first.pts, Tick(10));
    let decodes_after_first = backend.decodes();
    assert_eq!(decodes_after_first, 1);

    // Cache hit does not decode again.
    let second = service
        .request_frame(&asset, "hash", Tick(10), &opts)
        .unwrap();
    assert_eq!(first.data, second.data);
    assert_eq!(backend.decodes(), 1);
    let stats = service.stats();
    assert_eq!(stats.cache_hits, 1);
    assert_eq!(stats.cache_misses, 1);

    // Prefetch read-ahead populates the cache.
    service.prefetch(asset.clone(), "hash", [Tick(20), Tick(30), Tick(40)], &opts);
    service.flush();
    assert_eq!(service.cache_len(), 4);
    let decodes_after_prefetch = backend.decodes();
    for tick in [20, 30, 40] {
        service
            .request_frame(&asset, "hash", Tick(tick), &opts)
            .unwrap();
    }
    assert_eq!(backend.decodes(), decodes_after_prefetch);
    assert_eq!(service.stats().cache_hits, 4);
}

#[test]
fn decode_service_cancels_stale_seek_and_bounds_cache() {
    let backend = Arc::new(FakeBackend::new(120));
    let service = Arc::new(DecodeService::new(backend.clone(), 2, 2));
    let asset = fake_asset();
    let opts = DecodeOpts::default();
    type ResultSlot = (Tick, Result<Arc<Frame>, MediaError>);
    let results: Arc<Mutex<Vec<ResultSlot>>> = Arc::new(Mutex::new(Vec::new()));

    for tick in [10i64, 20] {
        let service_clone = Arc::clone(&service);
        let asset_clone = asset.clone();
        let opts_clone = opts.clone();
        let results_clone = Arc::clone(&results);
        service_clone.request_frame_async(
            asset_clone,
            "hash".into(),
            Tick(tick),
            opts_clone,
            move |result| {
                results_clone.lock().unwrap().push((Tick(tick), result));
            },
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    service.flush();
    let results = results.lock().unwrap();
    assert_eq!(results.len(), 2);
    let stale = results.iter().find(|(tick, _)| *tick == Tick(10)).unwrap();
    assert!(
        matches!(stale.1, Err(MediaError::Cancelled)),
        "stale seek should cancel, got {:?}",
        stale.1
    );
    let fresh = results.iter().find(|(tick, _)| *tick == Tick(20)).unwrap();
    assert!(fresh.1.is_ok());
    assert_eq!(service.cache_len(), 1);
    assert!(service.stats().cancelled >= 1);

    // Cache is bounded by capacity 2 and tracks evictions.
    let fast = DecodeService::new(Arc::new(FakeBackend::new(0)), 1, 2);
    for tick in [1i64, 2, 3] {
        fast.request_frame(&asset, "hash", Tick(tick), &opts)
            .unwrap();
    }
    assert_eq!(fast.cache_len(), 2);
    assert_eq!(fast.stats().evictions, 1);
    let stats: DecodeStats = fast.stats();
    assert_eq!(stats.decodes, 3);
    let _ = TICKS_PER_SECOND;
}

#[test]
fn encoder_choice_resolves_software_and_auto_and_rejects_missing_hardware() {
    let sidecar = Sidecar::discover().expect("ffmpeg on PATH");
    assert_eq!(
        resolve_video_encoder(&sidecar.ffmpeg, EncoderChoice::Software).unwrap(),
        "libx264"
    );
    let auto = resolve_video_encoder(&sidecar.ffmpeg, EncoderChoice::Auto).unwrap();
    assert!(matches!(
        auto.as_str(),
        "libx264" | "h264_nvenc" | "h264_qsv" | "h264_amf" | "h264_videotoolbox"
    ));
    // A bogus ffmpeg binary cannot provide a hardware encoder.
    let hardware = resolve_video_encoder(
        Path::new("definitely-not-an-ffmpeg-binary"),
        EncoderChoice::Hardware,
    );
    assert!(hardware.is_err());
    // Auto falls back to the CPU encoder when hardware probing fails.
    let fallback = resolve_video_encoder(
        Path::new("definitely-not-an-ffmpeg-binary"),
        EncoderChoice::Auto,
    )
    .unwrap();
    assert_eq!(fallback, "libx264");
}

#[test]
fn sequential_frame_stream_matches_per_frame_decode() {
    let dir = tempfile::tempdir().unwrap();
    let source = make_base_mp4(dir.path());
    let backend = FfmpegBackend::new(Sidecar::discover().expect("ffmpeg on PATH"));
    let asset = MediaAsset::open(&backend, &source).expect("probe source");
    let opts = DecodeOpts::default();
    let mut stream = backend
        .open_frame_stream(&asset, Tick::ZERO, &opts)
        .expect("open stream")
        .expect("backend supports streaming");
    for index in 0..5i64 {
        let streamed = stream
            .next_frame()
            .expect("stream next")
            .expect("stream frame");
        let source_time = FrameRate::FPS_30.frame_to_ticks(index).unwrap();
        let direct = backend
            .decode_frame(&asset, source_time, &opts)
            .expect("direct decode");
        assert_eq!(streamed.width, direct.width);
        assert_eq!(streamed.height, direct.height);
        let max_diff = streamed
            .data
            .iter()
            .zip(direct.data.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 2,
            "stream frame {index} differs from per-frame decode by {max_diff}"
        );
    }
}

#[test]
fn software_encoder_accepts_nv12_converted_frames() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("nv12.mp4");
    let backend = FfmpegBackend::new(Sidecar::discover().expect("ffmpeg on PATH"));
    let fps = FrameRate::new(10, 1).unwrap();
    let mut job = EncodeJob::new(output.clone(), 160, 90, fps);
    job.encoder = EncoderChoice::Software;
    let mut encoder = backend.open_encoder(&job).expect("open encoder");
    for index in 0..4u8 {
        let frame = Frame::solid(
            160,
            90,
            [20 + index * 40, 60, 180 - index * 20, 255],
            fps.frame_to_ticks(i64::from(index)).unwrap(),
        );
        encoder.write_frame(&frame).expect("write frame");
    }
    encoder.finish().expect("finish encode");
    let probe = backend.probe(&output).expect("probe output");
    let video = probe.video.expect("video stream");
    assert_eq!((video.width, video.height), (160, 90));
    assert_eq!(probe.duration, fps.frame_to_ticks(4).unwrap());
}
