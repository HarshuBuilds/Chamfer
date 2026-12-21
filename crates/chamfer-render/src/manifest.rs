//! Export manifests (M6-15, ADR-021).
//!
//! Every successful export writes `export_manifest.json` next to the output.
//! The manifest records the source bundle revision, the SHA-256 of the
//! canonical rendered sequence and each referenced asset descriptor, the
//! export settings, the output size and SHA-256, and the QC summary.
//!
//! [`verify_export`] recomputes those values from the current project bundle
//! and output file without re-rendering, so a drifted timeline or a tampered
//! output is detected offline.

use crate::error::RenderError;
use crate::export::{ExportResult, ExportSettings};
use chamfer_media::EncoderChoice;
use chamfer_model::{Asset, AssetId, AssetKind, Project, Sequence};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Manifest schema version written by this build.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Manifest kind tag, checked on verify.
pub const MANIFEST_KIND: &str = "chamfer.export_manifest";
/// File name written next to every export.
pub const MANIFEST_FILE_NAME: &str = "export_manifest.json";

/// Path of the manifest written beside `output` (`export_manifest.json` in the
/// output's folder).
#[must_use]
pub fn default_manifest_path(output: &Path) -> PathBuf {
    match output.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(MANIFEST_FILE_NAME),
        _ => PathBuf::from(MANIFEST_FILE_NAME),
    }
}

/// Lowercase hex SHA-256 of `bytes`.
#[must_use]
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// Lowercase hex SHA-256 of a file, streamed in chunks.
pub fn sha256_file(path: &Path) -> Result<String, RenderError> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

/// SHA-256 of the canonical serialized rendered sequence.
pub fn timeline_hash(sequence: &Sequence) -> Result<String, RenderError> {
    let bytes = serde_json::to_vec(sequence)
        .map_err(|err| RenderError::Export(format!("cannot serialize timeline: {err}")))?;
    Ok(sha256_bytes(&bytes))
}

/// SHA-256 of the canonical serialized asset descriptor.
pub fn asset_hash(asset: &Asset) -> Result<String, RenderError> {
    let bytes = serde_json::to_vec(asset)
        .map_err(|err| RenderError::Export(format!("cannot serialize asset: {err}")))?;
    Ok(sha256_bytes(&bytes))
}

fn asset_kind_name(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Video => "video",
        AssetKind::Audio => "audio",
        AssetKind::Image => "image",
        AssetKind::Unknown => "unknown",
    }
}

fn encoder_name(choice: EncoderChoice) -> &'static str {
    match choice {
        EncoderChoice::Auto => "auto",
        EncoderChoice::Hardware => "hardware",
        EncoderChoice::Software => "software",
    }
}

fn referenced_asset_ids(sequence: &Sequence) -> Vec<AssetId> {
    let mut ids: Vec<AssetId> = sequence
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .filter_map(|clip| clip.asset_id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Manifest form of the timeline that was rendered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineManifest {
    pub hash: String,
    pub sequence_id: String,
    pub sequence_name: String,
    pub frame_rate: String,
    pub width: u32,
    pub height: u32,
    pub tracks: usize,
}

/// Manifest form of one asset referenced by the rendered sequence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetManifest {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub hash: String,
}

/// Manifest form of an export time range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestRange {
    pub start_ticks: i64,
    pub end_ticks: i64,
}

/// Manifest form of the export settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestSettings {
    pub crf: Option<u32>,
    pub range: Option<ManifestRange>,
    pub chunk_frames: Option<u64>,
    pub keep_audio_wav: bool,
    pub target_lufs: Option<f32>,
    pub true_peak_db: f32,
    pub encoder: String,
    pub renderer: String,
    pub qc: bool,
    pub qc_analyze_frames: bool,
    pub qc_analyze_audio: bool,
    pub qc_max_sampled_frames: u32,
}

