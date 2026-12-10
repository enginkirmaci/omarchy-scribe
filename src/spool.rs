//! A WAV take that survives a failed session.

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::audio::{CHANNELS, SAMPLE_RATE};

const HEADER_BYTES: u64 = 44;
const MAX_DATA_BYTES: u64 = u32::MAX as u64 - 36;

#[derive(Debug, Error)]
pub enum SpoolError {
    #[error("cannot create the recordings directory: {0}")]
    Directory(String),
    #[error("cannot create the spool file: {0}")]
    Create(String),
    #[error("cannot write the spool: {0}")]
    Write(String),
    #[error("the recording is too large for a WAV file")]
    TooLarge,
}

pub struct Spool {
    path: PathBuf,
    file: Option<File>,
    data_bytes: u64,
    finished: bool,
}

impl Spool {
    pub fn create(dir: &Path) -> Result<Self, SpoolError> {
        create_private_dir(dir)?;
        let path = unique_path(dir);
        let mut file = open_private(&path)?;
        file.write_all(&header(0))
            .map_err(|error| SpoolError::Create(error.to_string()))?;
        Ok(Self {
            path,
            file: Some(file),
            data_bytes: 0,
            finished: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&mut self, samples: &[i16]) -> Result<(), SpoolError> {
        let bytes = samples.len().checked_mul(2).ok_or(SpoolError::TooLarge)? as u64;
        if self.data_bytes + bytes > MAX_DATA_BYTES {
            return Err(SpoolError::TooLarge);
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| SpoolError::Write("spool already finished".to_string()))?;
        let mut encoded = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            encoded.extend_from_slice(&sample.to_le_bytes());
        }
        file.write_all(&encoded)
            .map_err(|error| SpoolError::Write(error.to_string()))?;
        self.data_bytes += bytes;
        Ok(())
    }

    pub fn finish(mut self) -> Result<PathBuf, SpoolError> {
        self.finalise()?;
        Ok(self.path.clone())
    }

    fn finalise(&mut self) -> Result<(), SpoolError> {
        if self.finished {
            return Ok(());
        }
        let Some(mut file) = self.file.take() else {
            return Ok(());
        };
        file.seek(SeekFrom::Start(0))
            .map_err(|error| SpoolError::Write(error.to_string()))?;
        file.write_all(&header(self.data_bytes))
            .map_err(|error| SpoolError::Write(error.to_string()))?;
        file.sync_all()
            .map_err(|error| SpoolError::Write(error.to_string()))?;
        self.finished = true;
        Ok(())
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        let _ = self.finalise();
    }
}

fn create_private_dir(dir: &Path) -> Result<(), SpoolError> {
    fs::create_dir_all(dir).map_err(|error| SpoolError::Directory(error.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|error| SpoolError::Directory(error.to_string()))?;
    }
    Ok(())
}

fn open_private(path: &Path) -> Result<File, SpoolError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(|error| SpoolError::Create(error.to_string()))
}

fn unique_path(dir: &Path) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let pid = std::process::id();
    for attempt in 0..1000 {
        let name = if attempt == 0 {
            format!("take-{stamp}-{pid}.wav")
        } else {
            format!("take-{stamp}-{pid}-{attempt}.wav")
        };
        let path = dir.join(name);
        if !path.exists() {
            return path;
        }
    }
    dir.join(format!("take-{stamp}-{pid}-overflow.wav"))
}

fn header(data_bytes: u64) -> Vec<u8> {
    let data_bytes = data_bytes.min(MAX_DATA_BYTES) as u32;
    let mut header = Vec::with_capacity(HEADER_BYTES as usize);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    header.extend_from_slice(b"WAVE");
    header.extend_from_slice(b"fmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&CHANNELS.to_le_bytes());
    header.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    let byte_rate = SAMPLE_RATE * u32::from(CHANNELS) * 2;
    header.extend_from_slice(&byte_rate.to_le_bytes());
    header.extend_from_slice(&(CHANNELS * 2).to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_bytes.to_le_bytes());
    header
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    use tempfile::TempDir;

    fn u32_at(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
    }

    fn u16_at(bytes: &[u8], offset: usize) -> u16 {
        u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
    }

    #[test]
    fn wav_is_16khz_mono_16bit_and_private() {
        let dir = TempDir::new().unwrap();
        let recordings = dir.path().join("recordings");
        let mut spool = Spool::create(&recordings).unwrap();
        spool.write(&[1, -2, 300]).unwrap();
        let path = spool.finish().unwrap();

        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        assert_eq!(u32_at(&bytes, 16), 16);
        assert_eq!(u16_at(&bytes, 20), 1);
        assert_eq!(u16_at(&bytes, 22), CHANNELS);
        assert_eq!(u32_at(&bytes, 24), SAMPLE_RATE);
        assert_eq!(u16_at(&bytes, 34), 16);
        assert_eq!(&bytes[36..40], b"data");
        assert_eq!(u32_at(&bytes, 40), 6);
        assert_eq!(bytes.len(), 44 + 6);

        let samples: Vec<i16> = bytes[44..]
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(samples, vec![1, -2, 300]);

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&recordings).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn dropping_an_unfinished_spool_still_patches_the_header() {
        let dir = TempDir::new().unwrap();
        let mut spool = Spool::create(dir.path()).unwrap();
        spool.write(&[7, 8]).unwrap();
        let path = spool.path().to_path_buf();
        drop(spool);

        let bytes = fs::read(path).unwrap();
        assert_eq!(u32_at(&bytes, 40), 4);
        assert_eq!(&bytes[44..], &[7, 0, 8, 0]);
    }
}
