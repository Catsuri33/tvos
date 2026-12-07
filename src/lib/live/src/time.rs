//! Times as the guide shows them, in the box's local time (UTC on a box
//! without tzdata).

/// Seconds since 1970.
pub fn now() -> i64 {
    unsafe { libc::time(std::ptr::null_mut()) }
}

pub fn local(t: i64) -> libc::tm {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&(t as libc::time_t), &mut tm) };
    tm
}

/// "21:30".
pub fn hm(t: i64) -> String {
    let tm = local(t);
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

/// "21:30 – 22:15".
pub fn span(start: i64, end: i64) -> String {
    format!("{} – {}", hm(start), hm(end))
}

/// The start of `t`'s local day.
pub fn day_start(t: i64) -> i64 {
    let tm = local(t);
    t - (tm.tm_hour as i64 * 3600 + tm.tm_min as i64 * 60 + tm.tm_sec as i64)
}

/// "Today", "Tomorrow", "Wednesday", "Wed 10 Dec": `t`'s day as seen from
/// `now`.
pub fn day(t: i64, now: i64) -> String {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // Days apart, from local midnights (an hour off around DST: rounded).
    let days = ((day_start(t) - day_start(now)) as f64 / 86400.0).round() as i64;
    let tm = local(t);
    match days {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        -1 => "Yesterday".into(),
        2..=6 => DAYS[tm.tm_wday as usize % 7].into(),
        _ => format!(
            "{} {} {}",
            &DAYS[tm.tm_wday as usize % 7][..3],
            tm.tm_mday,
            MONTHS[tm.tm_mon as usize % 12]
        ),
    }
}

/// "45 min", "1 h 30", "2 h".
pub fn length(secs: i64) -> String {
    let m = (secs.max(0) + 30) / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

/// "12 min left".
pub fn left(secs: i64) -> String {
    format!("{} left", length(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_for_times() {
        assert_eq!(length(45 * 60), "45 min");
        assert_eq!(length(90 * 60), "1 h 30");
        assert_eq!(length(7200), "2 h");
        assert_eq!(left(12 * 60 + 10), "12 min left");
        let now = 1_765_000_000;
        assert_eq!(day(now, now), "Today");
        assert_eq!(day(now + 86400, now), "Tomorrow");
        assert_eq!(hm(day_start(now)), "00:00");
    }
}
