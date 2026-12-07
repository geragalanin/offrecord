//! Native messaging framing: a 32-bit length in native byte order followed by
//! that many bytes of UTF-8 JSON.

use std::io::{self, Read, Write};

/// Chrome sends at most 64 MiB per message to the host.
pub const MAX_INCOMING: usize = 64 * 1024 * 1024;
/// Chrome accepts at most 1 MB per message from the host.
pub const MAX_OUTGOING: usize = 1024 * 1024;

/// Reads one message; `Ok(None)` on a clean end of stream.
pub fn read_message<R: Read>(r: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX_INCOMING {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message of {len} bytes exceeds the limit"),
        ));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(Some(buf))
}

pub fn write_message<W: Write>(w: &mut W, json: &[u8]) -> io::Result<()> {
    if json.len() > MAX_OUTGOING {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "outgoing message exceeds 1 MB",
        ));
    }
    w.write_all(&(json.len() as u32).to_ne_bytes())?;
    w.write_all(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut buf = Vec::new();
        write_message(&mut buf, br#"{"type":"status"}"#).unwrap();
        write_message(&mut buf, b"{}").unwrap();
        let mut r = &buf[..];
        assert_eq!(
            read_message(&mut r).unwrap().unwrap(),
            br#"{"type":"status"}"#
        );
        assert_eq!(read_message(&mut r).unwrap().unwrap(), b"{}");
        assert!(read_message(&mut r).unwrap().is_none());
    }

    #[test]
    fn rejects_oversized_length() {
        let bytes = (u32::MAX).to_ne_bytes();
        let mut r = &bytes[..];
        assert!(read_message(&mut r).is_err());
    }
}
