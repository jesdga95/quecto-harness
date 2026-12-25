//! Files a bash command prints, which count as read.

use crate::Runner;
use std::fs;

const PRINTERS: &[&str] = &["cat", "head", "tail", "sed", "nl", "bat"];

impl Runner {
    /// Records as read each file that a printing command was given. An argument
    /// that is not a file, such as a count or a sed script, is passed over.
    pub fn note_shell_reads(&self, command: &str) {
        if self.seen.is_none() {
            return;
        }
        for words in segments(command) {
            let mut words = words.iter().skip_while(|w| w.contains('='));
            if !words
                .next()
                .is_some_and(|w| PRINTERS.contains(&gostd::path::base(w)))
            {
                continue;
            }
            for word in words {
                if word.starts_with('-') || word.contains(['<', '>']) {
                    continue;
                }
                if let Ok(path) = self.resolve(word)
                    && let Ok(info) = fs::metadata(&path)
                    && info.is_file()
                {
                    self.note_seen(&path, &info);
                }
            }
        }
    }
}

/// The words of each simple command, split at pipes, &&, || and semicolons,
/// with quotes honoured. It reads the common shapes of a command line and not
/// the whole shell grammar.
fn segments(command: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = command.chars();
    loop {
        let c = chars.next();
        match c {
            Some(quote @ ('\'' | '"')) => {
                let word = word.get_or_insert_default();
                word.extend(chars.by_ref().take_while(|c| *c != quote));
            }
            Some('\\') if !chars.as_str().is_empty() => {
                word.get_or_insert_default().extend(chars.next());
            }
            None | Some('|' | '&' | ';' | '\n' | '(' | ')') => {
                words.extend(word.take());
                if !words.is_empty() {
                    out.push(std::mem::take(&mut words));
                }
                if c.is_none() {
                    return out;
                }
            }
            Some(' ' | '\t') => words.extend(word.take()),
            Some(c) => word.get_or_insert_default().push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_command_line_is_split() {
        for (line, want) in [
            (r"FOO=1 cat 'a b' x\ y", "FOO=1|cat|a b|x y"),
            ("cat a&&head 'b", "cat|a / head|b"),
            ("(sed -n 1p \"é\"\"x\"); ''", "sed|-n|1p|éx / "),
            ("a\\", "a\\"),
        ] {
            let got: Vec<String> = super::segments(line).iter().map(|s| s.join("|")).collect();
            assert_eq!(got.join(" / "), want, "{line}");
        }
    }
}
