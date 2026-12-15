//! Points in time, on top of `jiff`.
//!
//! Files on people's disks (`meeting.json`, the staging folder, the usage
//! log) hold RFC 3339 times that chrono wrote before Offrecord moved to jiff:
//! UTC with `Z`, and a fraction of 3, 6 or 9 digits when the time has one.
//! [`to_rfc3339`] writes exactly that, not jiff's own shortest fraction, so an
//! older Offrecord reads what this one writes, and anything that compares
//! these strings meets one format, old values and new alike. [`parse`]
//! reads any RFC 3339 time, `+00:00` and other offsets included, and what
//! chrono wrote for years jiff can't hold.
//!
//! Local time is the system time zone ([`system_zone`]). Code that depends on
//! it takes a [`ZonedDateTime`] or a [`TimeZone`], so tests can give it a
//! zone with daylight saving time.

use std::borrow::Cow;
use std::fmt;

use jiff::fmt::temporal::DateTimePrinter;
pub use jiff::tz::TimeZone;
pub use jiff::{SignedDuration, Timestamp, ZonedDateTime};

/// Milliseconds since 1970 now, for files and messages that count time that
/// way.
pub fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// The system time zone as it is now, found as chrono found it before.
/// jiff keeps the zone it found for five minutes, but a laptop changes zones
/// on arrival and chrono saw that within a second: a recording saved then is
/// named by the new zone's clock. And where jiff takes UTC, chrono ignored
/// `TZ` on Windows and took the system's zone when `TZ` named none.
pub fn system_zone() -> TimeZone {
    jiff::tz::reset_system_time_zone_cache();
    #[cfg(windows)]
    let zone = TimeZone::try_system_with_tz_env(None);
    #[cfg(not(windows))]
    let zone = TimeZone::try_system().or_else(|_| TimeZone::try_system_with_tz_env(None));
    zone.unwrap_or(TimeZone::UTC)
}

/// `t` in the system time zone.
pub fn local(t: Timestamp) -> ZonedDateTime {
    t.to_zoned_datetime(system_zone())
}

/// Now, in the system time zone.
pub fn now_local() -> ZonedDateTime {
    local(Timestamp::now())
}

/// How many fractional digits chrono wrote: none for a whole second, else
/// the fewest of 3, 6 and 9 that show the whole fraction.
fn fraction_digits(t: Timestamp) -> u8 {
    // `%` keeps a multiple a multiple whatever its sign, and a time before
    // 1970 is written with `1e9 - |n|` nanoseconds, a multiple of the same.
    match t.subsec_nanosecond() {
        0 => 0,
        n if n % 1_000_000 == 0 => 3,
        n if n % 1_000 == 0 => 6,
        _ => 9,
    }
}

/// `2026-12-08T09:04:52.120Z`: a time as it is written to files.
pub fn to_rfc3339(t: Timestamp) -> String {
    DateTimePrinter::new()
        .precision(Some(fraction_digits(t)))
        .timestamp_to_string(&t)
}

/// Reads an RFC 3339 time, and also what chrono wrote beyond it: more than 9
/// fractional digits (it read 9), and years jiff can't hold, written as
/// `+12345-…` or `-0001-…` (chrono went to ±262,143; jiff from -9999 to
/// 9999-12-30). Those become the nearest time jiff has. Only lengths from a
/// broken file put a meeting there, and one time that can't be read would
/// drop the whole meeting from the library.
pub fn parse(s: &str) -> Result<Timestamp, jiff::Error> {
    s.parse().or_else(|e| from_chrono(s).ok_or(e))
}