/// Manifest form of the exported output file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputManifest {
    pub file: String,
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub frame_rate: String,
    pub frames: u64,
    pub duration_ticks: i64,
}

/// Manifest form of the QC report produced for the export.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QcManifest {
    pub passed: bool,
    pub errors: usize,
    pub warnings: usize,
    pub checks_run: Vec<String>,
    pub report: String,
}

/// `export_manifest.json` document (ADR-021).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportManifest {
    pub schema_version: u32,
    pub kind: String,
    pub revision: u64,
    pub timeline: TimelineManifest,
    pub assets: Vec<AssetManifest>,
    pub settings: ManifestSettings,
    pub output: OutputManifest,
    pub qc: QcManifest,
}

fn manifest_assets(
    project: &Project,
    sequence: &Sequence,
) -> Result<Vec<AssetManifest>, RenderError> {
    let mut assets = Vec::new();
    for id in referenced_asset_ids(sequence) {
        match project.asset(&id) {
            Some(asset) => assets.push(AssetManifest {
                id: id.as_str().to_owned(),
                name: asset.name.clone(),
                path: asset.path.clone(),
                kind: asset_kind_name(asset.kind).to_owned(),
                hash: asset_hash(asset)?,
            }),
            None => assets.push(AssetManifest {
                id: id.as_str().to_owned(),
                name: String::new(),
                path: String::new(),
                kind: "missing".to_owned(),
                hash: sha256_bytes(format!("missing-asset:{id}").as_bytes()),
            }),
        }
    }
    Ok(assets)
}

/// Build the manifest for a completed export.
pub fn build_export_manifest(
    project: &Project,
    sequence: &Sequence,
    settings: &ExportSettings,
    result: &ExportResult,
    renderer_name: &str,
) -> Result<ExportManifest, RenderError> {
    let output_sha256 = sha256_file(&result.output_path)?;
    let file = result
        .output_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| result.output_path.display().to_string());
    let range = settings.range.map(|range| ManifestRange {
        start_ticks: range.start.get(),
        end_ticks: range.end.get(),
    });
    Ok(ExportManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        kind: MANIFEST_KIND.to_owned(),
        revision: settings.revision,
        timeline: TimelineManifest {
            hash: timeline_hash(sequence)?,
            sequence_id: sequence.id.as_str().to_owned(),
            sequence_name: sequence.name.clone(),
            frame_rate: format!("{}/{}", sequence.frame_rate.num, sequence.frame_rate.den),
            width: sequence.resolution.width,
            height: sequence.resolution.height,
            tracks: sequence.tracks.len(),
        },
        assets: manifest_assets(project, sequence)?,
        settings: ManifestSettings {
            crf: settings.crf,
            range,
            chunk_frames: settings.chunk_frames,
            keep_audio_wav: settings.keep_audio_wav,
            target_lufs: settings.target_lufs,
            true_peak_db: settings.true_peak_db,
            encoder: encoder_name(settings.encoder).to_owned(),
            renderer: renderer_name.to_owned(),
            qc: settings.qc,
            qc_analyze_frames: settings.qc_config.analyze_frames,
            qc_analyze_audio: settings.qc_config.analyze_audio,
            qc_max_sampled_frames: settings.qc_config.max_sampled_frames,
        },
        output: OutputManifest {
            file,
            path: result.output_path.display().to_string(),
            sha256: output_sha256,
            bytes: result.bytes,
            width: result.width,
            height: result.height,
            frame_rate: format!("{}/{}", result.frame_rate.num, result.frame_rate.den),
            frames: result.frames,
            duration_ticks: result.duration_ticks.get(),
        },
        qc: QcManifest {
            passed: result.qc.passed,
            errors: result.qc.summary.errors,
            warnings: result.qc.summary.warnings,
            checks_run: result.qc.summary.checks_run.clone(),
            report: result.qc_report_path.display().to_string(),
        },
    })
}

