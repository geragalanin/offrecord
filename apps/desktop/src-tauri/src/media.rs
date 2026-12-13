//! Library files for the web view: the `asset:` addresses `convertFileSrc`
//! makes for the player and the thumbnails.
//!
//! This stands in for Tauri's own handler, which sends at most 1000 KB per
//! request even when the player names the exact bytes it needs. macOS reads
//! the tables of an MP4 that way and never asks for the rest. In a call longer
//! than about an hour the table of the sound is bigger than that, so the video
//! played without sound. Here a request that names its end gets all of it.
//! Which files may be read is still up to the asset protocol scope.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use percent_encoding::percent_decode_str;
use tauri::http::{Method, Request, Response, StatusCode, header};
use tauri::path::SafePathBuf;
use tauri::utils::mime_type::MimeType;
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

/// Sent for "from here to the end", the same as Tauri does. The player asks
/// again where the answer stopped, and hours of video stay out of memory.
const OPEN_END_BYTES: u64 = 1000 * 1024;

/// Most that is sent when the request names its end. Only a guard for memory:
/// the biggest table of a ten-hour call is about 10 MB.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Handler for `asset:` requests.
pub fn serve<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let scope = ctx.app_handle().asset_protocol_scope();
    tauri::async_runtime::spawn_blocking(move || {
        responder.respond(answer(&request, |path| scope.is_allowed(path)));
    });
}

fn answer(request: &Request<Vec<u8>>, allowed: impl Fn(&Path) -> bool) -> Response<Vec<u8>> {
    let path = request.uri().path();
    let path = percent_decode_str(path.strip_prefix('/').unwrap_or(path)).decode_utf8_lossy();
    // `SafePathBuf` refuses `..`.
    let path = match SafePathBuf::new(path.as_ref().into()) {
        Ok(path) if allowed(path.as_ref()) => path,
        _ => return empty(StatusCode::FORBIDDEN),
    };
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|r| r.to_str().ok());
    read(path.as_ref(), range, request.method() == Method::HEAD).unwrap_or_else(|e| {
        tracing::error!("reading a file for the player failed: {e}");
        empty(match e.kind() {
            io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
            io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        })
    })
}

fn empty(status: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = status;
    response
}

fn read(path: &Path, range: Option<&str>, head: bool) -> io::Result<Response<Vec<u8>>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    // The type comes from the first bytes: an imported file can have any name.
    let mut first = Vec::new();
    (&mut file).take(8192).read_to_end(&mut first)?;
    let response = Response::builder().header(
        header::CONTENT_TYPE,
        MimeType::parse(&first, &path.to_string_lossy()),
    );

    let (response, start, size) = match range.map_or(Part::Whole, |r| part(r, len)) {
        Part::Whole => (response, 0, len),
        Part::Bytes { start, end } => (
            response
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}")),
            start,
            end + 1 - start,
        ),
        Part::Outside => {
            return response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                .body(Vec::new())
                .map_err(io::Error::other);
        }
    };

    let mut body = Vec::new();
    if !head {
        body.reserve_exact(usize::try_from(size).map_err(io::Error::other)?);
        file.seek(SeekFrom::Start(start))?;
        file.take(size).read_to_end(&mut body)?;
    }
    response
        .header(header::CONTENT_LENGTH, size)
        .body(body)
        .map_err(io::Error::other)
}

#[derive(Debug, PartialEq)]
enum Part {
    Whole,
    /// The first and the last byte to send.
    Bytes {
        start: u64,
        end: u64,
    },
    /// Nothing of what was asked exists.
    Outside,
}