fn from_chrono(s: &str) -> Option<Timestamp> {
    let s = without_extra_digits(s);
    if let Ok(t) = s.parse() {
        return Some(t);
    }
    // chrono's sign and at least four digits for a year outside 0..=9999;
    // jiff wants six. A year jiff can hold then reads exactly.
    let (negative, rest) = match s.as_bytes().first()? {
        b'+' => (false, &s[1..]),
        b'-' => (true, &s[1..]),
        _ => (false, &s[..]),
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let year: u32 = rest[..digits].parse().ok()?;
    let tail = &rest[digits..];
    let sign = if negative { '-' } else { '+' };
    if let Ok(t) = format!("{sign}{year:06}{tail}").parse() {
        return Some(t);
    }
    // Past jiff's ends, if the rest is a date and a time: checked in a year
    // that has a February 29 when this one does.
    if year < 9999 {
        return None;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    format!("{}{tail}", if leap { 2000 } else { 2001 })
        .parse::<Timestamp>()
        .ok()?;
    Some(if negative {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    })
}

/// `s` with its fraction cut to 9 digits.
fn without_extra_digits(s: &str) -> Cow<'_, str> {
    let Some(dot) = s.find('.') else {
        return Cow::Borrowed(s);
    };
    let digits = s[dot + 1..].bytes().take_while(u8::is_ascii_digit).count();
    if digits <= 9 {
        return Cow::Borrowed(s);
    }
    Cow::Owned(format!("{}{}", &s[..dot + 10], &s[dot + 1 + digits..]))
}

/// `t` plus a length in milliseconds. Saturates at the limits of
/// [`Timestamp`] (the years -9999 and 9999) instead of panicking: lengths
/// come from files and ffprobe, and a broken file can claim any.
pub fn plus_ms(t: Timestamp, ms: u64) -> Timestamp {
    let d = SignedDuration::from_millis(i64::try_from(ms).unwrap_or(i64::MAX));
    // Only a `Span` with days or longer units can fail here.
    t.saturating_add(d).unwrap_or(t)
}

/// `t` minus a length in milliseconds; saturates like [`plus_ms`].
pub fn minus_ms(t: Timestamp, ms: u64) -> Timestamp {
    let d = SignedDuration::from_millis(i64::try_from(ms).unwrap_or(i64::MAX));
    t.saturating_sub(d).unwrap_or(t)
}

/// Serde for a [`Timestamp`] field: `#[serde(with = "offrecord_core::time::rfc3339")]`,
/// or `rfc3339::option` for an `Option<Timestamp>`. Writes [`to_rfc3339`];
/// reads with [`parse`].
pub mod rfc3339 {
    use std::borrow::Cow;

    use serde::{Deserialize, Deserializer, Serializer, de};

    use super::{Rfc3339, Timestamp, parse};

    pub fn serialize<S: Serializer>(t: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&Rfc3339(*t))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Timestamp, D::Error> {
        let s = Cow::<str>::deserialize(d)?;
        parse(&s).map_err(de::Error::custom)
    }

    pub mod option {
        use std::borrow::Cow;

        use serde::{Deserialize, Deserializer, Serializer, de};

        use super::super::{Rfc3339, Timestamp, parse};

        pub fn serialize<S: Serializer>(t: &Option<Timestamp>, s: S) -> Result<S::Ok, S::Error> {
            match t {
                Some(t) => s.collect_str(&Rfc3339(*t)),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Timestamp>, D::Error> {
            Option::<Cow<str>>::deserialize(d)?
                .map(|s| parse(&s).map_err(de::Error::custom))
                .transpose()
        }
    }
}

/// Displays [`to_rfc3339`].
struct Rfc3339(Timestamp);

impl fmt::Display for Rfc3339 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&to_rfc3339(self.0))
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct File {
        #[serde(with = "rfc3339")]
        at: Timestamp,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "rfc3339::option"
        )]
        until: Option<Timestamp>,
    }

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    /// Times exactly as chrono 0.4 wrote them: `serde` gave `Z`,
    /// `to_rfc3339` `+00:00`, both with 0, 3, 6 or 9 fractional digits.
    const WRITTEN_BY_CHRONO: &[(&str, i64, i32)] = &[
        ("2026-12-08T09:04:52Z", 1_796_720_692, 0),
        ("2026-12-08T09:04:52.120Z", 1_796_720_692, 120_000_000),
        ("2026-12-08T09:04:52.500Z", 1_796_720_692, 500_000_000),
        ("2026-12-08T09:04:52.123400Z", 1_796_720_692, 123_400_000),
        ("2026-12-08T09:04:52.123456Z", 1_796_720_692, 123_456_000),
        ("2026-12-08T09:04:52.000001Z", 1_796_720_692, 1_000),
        ("2026-12-08T09:04:52.123456700Z", 1_796_720_692, 123_456_700),
        ("2026-12-08T09:04:52.123456789Z", 1_796_720_692, 123_456_789),
        ("2026-12-08T09:04:52.000000001Z", 1_796_720_692, 1),
        ("2026-12-08T09:04:52+00:00", 1_796_720_692, 0),
        ("2026-12-08T09:04:52.120+00:00", 1_796_720_692, 120_000_000),
        (
            "2026-12-08T09:04:52.123456+00:00",
            1_796_720_692,
            123_456_000,
        ),
        (
            "2026-12-08T09:04:52.123456789+00:00",
            1_796_720_692,
            123_456_789,
        ),
    ];

    #[test]
    fn reads_what_chrono_wrote() {
        for &(text, second, nanos) in WRITTEN_BY_CHRONO {
            let json = format!(r#"{{"at":"{text}","until":"{text}"}}"#);
            let file: File = serde_json::from_str(&json).unwrap();
            let want = Timestamp::new(second, nanos).unwrap();
            assert_eq!(file.at, want, "{text}");
            assert_eq!(file.until, Some(want), "{text}");
        }
    }

    #[test]
    fn writes_what_chrono_wrote() {
        for &(text, second, nanos) in WRITTEN_BY_CHRONO {
            let Some(zulu) = text.strip_suffix('Z') else {
                continue;
            };
            let t = Timestamp::new(second, nanos).unwrap();
            assert_eq!(to_rfc3339(t), format!("{zulu}Z"));
            let file = File { at: t, until: None };
            assert_eq!(
                serde_json::to_string(&file).unwrap(),
                format!(r#"{{"at":"{text}"}}"#)
            );
        }
    }

    #[test]
    fn rewriting_a_file_keeps_its_times() {
        for &(text, ..) in WRITTEN_BY_CHRONO {
            let json = format!(r#"{{"at":"{text}"}}"#);
            let file: File = serde_json::from_str(&json).unwrap();
            let again: File = serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
            assert_eq!(again, file);
            if text.ends_with('Z') {
                assert_eq!(serde_json::to_string(&file).unwrap(), json);
            }
        }
    }

    #[test]
    fn other_offsets_are_moved_to_utc() {
        assert_eq!(
            at("2026-12-08T11:04:52.5+02:00"),
            at("2026-12-08T09:04:52.500Z")
        );
        assert_eq!(at("2026-12-08T09:04:52-00:00"), at("2026-12-08T09:04:52Z"));
    }

    #[test]
    fn a_missing_or_null_time_is_none_and_a_wrong_one_an_error() {
        let file: File = serde_json::from_str(r#"{"at":"2026-12-08T09:04:52Z"}"#).unwrap();
        assert_eq!(file.until, None);
        let file: File =
            serde_json::from_str(r#"{"at":"2026-12-08T09:04:52Z","until":null}"#).unwrap();
        assert_eq!(file.until, None);
        assert!(serde_json::from_str::<File>(r#"{"at":"2026-12-08"}"#).is_err());
        assert!(serde_json::from_str::<File>(r#"{"at":"2026-12-08T09:04:52"}"#).is_err());
        assert!(serde_json::from_str::<File>(r#"{"at":1796720692}"#).is_err());
        assert!(serde_json::from_str::<File>(r#"{"at":""}"#).is_err());
        assert!(
            serde_json::from_str::<File>(r#"{"at":"2026-12-08T09:04:52Z","until":""}"#).is_err()
        );
    }

    #[test]
    fn reads_what_chrono_wrote_beyond_jiffs_years() {
        // Written by chrono 0.4 for these years.
        assert_eq!(
            parse("-0001-06-01T12:00:00Z").unwrap(),
            at("-000001-06-01T12:00:00Z")
        );
        assert_eq!(parse("+12345-01-01T12:00:00Z").unwrap(), Timestamp::MAX);
        assert_eq!(parse("+10000-01-01T12:00:00.5Z").unwrap(), Timestamp::MAX);
        assert_eq!(parse("-20000-01-01T12:00:00Z").unwrap(), Timestamp::MIN);
        assert_eq!(parse("9999-12-31T12:00:00Z").unwrap(), Timestamp::MAX);
        assert_eq!(parse("-9999-01-01T00:00:00Z").unwrap(), Timestamp::MIN);
        assert_eq!(parse("+10000-02-29T00:00:00Z").unwrap(), Timestamp::MAX);
        // chrono read 9 fractional digits and skipped the rest.
        assert_eq!(
            parse("2026-12-08T09:04:52.1234567891Z").unwrap(),
            at("2026-12-08T09:04:52.123456789Z")
        );
        // Still not anything at all.
        for wrong in [
            "",
            "+12345",
            "+12345-13-45T00:00:00Z",
            "+10001-02-29T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "9999-02-29T00:00:00Z",
            "+12345-01-01",
            "-0001-06-01T12:00:00",
            "2026-12-08T09:04:52.1234567891",
            "soon",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
        // A meeting with such a time stays in the library.
        let file: File = serde_json::from_str(r#"{"at":"+30000-01-01T00:00:00Z"}"#).unwrap();
        assert_eq!(file.at, Timestamp::MAX);
    }

    #[test]
    fn times_before_1970_keep_their_fraction() {
        let t = Timestamp::new(-1, -500_000_000).unwrap();
        assert_eq!(to_rfc3339(t), "1969-12-31T23:59:58.500Z");
        let t = Timestamp::new(0, -1_000).unwrap();
        assert_eq!(to_rfc3339(t), "1969-12-31T23:59:59.999999Z");
        assert_eq!(at(&to_rfc3339(t)), t);
    }

    #[test]
    fn lengths_from_files_saturate() {
        let t = at("2026-12-08T09:04:52Z");
        assert_eq!(plus_ms(t, 1_500), at("2026-12-08T09:04:53.5Z"));
        assert_eq!(minus_ms(t, 3_600_000), at("2026-12-08T08:04:52Z"));
        assert_eq!(plus_ms(t, u64::MAX), Timestamp::MAX);
        assert_eq!(minus_ms(t, u64::MAX), Timestamp::MIN);
        // Written and read back like any other time (chrono reads both too).
        assert_eq!(to_rfc3339(Timestamp::MAX), "9999-12-30T22:00:00.999999999Z");
        assert_eq!(at(&to_rfc3339(Timestamp::MAX)), Timestamp::MAX);
        assert_eq!(at(&to_rfc3339(Timestamp::MIN)), Timestamp::MIN);
    }
}
