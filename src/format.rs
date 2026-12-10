//! Short, human-sized renderings of numbers.

/// Text from another program, made safe to print: control characters,
/// which could otherwise move the cursor or recolour the terminal, become
/// `?`.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// A token count: `950`, `12k`, `121k`, `1.2M`.
pub fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_499 => format!("{}k", (n + 500) / 1_000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// A token count with one decimal below ten thousand, for figures read
/// side by side: `400`, `1.6k`, `12k`, `118k`, `1.2M`.
pub fn tokens_fine(n: u64) -> String {
    match n {
        1_000..=9_949 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => tokens(n),
    }
}

/// A memory size: `512K`, `312M`, `1.2G`.
pub fn bytes(n: u64) -> String {
    const K: f64 = 1024.0;
    let n = n as f64;
    if n < K * K {
        format!("{:.0}K", n / K)
    } else if n < K * K * K {
        format!("{:.0}M", n / (K * K))
    } else {
        format!("{:.1}G", n / (K * K * K))
    }
}

/// A whole percentage: `12%`.
pub fn percent(p: f64) -> String {
    format!("{:.0}%", p)
}

/// A length of time, in its two largest units: `45s`, `12m`, `3h 5m`,
/// `2d 4h`.
pub fn duration(seconds: u64) -> String {
    let (d, h, m) = (seconds / 86_400, seconds / 3_600 % 24, seconds / 60 % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{seconds}s")
    }
}

/// Seconds from `then` to `now`, or zero when `then` is in the future.
pub fn elapsed(now: u64, then: u64) -> u64 {
    now.saturating_sub(then)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_replaces_control_characters_only() {
        assert_eq!(printable("demo-shop ✓"), "demo-shop ✓");
        assert_eq!(printable("a\x1b[31mb\nc\td"), "a?[31mb?c?d");
    }

    #[test]
    fn tokens_scale_with_size() {
        assert_eq!(tokens(0), "0");
        assert_eq!(tokens(950), "950");
        assert_eq!(tokens(1_000), "1k");
        assert_eq!(tokens(12_345), "12k");
        assert_eq!(tokens(120_800), "121k");
        assert_eq!(tokens(999_499), "999k");
        assert_eq!(tokens(999_500), "1.0M");
        assert_eq!(tokens(1_250_000), "1.2M");
    }

    #[test]
    fn fine_tokens_keep_a_decimal_when_small() {
        assert_eq!(tokens_fine(400), "400");
        assert_eq!(tokens_fine(1_000), "1.0k");
        assert_eq!(tokens_fine(1_600), "1.6k");
        assert_eq!(tokens_fine(9_949), "9.9k");
        assert_eq!(tokens_fine(9_950), "10k");
        assert_eq!(tokens_fine(118_000), "118k");
        assert_eq!(tokens_fine(1_250_000), "1.2M");
    }

    #[test]
    fn bytes_pick_a_unit() {
        assert_eq!(bytes(512 * 1024), "512K");
        assert_eq!(bytes(312 * 1024 * 1024), "312M");
        assert_eq!(bytes(1288490188), "1.2G");
    }

    #[test]
    fn durations_show_two_units_at_most() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(45), "45s");
        assert_eq!(duration(12 * 60 + 7), "12m");
        assert_eq!(duration(3 * 3600 + 5 * 60), "3h 5m");
        assert_eq!(duration(2 * 86_400 + 4 * 3600 + 59), "2d 4h");
    }

    #[test]
    fn elapsed_never_goes_negative() {
        assert_eq!(elapsed(100, 40), 60);
        assert_eq!(elapsed(40, 100), 0);
    }
}
