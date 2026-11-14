//! Epoch instants as the machine's local wall-clock time, without a timezone
//! database. The offset comes from libc `localtime_r` (`tm_gmtoff`), so DST
//! and zone rules follow the host's `/etc/localtime` (TZ honoured).
//!
//! Display copy carries no zone suffix: the reader sees the local clock.

/// Seconds east of UTC for the local zone at `epoch` (0 if libc refuses).
pub fn local_offset_secs(epoch: i64) -> i64 {
    let t = epoch as libc::time_t;
    // SAFETY: `localtime_r` writes only into the zeroed `tm` we own and reads
    // `t` by shared reference; the returned pointer is checked for null.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let out = unsafe { libc::localtime_r(&t, &mut tm) };
    if out.is_null() {
        return 0;
    }
    tm.tm_gmtoff
}

/// `YYYY-MM-DD HH:MM` in the local zone for an epoch-seconds instant.
pub fn format_local_minute(epoch: i64) -> String {
    format_at_offset(epoch, local_offset_secs(epoch))
}

/// Pure core of [`format_local_minute`]: render `epoch` shifted by a fixed
/// `offset_secs` east of UTC. Kept separate so tests pin the zone.
pub fn format_at_offset(epoch: i64, offset_secs: i64) -> String {
    let local = epoch + offset_secs;
    let days = local.div_euclid(86_400);
    let secs_of_day = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60
    )
}

/// Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_a_fixed_epoch_at_a_fixed_offset_without_suffix() {
        // 2023-11-14 22:13:20 UTC.
        let epoch = 1_700_000_000;
        assert_eq!(format_at_offset(epoch, 0), "2023-11-14 22:13");
        // Berlin in November is UTC+1: 23:13 local.
        assert_eq!(format_at_offset(epoch, 3600), "2023-11-14 23:13");
        // New York in November is UTC-5: 17:13 local.
        assert_eq!(format_at_offset(epoch, -5 * 3600), "2023-11-14 17:13");
        // India is UTC+5:30: crosses midnight into the 15th.
        assert_eq!(format_at_offset(epoch, 5 * 3600 + 1800), "2023-11-15 03:43");
    }

    #[test]
    fn a_berlin_november_instant_shows_one_hour_ahead_of_utc() {
        // 15:19 UTC on 2026-11-14 is 16:19 in Berlin (UTC+1).
        let epoch = days_from_civil(2026, 11, 14) * 86_400 + 15 * 3600 + 19 * 60;
        assert_eq!(format_at_offset(epoch, 0), "2026-11-14 15:19");
        assert_eq!(format_at_offset(epoch, 3600), "2026-11-14 16:19");
    }

    #[test]
    fn negative_epochs_and_leap_days_resolve() {
        assert_eq!(format_at_offset(0, 0), "1970-01-01 00:00");
        assert_eq!(format_at_offset(-1, 0), "1969-12-31 23:59");
        // 2024-02-29 00:00 UTC.
        assert_eq!(format_at_offset(1_709_164_800, 0), "2024-02-29 00:00");
    }

    #[test]
    fn system_local_format_has_the_expected_shape() {
        let text = format_local_minute(1_700_000_000);
        assert_eq!(text.len(), 16, "{text}");
        assert!(!text.contains("UTC"), "{text}");
        assert_eq!(&text[4..5], "-");
        assert_eq!(&text[10..11], " ");
        assert_eq!(&text[13..14], ":");
    }

    /// Howard Hinnant's days_from_civil, test-only, to build fixed epochs.
    fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = if m > 2 { m - 3 } else { m + 9 };
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }
}
