//! Markup the model is still writing, shared by drawings and pages.

/// Index just past the last complete tag. A quote counts only inside a tag, so
/// an apostrophe in a label does not swallow the rest of the markup.
pub(crate) fn last_tag_end(source: &str) -> usize {
    let (mut end, mut quote, mut tag) = (0, None, false);
    for (i, c) in source.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if tag && (c == '"' || c == '\'') {
            quote = Some(c);
        } else if c == '<' {
            tag = true;
        } else if c == '>' && tag {
            tag = false;
            end = i + 1;
        }
    }
    end
}

/// The source without a tag still being written at its end. Text after the
/// last complete tag is kept, so a paragraph appears as it is typed.
pub(crate) fn without_open_tag(source: &str) -> &str {
    let end = last_tag_end(source);
    match source[end..].find('<') {
        Some(open) => &source[..end + open],
        None => source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_open_tag_is_cut_and_text_is_kept() {
        assert_eq!(without_open_tag("<p>hel"), "<p>hel");
        assert_eq!(without_open_tag("<p>a</p><div cl"), "<p>a</p>");
        assert_eq!(last_tag_end("<a title='>'>it's"), 13);
        assert_eq!(last_tag_end("2 > 1"), 0);
    }
}
