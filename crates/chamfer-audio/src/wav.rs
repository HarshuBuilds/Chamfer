//! 32-bit float WAV encoding and decoding for offline mixes.

use crate::error::AudioError;
use chamfer_media::AudioBuffer;
use std::path::Path;

/// Encode an [`AudioBuffer`] as a 32-bit IEEE-float WAV file.
pub fn encode_wav_f32(buffer: &AudioBuffer) -> Result<Vec<u8>, AudioError> {
    if buffer.channels == 0 {
        return Err(AudioError::Mix("buffer has zero channels".into()));
    }
    let channels = u32::from(buffer.channels);
    let data_bytes = buffer
        .samples
        .len()
        .checked_mul(4)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| AudioError::Mix("WAV data exceeds 4 GiB".into()))?;
    let riff_size = 36u32
        .checked_add(data_bytes)
        .ok_or_else(|| AudioError::Mix("WAV size overflow".into()))?;
    let mut out = Vec::with_capacity(riff_size as usize + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    out.extend_from_slice(&(buffer.channels).to_le_bytes());
    out.extend_from_slice(&buffer.sample_rate.to_le_bytes());
    let byte_rate = buffer
        .sample_rate
        .checked_mul(channels)
        .and_then(|value| value.checked_mul(4))
        .ok_or_else(|| AudioError::Mix("WAV byte rate overflow".into()))?;
    out.extend_from_slice(&byte_rate.to_le_bytes());
    let block_align = buffer
        .channels
        .checked_mul(4)
        .ok_or_else(|| AudioError::Mix("WAV block align overflow".into()))?;
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for sample in &buffer.samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

/// Write an [`AudioBuffer`] as a float WAV file, creating parent folders.
pub fn write_wav_f32(path: &Path, buffer: &AudioBuffer) -> Result<(), AudioError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(path, encode_wav_f32(buffer)?)?;
    Ok(())
}

/// Read a float32 or PCM16 WAV file into an [`AudioBuffer`].
pub fn read_wav(path: &Path) -> Result<AudioBuffer, AudioError> {
    let bytes = std::fs::read(path)?;
    decode_wav(&bytes)
}

/// Decode a WAV byte stream (IEEE float32 or PCM16) into an [`AudioBuffer`].
pub fn decode_wav(bytes: &[u8]) -> Result<AudioBuffer, AudioError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(AudioError::InvalidWav("missing RIFF/WAVE header".into()));
    }
    let mut offset = 12usize;
    let mut format: Option<(u16, u16, u32, u16)> = None; // tag, channels, rate, bits
    let mut data: Option<&[u8]> = None;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| AudioError::InvalidWav("truncated chunk size".into()))?,
        ) as usize;
        let start = offset + 8;
        let end = start
            .checked_add(size)
            .ok_or_else(|| AudioError::InvalidWav("chunk size overflow".into()))?;
        if end > bytes.len() {
            return Err(AudioError::InvalidWav("chunk extends past end".into()));
        }
        match id {
            b"fmt " => {
                if size < 16 {
                    return Err(AudioError::InvalidWav("fmt chunk too short".into()));
                }
                let chunk = &bytes[start..end];
                let tag = u16::from_le_bytes([chunk[0], chunk[1]]);
                let channels = u16::from_le_bytes([chunk[2], chunk[3]]);
                let rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                let bits = u16::from_le_bytes([chunk[14], chunk[15]]);
                format = Some((tag, channels, rate, bits));
            }
            b"data" => data = Some(&bytes[start..end]),
            _ => {}
        }
        offset = end + (size & 1);
    }
    let (tag, channels, sample_rate, bits) =
        format.ok_or_else(|| AudioError::InvalidWav("missing fmt chunk".into()))?;
    let data = data.ok_or_else(|| AudioError::InvalidWav("missing data chunk".into()))?;
    if channels == 0 || sample_rate == 0 {
        return Err(AudioError::InvalidWav(
            "zero channels or sample rate".into(),
        ));
    }
    let bytes_per_sample = match (tag, bits) {
        (3, 32) => 4usize,
        (1, 16) => 2usize,
        other => {
            return Err(AudioError::InvalidWav(format!(
                "unsupported WAV format tag {} bits {}",
                other.0, other.1
            )))
        }
    };
    let frame_bytes = bytes_per_sample * usize::from(channels);
    if data.len() % frame_bytes != 0 {
        return Err(AudioError::InvalidWav(
            "data size is not a whole number of frames".into(),
        ));
    }
    let samples = match (tag, bits) {
        (3, 32) => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk))
            .collect(),
        _ => data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| f32::from(i16::from_le_bytes(*chunk)) / 32768.0)
            .collect(),
    };
    Ok(AudioBuffer {
        sample_rate,
        channels,
        samples,
    })
}
