//! UTC times as the shell writes them: `date -u +%Y-%m-%dT%H:%M:%SZ` and the version ids' `%Y%m%dT%H%M%SZ`.

use std::time::SystemTime;

/// The time as `2026-12-19T23:50:00Z`.
pub fn iso(time: SystemTime) -> String {
    let (y, mo, d, h, mi, s) = parts(time);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// The time as `20261219T235000Z`, which sorts as it reads.
pub fn stamp(time: SystemTime) -> String {
    let (y, mo, d, h, mi, s) = parts(time);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

fn parts(time: SystemTime) -> (i64, u32, u32, u64, u64, u64) {
    let secs = time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or_default();
    let rest = secs % 86_400;
    let (y, mo, d) = civil_from_days(days);
    (y, mo, d, rest / 3600, rest % 3600 / 60, rest % 60)
}

/// The date of a count of days since 1970-01-01 (Howard Hinnant's `civil_from_days`).
const fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "a month and a day, 1 to 31"
    )]
    (y, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn known_times() {
        let at = |secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        assert_eq!(iso(at(0)), "1970-01-01T00:00:00Z", "the epoch");
        assert_eq!(iso(at(951_782_400)), "2000-02-29T00:00:00Z", "a leap day");
        assert_eq!(
            iso(at(1_797_638_400 + 86_399)),
            "2026-12-19T23:59:59Z",
            "today, the last second"
        );
        assert_eq!(stamp(at(1_797_638_400)), "20261219T000000Z", "a version id's time");
    }
}
