//! Fitting text into a number of terminal columns.

use ratatui::text::Line;

/// How many terminal columns `text` takes.
pub fn width(text: &str) -> usize {
    Line::raw(text).width()
}

/// `width` as a `u16`, saturating.
pub fn width_u16(text: &str) -> u16 {
    width(text).min(u16::MAX as usize) as u16
}

/// Cut `text` to `max` columns, ending in an ellipsis when cut.
pub fn shorten(text: &str, max: usize) -> String {
    if width(text) <= max {
        return text.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut kept = String::new();
    for ch in text.chars() {
        let mut longer = kept.clone();
        longer.push(ch);
        if width(&longer) + 1 > max {
            break;
        }
        kept = longer;
    }
    kept.push('…');
    kept
}

/// Join `items` with `separator`, keeping as many whole items as fit in
/// `max` columns. When some are left out, the text ends with `+N more`.
/// When not even the first item fits whole, it is shortened with an
/// ellipsis, keeping the count of the rest when there is room; failing
/// that, the text is only the count, or as much of it as fits.
pub fn join_within(items: &[String], separator: &str, max: usize) -> String {
    let all = items.join(separator);
    if width(&all) <= max {
        return all;
    }
    let more = |n: usize| format!("+{n} more");
    for kept in (1..items.len()).rev() {
        let mut parts: Vec<String> = items[..kept].to_vec();
        parts.push(more(items.len() - kept));
        let text = parts.join(separator);
        if width(&text) <= max {
            return text;
        }
    }
    // Not even one whole item fits. A shortened first item says more than
    // a bare count, as long as a useful part of it is left.
    let rest = items.len().saturating_sub(1);
    let suffix = if rest == 0 {
        String::new()
    } else {
        format!("{separator}{}", more(rest))
    };
    if max >= width(&suffix) + SHORTEST_ITEM {
        return shorten(&items[0], max - width(&suffix)) + &suffix;
    }
    let count = more(items.len());
    if width(&count) <= max {
        count
    } else {
        shorten(&all, max)
    }
}

/// A shortened item is shown only when at least this much of it is left.
const SHORTEST_ITEM: usize = 12;

#[cfg(test)]
mod tests {
    use super::*;

    fn items(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn shorten_ends_in_an_ellipsis() {
        assert_eq!(shorten("demo-shop", 20), "demo-shop");
        assert_eq!(shorten("demo-shop", 5), "demo…");
        assert_eq!(shorten("demo-shop", 1), "…");
        assert_eq!(shorten("demo-shop", 0), "");
    }

    #[test]
    fn a_list_that_fits_is_joined_whole() {
        let list = items(&["node 312M", "vite 96M", "esbuild 24M"]);
        assert_eq!(
            join_within(&list, " · ", 80),
            "node 312M · vite 96M · esbuild 24M"
        );
    }

    #[test]
    fn a_long_list_is_cut_with_a_count_of_the_rest() {
        let list = items(&["node 312M", "vite 96M", "esbuild 24M"]);
        assert_eq!(
            join_within(&list, " · ", 30),
            "node 312M · vite 96M · +1 more"
        );
        assert_eq!(join_within(&list, " · ", 20), "node 312M · +2 more");
        assert_eq!(join_within(&list, " · ", 8), "+3 more");
        assert_eq!(join_within(&list, " · ", 4), "nod…");
        assert_eq!(join_within(&[], " · ", 4), "");
    }

    #[test]
    fn a_first_item_too_long_to_fit_is_shortened() {
        let one = items(&["8080 python3, left by demo-api-old (ended 4m ago)"]);
        assert_eq!(
            join_within(&one, "; ", 30),
            "8080 python3, left by demo-ap…"
        );
        let two = items(&[
            "8080 python3, left by demo-api-old (ended 4m ago)",
            "3000 node, left by demo-web-old (ended 1h 0m ago)",
        ]);
        assert_eq!(
            join_within(&two, "; ", 30),
            "8080 python3, left b…; +1 more"
        );
        assert_eq!(join_within(&two, "; ", 12), "+2 more");
    }
}
