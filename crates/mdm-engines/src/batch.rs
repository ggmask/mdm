/// Maximum number of URLs produced by a single batch pattern expansion.
pub const MAX_BATCH_URLS: usize = 5000;

/// Expands IDM/Prism-style URL patterns:
/// - Numeric ranges with optional zero-padding and step: `file[001-100].zip`, `img[0-20:2].png`
/// - Letter ranges: `part-[a-z].rar`, `vol-[A-F].pdf`
/// - Multiple patterns expand as a bounded Cartesian product.
pub fn expand_url_pattern(pattern: &str) -> Result<Vec<String>, String> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let parts = parse_parts(trimmed)?;
    let mut results = vec![String::new()];

    for part in parts {
        match part {
            Part::Literal(lit) => {
                for r in &mut results {
                    r.push_str(&lit);
                }
            }
            Part::Range(values) => {
                if results.len().saturating_mul(values.len()) > MAX_BATCH_URLS {
                    return Err(format!(
                        "Pattern expands to more than {MAX_BATCH_URLS} URLs; narrow the range."
                    ));
                }
                let mut next = Vec::with_capacity(results.len() * values.len());
                for prefix in &results {
                    for v in &values {
                        let mut s = String::with_capacity(prefix.len() + v.len());
                        s.push_str(prefix);
                        s.push_str(v);
                        next.push(s);
                    }
                }
                results = next;
            }
        }
    }

    Ok(results)
}

/// Parses a newline-separated list of URLs (ignoring empty lines and `#` comments).
/// Lines containing `[...]` patterns are automatically expanded.
pub fn parse_batch_input(input: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for line in input.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let expanded = expand_url_pattern(t)?;
        if out.len().saturating_add(expanded.len()) > MAX_BATCH_URLS {
            return Err(format!(
                "Batch list exceeds the safety cap of {MAX_BATCH_URLS} URLs."
            ));
        }
        out.extend(expanded);
    }
    Ok(out)
}

enum Part {
    Literal(String),
    Range(Vec<String>),
}

fn parse_parts(input: &str) -> Result<Vec<Part>, String> {
    let mut parts = Vec::new();
    let mut rest = input;

    while let Some(open) = rest.find('[') {
        if open > 0 {
            parts.push(Part::Literal(rest[..open].to_string()));
        }
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(']') else {
            // Treat unmatched '[' as literal (e.g. IPv6 URLs without closing bracket).
            parts.push(Part::Literal(rest[open..].to_string()));
            return Ok(parts);
        };
        let inner = &after_open[..close];
        if let Some(vals) = parse_range_expr(inner) {
            parts.push(Part::Range(vals));
        } else {
            // Preserve non-range bracket expressions (e.g. IPv6 `[::1]`).
            parts.push(Part::Literal(format!("[{inner}]")));
        }
        rest = &after_open[close + 1..];
    }

    if !rest.is_empty() {
        parts.push(Part::Literal(rest.to_string()));
    }
    Ok(parts)
}

fn parse_range_expr(expr: &str) -> Option<Vec<String>> {
    let (range_part, step_part) = match expr.split_once(':') {
        Some((r, s)) => (r.trim(), Some(s.trim())),
        None => (expr.trim(), None),
    };
    let (start_s, end_s) = range_part.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() || end_s.is_empty() {
        return None;
    }

    let step: usize = match step_part {
        Some(s) => s.parse().ok().filter(|&n| n > 0)?,
        None => 1,
    };

    // Numeric range
    if start_s.chars().all(|c| c.is_ascii_digit()) && end_s.chars().all(|c| c.is_ascii_digit()) {
        let start: usize = start_s.parse().ok()?;
        let end: usize = end_s.parse().ok()?;
        if start > end {
            return None;
        }
        let width = if start_s.starts_with('0') && start_s.len() > 1 {
            start_s.len()
        } else {
            0
        };
        let mut out = Vec::new();
        let mut cur = start;
        while cur <= end {
            if out.len() >= MAX_BATCH_URLS {
                break;
            }
            if width > 0 {
                out.push(format!("{cur:0width$}"));
            } else {
                out.push(cur.to_string());
            }
            match cur.checked_add(step) {
                Some(n) => cur = n,
                None => break,
            }
        }
        return Some(out);
    }

    // Single ASCII letter range
    let mut sc = start_s.chars();
    let mut ec = end_s.chars();
    if let (Some(a), None, Some(b), None) = (sc.next(), sc.next(), ec.next(), ec.next())
        && a.is_ascii_alphabetic()
        && b.is_ascii_alphabetic()
        && a.is_ascii_lowercase() == b.is_ascii_lowercase()
        && a <= b
    {
        let mut out = Vec::new();
        let mut cur = a as u8;
        let end = b as u8;
        while cur <= end {
            out.push((cur as char).to_string());
            match cur.checked_add(step as u8) {
                Some(n) => cur = n,
                None => break,
            }
        }
        return Some(out);
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_zero_padded_numeric_range() {
        let urls = expand_url_pattern("https://example.com/file[001-003].zip").unwrap();
        assert_eq!(
            urls,
            vec![
                "https://example.com/file001.zip",
                "https://example.com/file002.zip",
                "https://example.com/file003.zip",
            ]
        );
    }

    #[test]
    fn expands_stepped_and_letter_ranges() {
        let nums = expand_url_pattern("https://example.com/p[0-6:2].png").unwrap();
        assert_eq!(nums.len(), 4);
        assert_eq!(nums[0], "https://example.com/p0.png");
        assert_eq!(nums[3], "https://example.com/p6.png");

        let letters = expand_url_pattern("https://example.com/part_[a-c].rar").unwrap();
        assert_eq!(
            letters,
            vec![
                "https://example.com/part_a.rar",
                "https://example.com/part_b.rar",
                "https://example.com/part_c.rar",
            ]
        );
    }

    #[test]
    fn preserves_ipv6_brackets() {
        let urls = expand_url_pattern("http://[::1]:8080/a.bin").unwrap();
        assert_eq!(urls, vec!["http://[::1]:8080/a.bin"]);
    }
}
