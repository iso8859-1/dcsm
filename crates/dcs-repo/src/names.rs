//! File names derived from DCS names.

/// Turns a DCS name into a file name that is valid on Windows, macOS and Linux.
pub(crate) fn sanitize(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // Windows drops trailing dots and spaces.
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    if s.starts_with('.') {
        s.replace_range(0..1, "_");
    }
    // Keep names reasonably short (path length limits on Windows).
    if s.len() > 100 {
        let mut cut = 100;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    if s.is_empty() {
        s.push('_');
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    s
}

/// Key for detecting collisions on case-insensitive file systems.
pub(crate) fn collision_key(file_name: &str) -> String {
    file_name.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes() {
        assert_eq!(sanitize("Viper-1"), "Viper-1");
        assert_eq!(sanitize("SAM: SA-11 / North"), "SAM_ SA-11 _ North");
        assert_eq!(sanitize("trailing. "), "trailing");
        assert_eq!(sanitize(".hidden"), "_hidden");
        assert_eq!(sanitize("con"), "_con");
        assert_eq!(sanitize("COM1.x"), "_COM1.x");
        assert_eq!(sanitize("COMMAND"), "COMMAND");
        assert_eq!(sanitize(""), "_");
        assert_eq!(sanitize("Колонна #1"), "Колонна #1");
        assert!(sanitize(&"ä".repeat(80)).len() <= 100);
    }
}
