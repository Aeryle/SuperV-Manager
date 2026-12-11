//! Small formatting helpers.

pub const KB: u64 = 1024;
pub const MB: u64 = 1024 * KB;
pub const GB: u64 = 1024 * MB;
pub const TB: u64 = 1024 * GB;

/// Formats a byte count with binary units, the way Windows shows sizes.
pub fn fmt_bytes(bytes: u64) -> String {
    let (value, unit) = if bytes >= TB {
        (bytes as f64 / TB as f64, t!("TB"))
    } else if bytes >= GB {
        (bytes as f64 / GB as f64, t!("GB"))
    } else if bytes >= MB {
        (bytes as f64 / MB as f64, t!("MB"))
    } else if bytes >= KB {
        (bytes as f64 / KB as f64, t!("KB"))
    } else {
        return format!("{bytes} B");
    };
    // Up to two decimals, without trailing zeros: "4 GB", "1.5 GB", "1.25 TB".
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text} {unit}")
}

/// Formats an uptime: "45s", "12m 5s", "3h 12m", "2d 3h".
pub fn fmt_duration(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60, secs % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

/// Formats a unix timestamp in local time. Empty for missing timestamps.
pub fn fmt_time(unix: i64) -> String {
    if unix <= 0 {
        return String::new();
    }
    match chrono::DateTime::from_timestamp(unix, 0) {
        Some(utc) => utc
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => String::new(),
    }
}

/// Formats a unix timestamp as a date in UTC, such as "2028-04-17".
pub fn fmt_date(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|utc| utc.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// "just now", "5 minutes ago", "3 days ago", or the date for older times.
pub fn fmt_relative(unix: i64) -> String {
    if unix <= 0 {
        return String::new();
    }
    let delta = now_unix() - unix;
    match delta {
        i64::MIN..60 => t!("just now").to_owned(),
        60..120 => t!("1 minute ago").to_owned(),
        120..3600 => t!("{count} minutes ago", count = delta / 60),
        3600..7200 => t!("1 hour ago").to_owned(),
        7200..86_400 => t!("{count} hours ago", count = delta / 3600),
        86_400..172_800 => t!("1 day ago").to_owned(),
        172_800..2_592_000 => t!("{count} days ago", count = delta / 86_400),
        _ => fmt_time(unix),
    }
}

/// File name of a Windows or POSIX path.
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
}

/// Parent directory of a Windows or POSIX path, keeping drive roots intact.
pub fn parent_dir(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(i) => {
            let parent = &trimmed[..i];
            if parent.ends_with(':') {
                format!("{parent}\\") // "C:" -> "C:\"
            } else if parent.is_empty() {
                "/".to_owned()
            } else {
                parent.to_owned()
            }
        }
        None => String::new(),
    }
}

/// Joins a guest directory and a child name using the directory's own
/// separator style.
pub fn join_path(dir: &str, name: &str) -> String {
    let sep = if dir.contains('/') && !dir.contains('\\') { '/' } else { '\\' };
    if dir.ends_with(['\\', '/']) {
        format!("{dir}{name}")
    } else {
        format!("{dir}{sep}{name}")
    }
}

/// Formats a MAC address as `00-15-5D-01-02-03`.
pub fn fmt_mac(mac: &str) -> String {
    let hex: String = mac.chars().filter(char::is_ascii_hexdigit).collect();
    if hex.len() != 12 {
        return mac.to_owned();
    }
    hex.as_bytes()
        .chunks(2)
        .map(|c| std::str::from_utf8(c).unwrap_or_default().to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(1023), "1023 B");
        assert_eq!(fmt_bytes(4 * GB), "4 GB");
        assert_eq!(fmt_bytes(GB + GB / 2), "1.5 GB");
        assert_eq!(fmt_bytes(512 * MB), "512 MB");
        assert_eq!(fmt_bytes(TB + TB / 4), "1.25 TB");
        assert_eq!(fmt_bytes(127 * GB + 300 * MB), "127.29 GB");
    }

    #[test]
    fn durations() {
        assert_eq!(fmt_duration(0), "0s");
        assert_eq!(fmt_duration(59), "59s");
        assert_eq!(fmt_duration(725), "12m 5s");
        assert_eq!(fmt_duration(3 * 3600 + 12 * 60 + 9), "3h 12m");
        assert_eq!(fmt_duration(2 * 86_400 + 3 * 3600 + 5), "2d 3h");
    }

    #[test]
    fn paths() {
        assert_eq!(file_name(r"C:\a\b.vhdx"), "b.vhdx");
        assert_eq!(file_name(r"C:\a\dir\"), "dir");
        assert_eq!(file_name("/tmp/x"), "x");
        assert_eq!(parent_dir(r"C:\Users\me"), r"C:\Users");
        assert_eq!(parent_dir(r"C:\Users"), r"C:\");
        assert_eq!(parent_dir(r"C:\"), "");
        assert_eq!(parent_dir("/var/log"), "/var");
        assert_eq!(parent_dir("/var"), "/");
        assert_eq!(join_path(r"C:\", "x"), r"C:\x");
        assert_eq!(join_path(r"C:\Users", "x"), r"C:\Users\x");
        assert_eq!(join_path("/tmp", "x"), "/tmp/x");
    }

    #[test]
    fn mac() {
        assert_eq!(fmt_mac("00155d010203"), "00-15-5D-01-02-03");
        assert_eq!(fmt_mac("00:15:5D:01:02:03"), "00-15-5D-01-02-03");
        assert_eq!(fmt_mac("bogus"), "bogus");
    }

    #[test]
    fn relative_times() {
        let now = now_unix();
        assert_eq!(fmt_relative(0), "");
        assert_eq!(fmt_relative(now - 5), "just now");
        assert_eq!(fmt_relative(now - 60), "1 minute ago");
        assert_eq!(fmt_relative(now - 7200), "2 hours ago");
        assert_eq!(fmt_relative(now - 3 * 86_400), "3 days ago");
    }
}
