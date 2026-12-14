//! Library files for the web view: the `asset:` addresses `convertFileSrc`
//! makes for the player and the thumbnails.
//!
//! This stands in for Tauri's own handler, which sends at most 1000 KB per
//! request even when the player names the exact bytes it needs. macOS reads
//! the tables of an MP4 that way and never asks for the rest. In a call longer
//! than about an hour the table of the sound is bigger than that, so the video
//! played without sound, and a long audio file did not open at all. Here a
//! request that names its end gets all of it, however long: the WebM player of
//! macOS takes the end of an answer for the end of the recording. Which files
//! may be read is still up to the asset protocol scope.
//!
//! Tauri trusts a page from a scheme the app registers like the app itself and
//! lets it call every command. So nothing here may work as a page: the library
//! holds text from outside, such as the names people join a call with. Files
//! other than sound, video and pictures have no type a web view shows, and
//! `Content-Security-Policy: sandbox` stops scripts in whatever it opens.
//! There is no `Access-Control-Allow-Origin` either: the player and thumbnails
//! do without it, `fetch` and Web Audio on these files would need it.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use percent_encoding::percent_decode_str;
use tauri::http::{Method, Request, Response, StatusCode, header};
use tauri::path::SafePathBuf;
use tauri::utils::mime_type::MimeType;
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

/// Sent for "from here to the end", the same as Tauri does. Chromium, which
/// asks this way, asks again where the answer stopped, and hours of video stay
/// out of memory.
const OPEN_END_BYTES: u64 = 1000 * 1024;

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
        _ => {
            tracing::warn!(file = %path, "the web view asked for a file outside the library");
            return empty(StatusCode::FORBIDDEN);
        }
    };
    // HTTP defines ranges for GET only.
    let range = (request.method() == Method::GET)
        .then(|| request.headers().get(header::RANGE)?.to_str().ok())
        .flatten();
    read(path.as_ref(), range, request.method() == Method::HEAD).unwrap_or_else(|e| {
        tracing::warn!(file = %path.display(), "not read for the web view: {e}");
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
    let mut first = Vec::new();
    (&mut file).take(8192).read_to_end(&mut first)?;
    let response = Response::builder()
        .header(header::CONTENT_TYPE, media_type(&first, path))
        .header(header::CONTENT_SECURITY_POLICY, "sandbox");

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

/// The type of a sound, a video or a picture, from its first bytes; an imported
/// file can have any name. Anything else, and SVG, which can hold scripts, gets
/// the type of unknown data. Players that find such a file still try it by its
/// name (3GP).
fn media_type(first: &[u8], path: &Path) -> String {
    let found = MimeType::parse(first, &path.to_string_lossy());
    let is_media = ["audio/", "video/", "image/"]
        .iter()
        .any(|kind| found.starts_with(kind));
    if is_media && !found.starts_with("image/svg") {
        found
    } else {
        "application/octet-stream".into()
    }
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
        (Ok(start), Ok(end)) if start <= end => (start, end),
        (Ok(start), Err(_)) if to.is_empty() => (start, start.saturating_add(OPEN_END_BYTES - 1)),
        // `-500`: the last 500 bytes.
        (Err(_), Ok(count)) if from.is_empty() => (len.saturating_sub(count), u64::MAX),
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

        let head = Request::builder()
            .method("HEAD")
            .header("Range", "bytes=0-9");
        let head = head.uri(uri(&path)).body(Vec::new()).unwrap();
        let response = answer(&head, |_| true);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(header(&response, "content-length"), "1500000");
        assert!(response.body().is_empty());
    }

    #[test]
    fn a_part_past_the_end_is_refused_with_the_length() {
        let (_dir, path, _) = file(100);
        let response = ask(&path, Some("bytes=100-"));
        assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(header(&response, "content-range"), "bytes */100");
        assert!(response.body().is_empty());
    }

    #[test]
    fn nothing_in_the_library_opens_as_a_page() {
        let dir = tempfile::tempdir().unwrap();
        let ask_for = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            let response = ask(&path, None);
            assert_eq!(header(&response, "content-security-policy"), "sandbox");
            header(&response, "content-type").to_string()
        };
        // A name someone joined the call with.
        let page = b"# Call\n\n<script>alert(1)</script>";
        for name in [
            "transcript.md",
            "timeline.jsonl",
            "meeting.json",
            "page.html",
            "notes.txt",
            "icon.svg",
            "no extension",
            "video.mp4.md",
        ] {
            assert_eq!(ask_for(name, page), "application/octet-stream", "{name}");
        }
        // The content decides, not the name.
        let jpeg = [0xff, 0xd8, 0xff, 0xe0];
        assert_eq!(ask_for("thumbnail.bak", &jpeg), "image/jpeg");
        let mut webm = b"\x1a\x45\xdf\xa3\x8b\x42\x82\x84webm".to_vec();
        webm.resize(300, 0);
        assert_eq!(ask_for("Recording", &webm), "video/webm");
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
        assert_eq!(part("bytes=-0", 100), Part::Outside);

        for other in ["bytes=0-1,5-9", "bytes=9-5", "bytes=-", "x=0-1"] {
            assert_eq!(part(other, 100), Part::Whole, "{other}");
        }

        // The WebM player of macOS names the length as the last byte.
        let len = 3_000_000_000;
        assert_eq!(
            part(&format!("bytes=1024000-{len}"), len),
            bytes(1_024_000, len - 1)
        );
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
