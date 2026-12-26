//! Local wall-clock time, honouring the system timezone.
//!
//! The clock used to be computed as `(epoch_secs / 3600) % 24`, which is UTC:
//! with the machine set to `America/Guayaquil` (-05) the bar showed 20:17 while
//! the desktop clock said 15:17. `SystemTime` has no timezone, so the offset has
//! to come from libc's `localtime_r`, which reads `/etc/localtime` and honours
//! `TZ`. That keeps the shell correct on any machine and after any timezone
//! change, without pulling in a timezone database crate.

/// Broken-down local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// Days since Sunday (0 = Sunday), as libc reports it.
    pub weekday: u32,
}

/// Current local time, or `None` if libc cannot convert it.
pub fn now() -> Option<LocalTime> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as libc::time_t;
    from_epoch(secs)
}

/// Convert a Unix timestamp to local time.
pub fn from_epoch(secs: libc::time_t) -> Option<LocalTime> {
    // SAFETY: `tm` is a plain C struct and `localtime_r` writes into it; the
    // pointer is valid for the duration of the call and no aliasing occurs.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::localtime_r(&secs, &mut tm) };
    if ok.is_null() {
        return None;
    }
    Some(LocalTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
        weekday: tm.tm_wday as u32,
    })
}

/// `HH:MM` in local time.
pub fn hhmm() -> String {
    match now() {
        Some(t) => format!("{:02}:{:02}", t.hour, t.minute),
        None => "--:--".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_is_plausible() {
        let t = now().expect("localtime_r must work");
        assert!((2020..2100).contains(&t.year), "year out of range: {}", t.year);
        assert!((1..=12).contains(&t.month), "month out of range: {}", t.month);
        assert!((1..=31).contains(&t.day), "day out of range: {}", t.day);
        assert!(t.hour < 24, "hour out of range: {}", t.hour);
        assert!(t.minute < 60, "minute out of range: {}", t.minute);
        assert!(t.weekday < 7, "weekday out of range: {}", t.weekday);
    }

    /// The whole point of this module: local time must differ from UTC whenever
    /// the machine is not on UTC. This is the bug that made the bar show 20:17
    /// while the desktop said 15:17.
    #[test]
    fn local_time_honours_the_timezone_offset() {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as libc::time_t;
        let local = from_epoch(secs).expect("localtime_r");
        let utc_hour = ((secs / 3600) % 24) as u32;
        // Read the offset the same way the C library does.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&secs, &mut tm) };
        let offset_hours = tm.tm_gmtoff / 3600;
        if offset_hours != 0 {
            assert_ne!(
                local.hour, utc_hour,
                "local hour must not equal the UTC hour when the offset is {offset_hours}h"
            );
        }
    }

    #[test]
    fn hhmm_is_formatted() {
        let s = hhmm();
        assert_eq!(s.len(), 5, "expected HH:MM, got {s}");
        assert!(s.contains(':'), "expected HH:MM, got {s}");
    }
}