/// Atomically write a manifest as pretty JSON with a trailing newline.
pub fn write_manifest(path: &Path, manifest: &ExportManifest) -> Result<(), RenderError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|err| RenderError::Export(format!("cannot serialize export manifest: {err}")))?;
    bytes.push(b'\n');
    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| MANIFEST_FILE_NAME.to_owned());
    let temp = path.with_file_name(format!(".{name}.{}-{seq}.tmp", std::process::id()));
    std::fs::write(&temp, &bytes)?;
    if let Err(err) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(err.into());
    }
    Ok(())
}

/// Build and write the manifest beside `output`; returns the manifest path.
pub fn write_export_manifest(
    output: &Path,
    project: &Project,
    sequence: &Sequence,
    settings: &ExportSettings,
    result: &ExportResult,
    renderer_name: &str,
) -> Result<PathBuf, RenderError> {
    let manifest = build_export_manifest(project, sequence, settings, result, renderer_name)?;
    let path = default_manifest_path(output);
    write_manifest(&path, &manifest)?;
    Ok(path)
}

/// One verification check in a [`VerifyReport`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerifyCheck {
    pub name: String,
    /// `pass`, `warn`, or `fail`.
    pub status: String,
    pub detail: String,
    #[serde(default)]
    pub expected: Option<Value>,
    #[serde(default)]
    pub actual: Option<Value>,
}

/// Result of [`verify_export`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerifyReport {
    pub ok: bool,
    pub manifest_path: String,
    pub export_path: String,
    pub schema_version: u32,
    pub exported_revision: u64,
    pub current_revision: u64,
    pub timeline_hash: String,
    pub output_sha256: Option<String>,
    pub checks: Vec<VerifyCheck>,
    pub failures: Vec<String>,
    pub warnings: Vec<String>,
}

fn check(
    name: &str,
    status: &str,
    detail: impl Into<String>,
    expected: Option<Value>,
    actual: Option<Value>,
) -> VerifyCheck {
    VerifyCheck {
        name: name.to_owned(),
        status: status.to_owned(),
        detail: detail.into(),
        expected,
        actual,
    }
}

fn asset_diff(exported: &[AssetManifest], current: &[AssetManifest]) -> Vec<String> {
    let mut diffs = Vec::new();
    for old in exported {
        match current.iter().find(|entry| entry.id == old.id) {
            None => diffs.push(format!("asset '{}' removed", old.id)),
            Some(new) if new.hash != old.hash => {
                diffs.push(format!("asset '{}' descriptor changed", old.id));
            }
            Some(new) if new.path != old.path => {
                diffs.push(format!(
                    "asset '{}' path changed ('{}' -> '{}')",
                    old.id, old.path, new.path
                ));
            }
            Some(_) => {}
        }
    }
    for new in current {
        if !exported.iter().any(|entry| entry.id == new.id) {
            diffs.push(format!("asset '{}' added", new.id));
        }
    }
    diffs
}

