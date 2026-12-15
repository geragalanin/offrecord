//! Points in time, on top of `jiff`.
//!
//! Files on people's disks (`meeting.json`, the staging folder, the usage
//! log) hold RFC 3339 times that chrono wrote before Offrecord moved to jiff:
//! UTC with `Z`, and a fraction of 3, 6 or 9 digits when the time has one.
//! [`to_rfc3339`] writes exactly that, not jiff's own shortest fraction, so an
//! older Offrecord reads what this one writes, and anything that compares
//! these strings meets one format, old values and new alike. Reading accepts
//! any RFC 3339 time, `+00:00` and other offsets included.
//!
//! Local time is the system time zone ([`system_zone`]). Code that depends on
//! it takes a [`ZonedDateTime`] or a [`TimeZone`], so tests can give it a
//! zone with daylight saving time.

use std::fmt;

use jiff::fmt::temporal::DateTimePrinter;
pub use jiff::tz::TimeZone;
pub use jiff::{SignedDuration, Timestamp, ZonedDateTime};

/// Milliseconds since 1970 now, for files and messages that count time that
/// way.
pub fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// The system time zone as it is now. jiff keeps the one it found for five
/// minutes, but a laptop changes zones on arrival and chrono, used before,
/// saw that within a second: a recording saved then is named by the new
/// zone's clock.
pub fn system_zone() -> TimeZone {
    jiff::tz::reset_system_time_zone_cache();
    TimeZone::system()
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
/// reads any RFC 3339 time.
pub mod rfc3339 {
    use std::borrow::Cow;

    use serde::{Deserialize, Deserializer, Serializer, de};

    use super::{Rfc3339, Timestamp};

    pub fn serialize<S: Serializer>(t: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&Rfc3339(*t))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Timestamp, D::Error> {
        let s = Cow::<str>::deserialize(d)?;
        s.parse().map_err(de::Error::custom)
    }

    pub mod option {
        use std::borrow::Cow;

        use serde::{Deserialize, Deserializer, Serializer, de};

        use super::super::{Rfc3339, Timestamp};

        pub fn serialize<S: Serializer>(t: &Option<Timestamp>, s: S) -> Result<S::Ok, S::Error> {
            match t {
                Some(t) => s.collect_str(&Rfc3339(*t)),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Timestamp>, D::Error> {
            Option::<Cow<str>>::deserialize(d)?
                .map(|s| s.parse().map_err(de::Error::custom))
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
    fn a_missing_or_empty_time_is_none_and_a_wrong_one_an_error() {
        let file: File = serde_json::from_str(r#"{"at":"2026-12-08T09:04:52Z"}"#).unwrap();
        assert_eq!(file.until, None);
        let file: File =
            serde_json::from_str(r#"{"at":"2026-12-08T09:04:52Z","until":null}"#).unwrap();
        assert_eq!(file.until, None);
        assert!(serde_json::from_str::<File>(r#"{"at":"2026-12-08"}"#).is_err());
        assert!(serde_json::from_str::<File>(r#"{"at":"2026-12-08T09:04:52"}"#).is_err());
        assert!(serde_json::from_str::<File>(r#"{"at":1796720692}"#).is_err());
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
