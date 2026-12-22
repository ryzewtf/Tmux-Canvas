/// None -> ""; future -> "0s"; <60 "12s"; <3600 "4m"; <86400 "1h"; else "3d" (floor).
pub fn fmt_since(unix_now: u64, since: Option<u64>) -> String {
    let Some(since) = since else {
        return String::new();
    };
    let d = unix_now.saturating_sub(since);
    match d {
        0..60 => format!("{d}s"),
        60..3600 => format!("{}m", d / 60),
        3600..86400 => format!("{}h", d / 3600),
        _ => format!("{}d", d / 86400),
    }
}

/// A subagent's run time, to the second while under an hour: "40s", "2m 40s", "1h 5m".
pub fn fmt_elapsed(now: u64, start: u64) -> String {
    let d = now.saturating_sub(start);
    match d {
        0..60 => format!("{d}s"),
        60..3600 => format!("{}m {}s", d / 60, d % 60),
        _ => format!("{}h {}m", d / 3600, d % 3600 / 60),
    }
}

/// Time to a usage reset: "reset" once passed, "2h14m", "38m", or the local weekday ("Sun")
/// from a day out.
pub fn fmt_eta(unix_now: u64, resets: u64, utc_offset: i32) -> String {
    if resets <= unix_now {
        return "reset".into();
    }
    let d = resets - unix_now;
    if d >= 86_400 {
        let day = (resets as i64 + utc_offset as i64).div_euclid(86_400);
        // Epoch day 0 was a Thursday.
        let names = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        return names[(day + 4).rem_euclid(7) as usize].into();
    }
    match (d / 3600, d % 3600 / 60) {
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h{m}m"),
    }
}

/// "1 session" | "6 sessions"
pub fn session_count(n: usize) -> String {
    if n == 1 {
        "1 session".to_string()
    } else {
        format!("{n} sessions")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_elapsed_forms() {
        assert_eq!(fmt_elapsed(100, 100), "0s");
        assert_eq!(fmt_elapsed(140, 100), "40s");
        assert_eq!(fmt_elapsed(260, 100), "2m 40s");
        assert_eq!(fmt_elapsed(220, 100), "2m 0s");
        assert_eq!(fmt_elapsed(100 + 3900, 100), "1h 5m");
        assert_eq!(fmt_elapsed(50, 100), "0s");
    }

    #[test]
    fn fmt_eta_forms() {
        assert_eq!(fmt_eta(1000, 1000 + 8040, 0), "2h14m");
        assert_eq!(fmt_eta(1000, 1000 + 2280, 0), "38m");
        assert_eq!(fmt_eta(0, 3 * 86400 + 3600, 0), "Sun");
        assert_eq!(fmt_eta(500, 500, 0), "reset");
        assert_eq!(fmt_eta(500, 400, 0), "reset");
        // Saturday 23:30 UTC is already Sunday at +05:30.
        assert_eq!(fmt_eta(0, 3 * 86400 - 1800, 0), "Sat");
        assert_eq!(fmt_eta(0, 3 * 86400 - 1800, 19800), "Sun");
    }

    #[test]
    fn fmt_since_table() {
        assert_eq!(fmt_since(100, None), "");
        assert_eq!(fmt_since(100, Some(88)), "12s");
        assert_eq!(fmt_since(1000, Some(760)), "4m");
        assert_eq!(fmt_since(10_000, Some(6_000)), "1h");
        assert_eq!(fmt_since(400_000, Some(100_000)), "3d");
        assert_eq!(fmt_since(5, Some(9)), "0s");
        assert_eq!(session_count(1), "1 session");
        assert_eq!(session_count(6), "6 sessions");
    }
}