/// What a `Range` header gets from a file of `len` bytes.
fn part(range: &str, len: u64) -> Part {
    let Some((from, to)) = range
        .trim()
        .strip_prefix("bytes=")
        .and_then(|r| r.split_once('-'))
    else {
        return Part::Whole;
    };
    let (start, end) = match (from.parse::<u64>(), to.parse::<u64>()) {
        (Ok(start), Ok(end)) if start <= end => {
            (start, end.min(start.saturating_add(MAX_BYTES - 1)))
        }
        (Ok(start), Err(_)) if to.is_empty() => (start, start.saturating_add(OPEN_END_BYTES - 1)),
        // `-500`: the last 500 bytes.
        (Err(_), Ok(count)) if from.is_empty() && count > 0 => {
            (len.saturating_sub(count.min(MAX_BYTES)), u64::MAX)
        }
        // Several parts at once, or not a range: HTTP allows the whole file.
        _ => return Part::Whole,
    };
    if start >= len {
        return Part::Outside;
    }
    Part::Bytes {
        start,
        end: end.min(len - 1),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

    use super::*;

    /// A file with a name like a meeting's folder can have, in a folder that
    /// goes away with the returned guard.
    fn file(len: usize) -> (tempfile::TempDir, PathBuf, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Созвон 1 & 2 #3 100%.mp4");
        let mut bytes = b"\0\0\0\x20ftypisom".to_vec();
        bytes.extend((bytes.len()..len).map(|i| (i % 251) as u8));
        std::fs::write(&path, &bytes).unwrap();
        (dir, path, bytes)
    }

    /// As `convertFileSrc` and the player ask for it.
    fn ask(path: &Path, range: Option<&str>) -> Response<Vec<u8>> {
        let mut request = Request::builder().uri(uri(path));
        if let Some(range) = range {
            request = request.header("Range", range);
        }
        answer(&request.body(Vec::new()).unwrap(), |_| true)
    }

    fn uri(path: &Path) -> String {
        let path = path.to_str().unwrap();
        format!(
            "asset://localhost/{}",
            utf8_percent_encode(path, NON_ALPHANUMERIC)
        )
    }

    fn header<'a>(response: &'a Response<Vec<u8>>, name: &str) -> &'a str {
        response
            .headers()
            .get(name)
            .map_or("", |v| v.to_str().unwrap())
    }

    #[test]
    fn a_part_with_an_end_is_sent_whole() {
        // The sound table of a 90-minute call, as macOS asks for it.
        let (_dir, path, bytes) = file(4_000_000);
        let response = ask(&path, Some("bytes=2291206-3846105"));
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.body().len(), 1_554_900);
        assert!(response.body()[..] == bytes[2_291_206..=3_846_105]);
        assert_eq!(
            header(&response, "content-range"),
            "bytes 2291206-3846105/4000000"
        );
        assert_eq!(header(&response, "content-length"), "1554900");
        assert_eq!(header(&response, "content-type"), "video/mp4");
    }

    #[test]
    fn an_open_end_is_sent_in_pieces() {
        let (_dir, path, bytes) = file(1_500_000);
        let first = ask(&path, Some("bytes=0-"));
        assert_eq!(first.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(header(&first, "content-range"), "bytes 0-1023999/1500000");
        let rest = ask(&path, Some("bytes=1024000-"));
        assert_eq!(
            header(&rest, "content-range"),
            "bytes 1024000-1499999/1500000"
        );
        assert!([&first.body()[..], &rest.body()[..]].concat() == bytes);
    }

    #[test]
    fn without_a_range_the_file_is_sent_whole() {
        let (_dir, path, bytes) = file(1_500_000);
        let response = ask(&path, None);
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.body()[..] == bytes[..]);

        let head = Request::builder().method("HEAD").uri(uri(&path));
        let response = answer(&head.body(Vec::new()).unwrap(), |_| true);
        assert_eq!(header(&response, "content-length"), "1500000");
        assert!(response.body().is_empty());
    }

    #[test]
    fn a_range_is_read_as_http_defines_it() {
        let bytes = |start, end| Part::Bytes { start, end };
        assert_eq!(part("bytes=0-1", 100), bytes(0, 1));
        assert_eq!(part("bytes=99-99", 100), bytes(99, 99));
        assert_eq!(part("bytes=90-500", 100), bytes(90, 99));
        assert_eq!(part("bytes=90-", 100), bytes(90, 99));
        assert_eq!(part("bytes=-10", 100), bytes(90, 99));
        assert_eq!(part("bytes=-500", 100), bytes(0, 99));

        assert_eq!(part("bytes=100-", 100), Part::Outside);
        assert_eq!(part("bytes=100-200", 100), Part::Outside);
        assert_eq!(part("bytes=0-", 0), Part::Outside);
        assert_eq!(part("bytes=-5", 0), Part::Outside);

        for other in ["bytes=0-1,5-9", "bytes=9-5", "bytes=-", "bytes=-0", "x=0-1"] {
            assert_eq!(part(other, 100), Part::Whole, "{other}");
        }

        let len = 10 * MAX_BYTES;
        assert_eq!(
            part(&format!("bytes=5-{len}"), len),
            bytes(5, MAX_BYTES + 4)
        );
        let last = part(&format!("bytes=-{len}"), len);
        assert_eq!(last, bytes(len - MAX_BYTES, len - 1));
        let end = u64::MAX;
        assert_eq!(part(&format!("bytes=7-{end}"), 100), bytes(7, 99));
        assert_eq!(part(&format!("bytes={end}-"), 100), Part::Outside);
    }

    #[test]
    fn only_allowed_files_are_read() {
        let (dir, path, _) = file(100);
        let request = |path: &Path| Request::builder().uri(uri(path)).body(Vec::new()).unwrap();
        assert_eq!(
            answer(&request(&path), |p| p != path).status(),
            StatusCode::FORBIDDEN
        );
        let around = dir.path().join("x").join("..").join("secret.mp4");
        assert_eq!(ask(&around, None).status(), StatusCode::FORBIDDEN);
        let missing = dir.path().join("missing.mp4");
        assert_eq!(ask(&missing, None).status(), StatusCode::NOT_FOUND);
    }
}
