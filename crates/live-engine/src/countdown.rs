//! The countdown: for a duration or until a time of day, with pause, reset and adjustment.

use std::time::{Duration, Instant};

/// Seconds from `now` (since midnight) to the next occurrence of `hour:minute`.
pub fn seconds_until(now: u32, hour: u8, minute: u8) -> u32 {
    let target = hour as u32 * 3600 + minute as u32 * 60;
    (target + 86_400 - now % 86_400) % 86_400
}

/// Local time of day in seconds.
pub fn local_seconds() -> u32 {
    // SAFETY: GetLocalTime has no preconditions.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    t.wHour as u32 * 3600 + t.wMinute as u32 * 60 + t.wSecond as u32
}

/// `%hh %mm %ss` are clock fields; `%HH %MM %SS` are totals. An empty format picks `mm:ss`, or
/// `h:mm:ss` from one hour up.
pub fn format_time(secs: u64, format: &str) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if format.is_empty() {
        return if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") };
    }
    [("%HH", h), ("%MM", secs / 60), ("%SS", secs), ("%hh", h % 24), ("%mm", m), ("%ss", s)]
        .iter()
        .fold(format.to_string(), |text, (token, value)| text.replace(token, &format!("{value:02}")))
}

#[derive(Debug, Clone, Copy)]
pub struct Timer {
    /// Time left when it was last started or paused.
    left: Duration,
    /// `None` while paused.
    since: Option<Instant>,
}

impl Timer {
    pub fn new(seconds: u32) -> Self {
        Self { left: Duration::from_secs(seconds as u64), since: Some(Instant::now()) }
    }

    pub fn remaining_at(&self, now: Instant) -> Duration {
        match self.since {
            Some(start) => self.left.saturating_sub(now.saturating_duration_since(start)),
            None => self.left,
        }
    }

    /// Whole seconds to display: 10:00 at the start, 00:00 only when it has really ended.
    pub fn seconds_left(&self) -> u64 {
        let r = self.remaining_at(Instant::now());
        r.as_secs() + u64::from(r.subsec_nanos() > 0)
    }

    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn toggle(&mut self) {
        let now = Instant::now();
        self.left = self.remaining_at(now);
        self.since = if self.since.is_some() { None } else { Some(now) };
    }

    pub fn add(&mut self, seconds: i64) {
        let now = Instant::now();
        let left = self.remaining_at(now);
        let change = Duration::from_secs(seconds.unsigned_abs().min(86_400));
        self.left = if seconds >= 0 { left + change } else { left.saturating_sub(change) };
        self.since = self.since.map(|_| now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn until_a_time_of_day_wraps_to_tomorrow() {
        assert_eq!(seconds_until(23 * 3600, 23, 10), 600);
        assert_eq!(seconds_until(23 * 3600 + 11 * 60, 23, 10), 86_400 - 60);
        assert_eq!(seconds_until(0, 0, 0), 0);
    }

    #[test]
    fn formats() {
        assert_eq!(format_time(600, ""), "10:00");
        assert_eq!(format_time(3725, ""), "1:02:05");
        assert_eq!(format_time(3725, "%mm:%ss"), "02:05");
        assert_eq!(format_time(3725, "%MM:%ss"), "62:05");
        assert_eq!(format_time(5, "Empieza en %ss s"), "Empieza en 05 s");
    }

    #[test]
    fn pause_adjust_and_end() {
        let mut t = Timer::new(60);
        assert_eq!(t.seconds_left(), 60);
        t.toggle();
        assert!(!t.running());
        assert!(t.remaining_at(Instant::now() + Duration::from_secs(30)) > Duration::from_secs(59));
        t.add(60);
        assert_eq!(t.seconds_left(), 120);
        t.add(-1000);
        assert_eq!(t.seconds_left(), 0);
    }
}