/// Verify an export against a project bundle without rendering.
///
/// Fails (`ok: false`) when the output file is missing, its size or SHA-256
/// differs from the manifest, the timeline hash changed, or referenced asset
/// descriptors changed. A revision that advanced while the timeline hash still
/// matches is reported as a warning, as is an export whose QC did not pass.
pub fn verify_export(
    manifest_path: &Path,
    project: &Project,
    sequence: &Sequence,
    current_revision: u64,
    export_override: Option<&Path>,
) -> Result<VerifyReport, RenderError> {
    let text = std::fs::read_to_string(manifest_path).map_err(|err| {
        RenderError::Export(format!(
            "cannot read export manifest '{}': {err}",
            manifest_path.display()
        ))
    })?;
    let manifest: ExportManifest = serde_json::from_str(&text).map_err(|err| {
        RenderError::Export(format!(
            "invalid export manifest '{}': {err}",
            manifest_path.display()
        ))
    })?;
    if manifest.schema_version != MANIFEST_SCHEMA_VERSION || manifest.kind != MANIFEST_KIND {
        return Err(RenderError::Export(format!(
            "unsupported export manifest '{}' (schema_version {}, kind '{}')",
            manifest_path.display(),
            manifest.schema_version,
            manifest.kind
        )));
    }
    let export_path = match export_override {
        Some(path) => path.to_path_buf(),
        None => {
            let parent = manifest_path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            parent.join(&manifest.output.file)
        }
    };
    let mut checks: Vec<VerifyCheck> = Vec::new();

    // Output file integrity.
    let mut actual_sha: Option<String> = None;
    match std::fs::metadata(&export_path) {
        Ok(meta) if meta.is_file() => {
            checks.push(check(
                "output_exists",
                "pass",
                format!("output exists at {}", export_path.display()),
                Some(json!(manifest.output.file)),
                Some(json!(export_path.display().to_string())),
            ));
            let size_ok = meta.len() == manifest.output.bytes;
            checks.push(check(
                "output_bytes",
                if size_ok { "pass" } else { "fail" },
                if size_ok {
                    format!("output size matches ({} bytes)", meta.len())
                } else {
                    format!(
                        "output size changed (expected {} bytes, found {})",
                        manifest.output.bytes,
                        meta.len()
                    )
                },
                Some(json!(manifest.output.bytes)),
                Some(json!(meta.len())),
            ));
            match sha256_file(&export_path) {
                Ok(sha) => {
                    let sha_ok = sha == manifest.output.sha256;
                    checks.push(check(
                        "output_sha256",
                        if sha_ok { "pass" } else { "fail" },
                        if sha_ok {
                            format!("output SHA-256 matches ({sha})")
                        } else {
                            format!(
                                "output SHA-256 changed (expected {}, found {sha})",
                                manifest.output.sha256
                            )
                        },
                        Some(json!(manifest.output.sha256)),
                        Some(json!(sha)),
                    ));
                    actual_sha = Some(sha);
                }
                Err(err) => checks.push(check(
                    "output_sha256",
                    "fail",
                    format!("cannot hash output '{}': {err}", export_path.display()),
                    Some(json!(manifest.output.sha256)),
                    None,
                )),
            }
        }
        Ok(_) => {
            let detail = format!("output '{}' is not a file", export_path.display());
            for name in ["output_exists", "output_bytes", "output_sha256"] {
                checks.push(check(
                    name,
                    "fail",
                    detail.clone(),
                    match name {
                        "output_bytes" => Some(json!(manifest.output.bytes)),
                        "output_sha256" => Some(json!(manifest.output.sha256)),
                        _ => Some(json!(manifest.output.file)),
                    },
                    None,
                ));
            }
        }
        Err(err) => {
            let detail = format!("output '{}' is missing: {err}", export_path.display());
            for name in ["output_exists", "output_bytes", "output_sha256"] {
                checks.push(check(
                    name,
                    "fail",
                    detail.clone(),
                    match name {
                        "output_bytes" => Some(json!(manifest.output.bytes)),
                        "output_sha256" => Some(json!(manifest.output.sha256)),
                        _ => Some(json!(manifest.output.file)),
                    },
                    None,
                ));
            }
        }
    }

    // Timeline hash.
    let current_timeline = timeline_hash(sequence)?;
    let timeline_ok = current_timeline == manifest.timeline.hash;
    checks.push(check(
        "timeline_hash",
        if timeline_ok { "pass" } else { "fail" },
        if timeline_ok {
            "timeline matches the manifest".to_owned()
        } else {
            format!(
                "timeline changed since export (exported at revision {})",
                manifest.revision
            )
        },
        Some(json!(manifest.timeline.hash)),
        Some(json!(current_timeline.clone())),
    ));

    // Revision (informational when the timeline hash still matches).
    let revision_ok = current_revision == manifest.revision;
    checks.push(check(
        "revision",
        if revision_ok { "pass" } else { "warn" },
        if revision_ok {
            format!("bundle revision matches ({} revision)", manifest.revision)
        } else if timeline_ok {
            format!(
                "bundle revision advanced ({} -> {}), timeline hash still matches",
                manifest.revision, current_revision
            )
        } else {
            format!(
                "bundle revision changed ({} -> {})",
                manifest.revision, current_revision
            )
        },
        Some(json!(manifest.revision)),
        Some(json!(current_revision)),
    ));

    // Asset descriptor hashes.
    let current_assets = manifest_assets(project, sequence)?;
    let diffs = asset_diff(&manifest.assets, &current_assets);
    let assets_ok = diffs.is_empty();
    checks.push(check(
        "assets",
        if assets_ok { "pass" } else { "fail" },
        if assets_ok {
            format!(
                "{} referenced asset(s) match the manifest",
                current_assets.len()
            )
        } else {
            diffs.join("; ")
        },
        Some(json!(manifest.assets)),
        Some(json!(current_assets)),
    ));

    // QC summary recorded in the manifest.
    checks.push(check(
        "qc",
        if manifest.qc.passed { "pass" } else { "warn" },
        if manifest.qc.passed {
            format!(
                "QC passed ({} error(s), {} warning(s)) -> {}",
                manifest.qc.errors, manifest.qc.warnings, manifest.qc.report
            )
        } else {
            format!(
                "QC reported {} error(s), {} warning(s) at export time -> {}",
                manifest.qc.errors, manifest.qc.warnings, manifest.qc.report
            )
        },
        Some(json!(manifest.qc.passed)),
        Some(json!(manifest.qc.passed)),
    ));

    let failures: Vec<String> = checks
        .iter()
        .filter(|check| check.status == "fail")
        .map(|check| check.name.clone())
        .collect();
    let warnings: Vec<String> = checks
        .iter()
        .filter(|check| check.status == "warn")
        .map(|check| check.name.clone())
        .collect();
    Ok(VerifyReport {
        ok: failures.is_empty(),
        manifest_path: manifest_path.display().to_string(),
        export_path: export_path.display().to_string(),
        schema_version: manifest.schema_version,
        exported_revision: manifest.revision,
        current_revision,
        timeline_hash: manifest.timeline.hash,
        output_sha256: actual_sha,
        checks,
        failures,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chamfer_model::{Clip, ClipId};
    use chamfer_time::Tick;
    use std::error::Error;

    fn project_with_asset() -> Project {
        let mut project = Project::new("Manifest Demo");
        let asset = Asset::new(AssetId::new("asset-1"), "Clip", "media/clip.mp4");
        project.assets.push(asset);
        let sequence = project.sequences.first_mut().expect("default sequence");
        let track = sequence
            .tracks
            .iter_mut()
            .find(|track| track.kind == chamfer_model::TrackKind::Video)
            .expect("video track");
        let mut clip = Clip::new(
            ClipId::new("c1"),
            "Clip",
            Tick::ZERO,
            Tick::new(254_016_000_000),
        );
        clip.asset_id = Some(AssetId::new("asset-1"));
        track.clips.push(clip);
        project
    }

    fn sample_manifest(project: &Project, output: &Path) -> ExportManifest {
        let sequence = project.sequence().expect("sequence");
        let bytes = std::fs::metadata(output).expect("metadata").len();
        let sha = sha256_file(output).expect("sha");
        ExportManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            kind: MANIFEST_KIND.to_owned(),
            revision: 7,
            timeline: TimelineManifest {
                hash: timeline_hash(sequence).expect("timeline hash"),
                sequence_id: sequence.id.as_str().to_owned(),
                sequence_name: sequence.name.clone(),
                frame_rate: format!("{}/{}", sequence.frame_rate.num, sequence.frame_rate.den),
                width: sequence.resolution.width,
                height: sequence.resolution.height,
                tracks: sequence.tracks.len(),
            },
            assets: manifest_assets(project, sequence).expect("assets"),
            settings: ManifestSettings {
                crf: Some(20),
                range: None,
                chunk_frames: None,
                keep_audio_wav: false,
                target_lufs: None,
                true_peak_db: -1.0,
                encoder: "auto".to_owned(),
                renderer: "cpu".to_owned(),
                qc: true,
                qc_analyze_frames: true,
                qc_analyze_audio: true,
                qc_max_sampled_frames: 12,
            },
            output: OutputManifest {
                file: "out.mp4".to_owned(),
                path: output.display().to_string(),
                sha256: sha,
                bytes,
                width: sequence.resolution.width,
                height: sequence.resolution.height,
                frame_rate: format!("{}/{}", sequence.frame_rate.num, sequence.frame_rate.den),
                frames: 10,
                duration_ticks: 254_016_000_000,
            },
            qc: QcManifest {
                passed: true,
                errors: 0,
                warnings: 0,
                checks_run: vec!["timeline".to_owned()],
                report: "qc_report.json".to_owned(),
            },
        }
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("data.bin");
        std::fs::write(&path, b"abc").expect("write");
        assert_eq!(sha256_file(&path).expect("file sha"), sha256_bytes(b"abc"));
    }

    #[test]
    fn timeline_and_asset_hashes_track_content() {
        let project = project_with_asset();
        let sequence = project.sequence().expect("sequence");
        let baseline = timeline_hash(sequence).expect("hash");
        assert_eq!(baseline.len(), 64);
        assert_eq!(
            timeline_hash(sequence).expect("hash again"),
            baseline,
            "timeline hash must be deterministic"
        );
        let mut changed = sequence.clone();
        changed.tracks[0].clips[0].duration = Tick::new(127_008_000_000);
        assert_ne!(timeline_hash(&changed).expect("hash"), baseline);

        let assets = manifest_assets(&project, sequence).expect("assets");
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].id, "asset-1");
        assert_eq!(assets[0].kind, "unknown");
        let original = project.asset(&AssetId::new("asset-1")).expect("asset");
        let mut altered = original.clone();
        altered.path = "media/other.mp4".to_owned();
        assert_ne!(
            asset_hash(original).expect("hash"),
            asset_hash(&altered).expect("hash")
        );
    }

    #[test]
    fn manifest_roundtrip_verify_detects_tamper_and_timeline_change() -> Result<(), Box<dyn Error>>
    {
        let dir = tempfile::tempdir()?;
        let project = project_with_asset();
        let output = dir.path().join("out.mp4");
        std::fs::write(&output, b"exported-bytes")?;
        let manifest_path = default_manifest_path(&output);
        assert_eq!(manifest_path, dir.path().join(MANIFEST_FILE_NAME));
        let manifest = sample_manifest(&project, &output);
        write_manifest(&manifest_path, &manifest)?;
        let text = std::fs::read_to_string(&manifest_path)?;
        assert!(text.ends_with('\n'));
        let parsed: ExportManifest = serde_json::from_str(&text)?;
        assert_eq!(parsed, manifest);
        assert!(text.contains("\"kind\": \"chamfer.export_manifest\""));
        assert!(text.contains("\"sha256\""));

        let sequence = project.sequence().expect("sequence").clone();
        let report = verify_export(&manifest_path, &project, &sequence, 7, None)?;
        assert!(report.ok, "clean export must verify: {report:?}");
        assert!(report.failures.is_empty());
        assert!(report.warnings.is_empty());
        assert_eq!(
            report.output_sha256.as_deref(),
            Some(manifest.output.sha256.as_str())
        );
        let names: Vec<&str> = report
            .checks
            .iter()
            .map(|check| check.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "output_exists",
                "output_bytes",
                "output_sha256",
                "timeline_hash",
                "revision",
                "assets",
                "qc"
            ]
        );
        assert!(report.checks.iter().all(|check| check.status == "pass"));

        // A revision bump without a timeline edit stays OK with a warning.
        let bumped = verify_export(&manifest_path, &project, &sequence, 8, None)?;
        assert!(bumped.ok, "revision-only change must stay ok: {bumped:?}");
        assert_eq!(bumped.warnings, vec!["revision".to_owned()]);

        // Explicit output path override behaves the same.
        let explicit = verify_export(&manifest_path, &project, &sequence, 7, Some(&output))?;
        assert!(explicit.ok);

        // Tampering with the output fails size and/or hash checks.
        std::fs::write(&output, b"exported-bytes-plus-tamper")?;
        let tampered = verify_export(&manifest_path, &project, &sequence, 7, None)?;
        assert!(!tampered.ok);
        assert!(tampered.failures.contains(&"output_sha256".to_owned()));
        assert!(tampered.failures.contains(&"output_bytes".to_owned()));
        let sha_check = tampered
            .checks
            .iter()
            .find(|check| check.name == "output_sha256")
            .expect("sha check");
        assert_eq!(sha_check.status, "fail");
        assert!(sha_check.detail.contains("output SHA-256 changed"));

        // Restore the same length but different content: only the hash fails.
        std::fs::write(&output, b"EXPORTED-BYTES")?;
        let same_size = verify_export(&manifest_path, &project, &sequence, 7, None)?;
        assert!(!same_size.ok);
        assert_eq!(same_size.failures, vec!["output_sha256".to_owned()]);

        // Missing output is detected.
        std::fs::remove_file(&output)?;
        let missing = verify_export(&manifest_path, &project, &sequence, 7, None)?;
        assert!(!missing.ok);
        assert!(missing.failures.contains(&"output_exists".to_owned()));
        assert!(missing.output_sha256.is_none());

        // Restore, then mutate the timeline: hash and revision checks fail/warn.
        std::fs::write(&output, b"exported-bytes")?;
        let mut changed = project.clone();
        changed.sequences[0].tracks[0].clips[0].duration = Tick::new(127_008_000_000);
        let changed_sequence = changed.sequence().expect("sequence").clone();
        let drifted = verify_export(&manifest_path, &changed, &changed_sequence, 8, None)?;
        assert!(!drifted.ok);
        assert!(drifted.failures.contains(&"timeline_hash".to_owned()));
        let timeline_check = drifted
            .checks
            .iter()
            .find(|check| check.name == "timeline_hash")
            .expect("timeline check");
        assert!(timeline_check
            .detail
            .contains("timeline changed since export"));
        assert_eq!(drifted.warnings, vec!["revision".to_owned()]);

        // Changing a referenced asset descriptor is detected too.
        let mut relinked = project.clone();
        relinked.assets[0].path = "media/moved.mp4".to_owned();
        let relinked_sequence = relinked.sequence().expect("sequence").clone();
        let relinked_report =
            verify_export(&manifest_path, &relinked, &relinked_sequence, 7, None)?;
        assert!(!relinked_report.ok);
        assert!(relinked_report.failures.contains(&"assets".to_owned()));
        let assets_check = relinked_report
            .checks
            .iter()
            .find(|check| check.name == "assets")
            .expect("assets check");
        assert!(assets_check.detail.contains("descriptor changed"));

        // A malformed or unsupported manifest is a hard error.
        std::fs::write(&manifest_path, "{not json")?;
        let invalid = verify_export(&manifest_path, &project, &sequence, 7, None);
        assert!(matches!(invalid, Err(RenderError::Export(_))));
        let mut wrong_schema = manifest.clone();
        wrong_schema.schema_version = 99;
        write_manifest(&manifest_path, &wrong_schema)?;
        let unsupported = verify_export(&manifest_path, &project, &sequence, 7, None);
        assert!(unsupported.is_err());
        Ok(())
    }
}
