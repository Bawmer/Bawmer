//! Scheduled-scan timing in the machine's local time zone (DST-aware via
//! `jiff`).
//!
//! A schedule is due when the most recent occurrence at or before `now` is
//! later than its last run (or than its creation time, if it never ran). This
//! gives catch-up semantics: a weekly scan missed because the PC was off runs
//! once at the next service start, not once per missed week.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use ss_store::ScheduleRow;

/// The most recent scheduled occurrence at or before `now`.
pub fn last_occurrence(s: &ScheduleRow, now: &Zoned) -> Option<Timestamp> {
    let tz = now.time_zone().clone();
    let mut day: Date = now.date();
    for _ in 0..8 {
        if s.cadence == "daily"
            || s.weekday.is_some_and(|w| {
                day.weekday().to_monday_zero_offset() == i8::try_from(w).unwrap_or(-1)
            })
        {
            if let Ok(at) = day
                .at(
                    i8::try_from(s.hour).ok()?,
                    i8::try_from(s.minute).ok()?,
                    0,
                    0,
                )
                .to_zoned(tz.clone())
            {
                if at.timestamp() <= now.timestamp() {
                    return Some(at.timestamp());
                }
            }
        }
        day = day.yesterday().ok()?;
    }
    None
}

/// The next scheduled occurrence strictly after `now` (for display).
pub fn next_occurrence(s: &ScheduleRow, now: &Zoned) -> Option<Timestamp> {
    let tz = now.time_zone().clone();
    let mut day: Date = now.date();
    for _ in 0..8 {
        if s.cadence == "daily"
            || s.weekday.is_some_and(|w| {
                day.weekday().to_monday_zero_offset() == i8::try_from(w).unwrap_or(-1)
            })
        {
            if let Ok(at) = day
                .at(
                    i8::try_from(s.hour).ok()?,
                    i8::try_from(s.minute).ok()?,
                    0,
                    0,
                )
                .to_zoned(tz.clone())
            {
                if at.timestamp() > now.timestamp() {
                    return Some(at.timestamp());
                }
            }
        }
        day = day.tomorrow().ok()?;
    }
    None
}

/// Whether `s` should run now.
pub fn is_due(s: &ScheduleRow, now: &Zoned) -> bool {
    if !s.enabled {
        return false;
    }
    let Some(last_occ) = last_occurrence(s, now) else {
        return false;
    };
    let reference = s.last_run.unwrap_or(s.created_at);
    last_occ.as_second() > reference
}

/// Current time in the system time zone.
pub fn now_local() -> Zoned {
    Zoned::now().with_time_zone(TimeZone::system())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        cadence: &str,
        weekday: Option<u8>,
        hour: u8,
        minute: u8,
        created_at: i64,
        last_run: Option<i64>,
    ) -> ScheduleRow {
        ScheduleRow {
            id: 1,
            kind: "quick".into(),
            cadence: cadence.into(),
            weekday,
            hour,
            minute,
            enabled: true,
            created_at,
            last_run,
        }
    }

    fn at(s: &str) -> Zoned {
        s.parse().unwrap()
    }

    #[test]
    fn daily_due_after_time_and_once() {
        // 2026-12-02 is a Wednesday.
        let created = at("2026-12-01T12:00[Europe/Berlin]")
            .timestamp()
            .as_second();
        let s = row("daily", None, 9, 30, created, None);
        assert!(
            !is_due(&s, &at("2026-12-01T13:00[Europe/Berlin]")),
            "created after today's slot"
        );
        let now = at("2026-12-02T09:31[Europe/Berlin]");
        assert!(is_due(&s, &now));
        let ran = row(
            "daily",
            None,
            9,
            30,
            created,
            Some(now.timestamp().as_second()),
        );
        assert!(
            !is_due(&ran, &at("2026-12-02T18:00[Europe/Berlin]")),
            "already ran today"
        );
        assert!(is_due(&ran, &at("2026-12-03T09:30[Europe/Berlin]")));
    }

    #[test]
    fn weekly_catch_up_runs_once() {
        let created = at("2026-11-01T00:00[Europe/Berlin]")
            .timestamp()
            .as_second();
        // Mondays 08:00; last ran three weeks ago; PC was off since.
        let last = at("2026-11-09T08:05[Europe/Berlin]")
            .timestamp()
            .as_second();
        let s = row("weekly", Some(0), 8, 0, created, Some(last));
        let now = at("2026-12-02T10:00[Europe/Berlin]");
        assert!(is_due(&s, &now));
        assert_eq!(
            last_occurrence(&s, &now),
            Some(at("2026-11-30T08:00[Europe/Berlin]").timestamp())
        );
        let ran = row(
            "weekly",
            Some(0),
            8,
            0,
            created,
            Some(now.timestamp().as_second()),
        );
        assert!(!is_due(&ran, &at("2026-12-05T10:00[Europe/Berlin]")));
        assert_eq!(
            next_occurrence(&ran, &now),
            Some(at("2026-12-07T08:00[Europe/Berlin]").timestamp())
        );
    }

    #[test]
    fn dst_gap_does_not_break_scheduling() {
        // 02:30 does not exist on 2027-03-28 in Berlin (clocks jump 02:00 -> 03:00).
        let created = at("2027-03-20T00:00[Europe/Berlin]")
            .timestamp()
            .as_second();
        let s = row(
            "daily",
            None,
            2,
            30,
            created,
            Some(
                at("2027-03-27T02:30[Europe/Berlin]")
                    .timestamp()
                    .as_second(),
            ),
        );
        let now = at("2027-03-28T12:00[Europe/Berlin]");
        // jiff resolves the gap (compatible disambiguation); the run happens once that day.
        assert!(is_due(&s, &now));
    }

    #[test]
    fn disabled_never_due() {
        let mut s = row("daily", None, 0, 0, 0, None);
        s.enabled = false;
        assert!(!is_due(&s, &at("2026-12-02T12:00[UTC]")));
    }
}
