//! Text that agents and strangers write, made safe to look at.
//!
//! The page escapes HTML by itself. This is about characters that change how
//! the text around them looks, or that nobody can see.

/// At most `max` characters of `text`, with invisible ones spelled out.
pub fn plain(text: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i == max {
            out.push('…');
            break;
        }
        if is_invisible(c) {
            out.push_str(&format!("⟨U+{:04X}⟩", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

fn is_invisible(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spells_out_what_cannot_be_seen() {
        assert_eq!(plain("fix: <b>é</b> 日本 🎉", 99), "fix: <b>é</b> 日本 🎉");
        assert_eq!(
            plain("a\u{202e}b\nc\u{200b}", 99),
            "a⟨U+202E⟩b⟨U+000A⟩c⟨U+200B⟩"
        );
        assert_eq!(plain("abcd", 3), "abc…");
    }
}
