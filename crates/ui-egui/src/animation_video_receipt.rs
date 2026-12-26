//! Optional file identity for the native output list. Read the finished
//! staging file before any destination in the group becomes visible.
use super::Result;
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileReceipt {
    pub(crate) bytes: u64,
    pub(crate) sha256: [u8; 32],
}

const BLOCK: usize = 64 * 1024;

pub(super) fn measure(mut reader: impl Read, expected: u64, mut checkpoint: impl FnMut() -> Result<()>) -> Result<FileReceipt> {
    let mut buffer = vec![0; BLOCK];
    let mut hash = Sha256::new();
    let mut remaining = expected;
    loop {
        checkpoint()?;
        let n = match reader.read(&mut buffer) {
            Ok(0) if remaining == 0 && expected != 0 => break,
            Ok(n) if n != 0 && n as u64 <= remaining => n,
            Ok(_) => return Err("The encoded video changed size or is empty.".into()),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Could not read the encoded video: {e}")),
        };
        hash.update(&buffer[..n]);
        remaining -= n as u64;
    }
    Ok(FileReceipt { bytes: expected, sha256: hash.finalize().into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn video_receipt_checks_the_whole_file_and_detects_size_changes() {
        let data = vec![0x51; 2 * BLOCK + 17];
        let size = data.len() as u64;
        let result = measure(data.as_slice(), size, || Ok(())).unwrap();
        assert_eq!(result, FileReceipt { bytes: size, sha256: Sha256::digest(&data).into() });
        for wrong in [size - 1, size + 1, u64::MAX] {
            assert!(measure(data.as_slice(), wrong, || Ok(())).is_err());
        }
        assert!(measure(&[][..], 0, || Ok(())).is_err());
    }

    #[test]
    fn video_receipt_cancellation_stops_before_reading_the_next_block() {
        let mut reader = Cursor::new(vec![0; 3 * BLOCK]);
        let mut checks = 0;
        let result = measure(&mut reader, 3 * BLOCK as u64, || {
            checks += 1;
            if checks == 1 { Ok(()) } else { Err("stopped".into()) }
        });
        assert_eq!(result.unwrap_err(), "stopped");
        assert_eq!(reader.position(), BLOCK as u64);
    }
}
