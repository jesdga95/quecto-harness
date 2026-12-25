//! Syntax colouring of code blocks. The result is a list of byte ranges, each
//! with one of a few token classes that a theme turns into colours.

use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Keyword,
    Str,
    Number,
    Type,
    Function,
    Comment,
    Addition,
    Deletion,
}

pub type Spans = Vec<(Range<usize>, Token)>;

/// Code longer than this, and lines longer than `MAX_LINE`, are left plain.
const MAX_CODE: usize = 512 * 1024;
const MAX_LINE: usize = 4 * 1024;

/// One copy of the grammars. What it compiles is freed with it.
struct Set {
    syntaxes: SyntaxSet,
    /// The grammars already run over [`SAMPLE`].
    primed: Mutex<Vec<&'static str>>,
}

struct Slot {
    set: Option<Arc<Set>>,
    used: Instant,
}

/// The languages that compile the most have a set each; the rest share one.
static SLOTS: [Mutex<Option<Slot>>; 4] = [const { Mutex::new(None) }; 4];

fn slot(name: &str) -> &'static Mutex<Option<Slot>> {
    &SLOTS[match name {
        "TypeScript" | "TypeScriptReact" => 1,
        "Bourne Again Shell (bash)" => 2,
        "Markdown" => 3,
        _ => 0,
    }]
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The set for a grammar, read on the calling thread when it is not held.
fn load(name: &str) -> Arc<Set> {
    let mut slot = lock(slot(name));
    let slot = slot.get_or_insert_with(|| Slot {
        set: None,
        used: Instant::now(),
    });
    slot.used = Instant::now();
    let read = || {
        Arc::new(Set {
            syntaxes: two_face::syntax::extra_newlines(),
            primed: Mutex::default(),
        })
    };
    slot.set.get_or_insert_with(read).clone()
}

/// The set for a grammar if it is held and primed. Never waits.
fn primed(name: &str) -> Option<Arc<Set>> {
    let slot = match slot(name).try_lock() {
        Ok(slot) => slot,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    let set = slot.as_ref()?.set.as_ref()?;
    lock(&set.primed).contains(&name).then(|| set.clone())
}

/// Frees each set that no [`Highlighter`] has held for `idle`.
pub fn trim(idle: Duration) {
    for slot in &SLOTS {
        let unused = {
            let mut slot = lock(slot);
            let Some(slot) = slot.as_mut() else { continue };
            match &slot.set {
                Some(set) if Arc::strong_count(set) > 1 => {
                    slot.used = Instant::now();
                    None
                }
                Some(_) if slot.used.elapsed() >= idle => slot.set.take(),
                _ => None,
            }
        };
        // Dropped with the lock released.
        drop(unused);
    }
}

/// The syntax for a fence label, or `None` for a language that stays plain.
fn grammar(lang: &str) -> Option<&'static str> {
    Some(match lang.to_ascii_lowercase().as_str() {
        "bash" | "sh" | "shell" | "zsh" => "Bourne Again Shell (bash)",
        "c" | "h" => "C",
        "cpp" | "c++" | "cc" | "hpp" | "cxx" => "C++",
        "csharp" | "cs" | "c#" => "C#",
        "css" => "CSS",
        "diff" | "patch" => "Diff",
        "dockerfile" | "docker" => "Dockerfile",
        "go" | "golang" => "Go",
        "ini" | "toml" | "tf" => "TOML",
        "java" => "Java",
        "javascript" | "js" | "mjs" | "cjs" => "TypeScript",
        "json" | "jsonc" => "JSON",
        "kotlin" | "kt" | "kts" => "Kotlin",
        "lua" => "Lua",
        "makefile" | "make" | "mk" => "Makefile",
        "markdown" | "md" => "Markdown",
        "php" => "PHP Source",
        "python" | "py" | "gyp" => "Python",
        "ruby" | "rb" | "gemspec" => "Ruby",
        "rust" | "rs" => "Rust",
        "sql" => "SQL",
        "swift" => "Swift",
        "typescript" | "ts" | "mts" | "cts" => "TypeScript",
        "tsx" | "jsx" => "TypeScriptReact",
        "xml" | "html" | "xhtml" | "svg" | "svelte" | "vue" | "plist" => "HTML (Plain)",
        "yaml" | "yml" => "YAML",
        _ => return None,
    })
}

fn syntax<'a>(set: &'a SyntaxSet, name: &str) -> Option<&'a SyntaxReference> {
    set.find_syntax_by_name(name)
        .or_else(|| {
            (name == "HTML (Plain)")
                .then(|| set.find_syntax_by_name("HTML"))
                .flatten()
        })
        .or_else(|| {
            (name == "Diff")
                .then(|| set.find_syntax_by_extension("diff"))
                .flatten()
        })
}

/// The language of a fence that named none, when its shape makes it clear.
pub fn guess(code: &str) -> Option<&'static str> {
    let code = &code[..code.floor_char_boundary(4096)];
    let text = code.trim_start();
    if text.starts_with("#!") {
        return Some("bash");
    }
    if (text.starts_with('{') || text.starts_with('[')) && text.contains("\":") {
        return Some("json");
    }
    if text.starts_with("<?xml")
        || text.starts_with("<!")
        || (text.starts_with('<') && text.contains("</"))
    {
        return Some("xml");
    }
    const MARKS: &[(&str, &[&str])] = &[
        (
            "rust",
            &["fn ", "let mut ", "impl ", "pub ", "::", "-> ", "use std"],
        ),
        ("go", &["func ", "package ", ":= ", "import (", "fmt."]),
        (
            "python",
            &["def ", "import ", "self.", "elif ", "print(", "):\n"],
        ),
        (
            "typescript",
            &[
                "interface ",
                ": string",
                ": number",
                "export ",
                "const ",
                "=> ",
            ],
        ),
        (
            "javascript",
            &[
                "const ",
                "function ",
                "=> ",
                "console.",
                "await ",
                "require(",
            ],
        ),
        (
            "sql",
            &[
                "SELECT ",
                "FROM ",
                "WHERE ",
                "INSERT INTO ",
                "CREATE TABLE ",
            ],
        ),
        (
            "bash",
            &[
                "$ ", "sudo ", "apt ", "npm ", "cargo ", "git ", "cd ", "echo ",
            ],
        ),
        ("c", &["#include", "int main", "printf(", "->", "sizeof("]),
        ("yaml", &[":\n  ", "\n- ", "\n  - "]),
    ];
    let best = MARKS
        .iter()
        .map(|(lang, marks)| (marks.iter().filter(|m| code.contains(**m)).count(), *lang))
        .rev()
        .max_by_key(|(n, _)| *n)?;
    (best.0 >= 2).then_some(best.1)
}

/// The class of a token from its scopes, innermost first.
fn classify(stack: &ScopeStack, word: &str, lang: &str) -> Option<Token> {
    let shell = matches!(lang, "bash" | "sh" | "shell" | "zsh" | "php");
    let data = matches!(
        lang,
        "json" | "jsonc" | "yaml" | "yml" | "ini" | "toml" | "tf"
    );
    let css = lang == "css";
    for scope in stack.as_slice().iter().rev() {
        let s = scope.build_string();
        let is = |p: &str| s == p || (s.starts_with(p) && s.as_bytes().get(p.len()) == Some(&b'.'));
        let token = if is("comment") || is("punctuation.definition.comment") {
            Token::Comment
        } else if is("markup.inserted") {
            Token::Addition
        } else if is("markup.deleted") {
            Token::Deletion
        } else if is("meta.diff") || is("markup.changed") {
            Token::Number
        } else if is("markup.heading") || is("entity.name.section") {
            Token::Function
        } else if is("markup.raw") || is("markup.quote") {
            Token::Str
        } else if is("markup.underline.link") {
            Token::Number
        } else if data
            && (is("entity.name.tag") || is("meta.mapping.key") || is("support.type.property-name"))
        {
            Token::Function
        } else if is("constant.character.escape") || is("string") {
            // A JSON key is a string inside a key scope further out.
            if data
                && stack
                    .as_slice()
                    .iter()
                    .any(|s| s.build_string().starts_with("meta.mapping.key"))
            {
                Token::Function
            } else {
                Token::Str
            }
        } else if is("constant.numeric") || is("keyword.other.unit") {
            Token::Number
        } else if is("constant.language") {
            Token::Keyword
        } else if is("constant.other.color") {
            Token::Number
        } else if is("keyword.operator") {
            if !word.chars().all(|c| c.is_ascii_alphabetic()) {
                return None;
            }
            Token::Keyword
        } else if is("keyword.control.import.include")
            || is("meta.preprocessor")
            || is("keyword.control.directive")
        {
            Token::Number
        } else if is("keyword") {
            if css {
                Token::Keyword
            } else if word.chars().all(|c| !c.is_alphanumeric()) {
                return None;
            } else {
                Token::Keyword
            }
        } else if is("storage.type.primitive") || is("storage.type.built-in") {
            Token::Type
        } else if is("storage") {
            if word.chars().all(|c| !c.is_alphanumeric()) {
                return None;
            }
            match word {
                "int" | "char" | "void" | "bool" | "float" | "double" | "long" | "short"
                | "unsigned" | "string" | "number" | "boolean" => Token::Type,
                _ => Token::Keyword,
            }
        } else if is("entity.other.attribute-name.class") || is("entity.other.attribute-name.id") {
            Token::Type
        } else if is("entity.name.function")
            || is("entity.name.tag")
            || is("entity.other.attribute-name")
        {
            Token::Function
        } else if is("support.type.property-name") {
            Token::Type
        } else if is("entity.name") || is("entity.other.inherited-class") {
            Token::Function
        } else if is("support.type")
            || is("support.class")
            || is("support.function")
            || is("support.macro")
            || is("support.constant")
        {
            Token::Type
        } else if is("variable.language") {
            Token::Keyword
        } else if is("meta.annotation")
            || is("punctuation.definition.annotation")
            || is("variable.annotation")
        {
            Token::Number
        } else if (shell && is("variable")) || is("punctuation.definition.variable") {
            Token::Function
        } else {
            continue;
        };
        return Some(token);
    }
    None
}

/// Highlights a block that only grows, parsing each finished line once.
#[derive(Clone)]
pub struct Highlighter {
    lang: String,
    grammar: Option<&'static str>,
    set: Option<Arc<Set>>,
    state: Option<(ParseState, ScopeStack)>,
    /// The source parsed so far, which ends at a line break.
    done: String,
    /// The unfinished line parsed after `done`.
    tail: String,
    spans: Spans,
    settled: usize,
}

impl Highlighter {
    /// `lang` is the fence label. An empty one is guessed from the first code seen.
    pub fn new(lang: &str) -> Self {
        Highlighter {
            lang: lang.to_ascii_lowercase(),
            grammar: grammar(lang),
            set: None,
            state: None,
            done: String::new(),
            tail: String::new(),
            spans: Vec::new(),
            settled: 0,
        }
    }

    fn resolve(&mut self, code: &str) {
        if self.lang.is_empty()
            && let Some(found) = guess(code)
        {
            self.lang = found.into();
            self.grammar = grammar(found);
        }
    }

    /// Whether [`Highlighter::update`] can run without first reading or
    /// priming the grammars, which takes too long for the main thread.
    pub fn ready(&mut self, code: &str) -> bool {
        self.resolve(code);
        let Some(name) = self.grammar.filter(|_| code.len() <= MAX_CODE) else {
            return true;
        };
        if self.set.is_none() {
            self.set = primed(name);
        }
        self.set.is_some()
    }

    /// The spans already worked out for `code`, and whether they cover all of
    /// it. Parses nothing, so it is cheap on any thread.
    pub fn known(&mut self, code: &str) -> (Spans, bool) {
        self.resolve(code);
        if self.grammar.is_none() || code.len() > MAX_CODE {
            return (Spans::new(), true);
        }
        let Some(rest) = code.strip_prefix(self.done.as_str()) else {
            return (Spans::new(), false);
        };
        let tailed = rest.starts_with(self.tail.as_str());
        let end = self.done.len() + if tailed { self.tail.len() } else { 0 };
        let spans = self.spans.iter().filter(|(r, _)| r.end <= end);
        (spans.cloned().collect(), tailed && end == code.len())
    }

    /// Does the slow first part of highlighting `code`. For a background thread.
    pub fn prepare(&mut self, code: &str) {
        self.resolve(code);
        if let Some(name) = self.grammar {
            let set = self.set.get_or_insert_with(|| load(name)).clone();
            if !lock(&set.primed).contains(&name) {
                Highlighter::new(&self.lang).update(SAMPLE);
                lock(&set.primed).push(name);
            }
        }
        self.update(code);
    }

    pub fn update(&mut self, code: &str) -> &Spans {
        self.resolve(code);
        if self.lang.is_empty() {
            return &self.spans;
        }
        let Some(name) = self.grammar.filter(|_| code.len() <= MAX_CODE) else {
            self.spans.clear();
            return &self.spans;
        };
        let set = self.set.get_or_insert_with(|| load(name)).clone();
        let Some(reference) = syntax(&set.syntaxes, name) else {
            self.spans.clear();
            return &self.spans;
        };
        if !code.starts_with(self.done.as_str()) {
            self.state = None;
            self.done.clear();
            self.settled = 0;
        }
        self.tail.clear();
        self.spans.truncate(self.settled);
        let (mut parse, mut stack) = self
            .state
            .clone()
            .unwrap_or_else(|| (ParseState::new(reference), ScopeStack::new()));
        let mut at = self.done.len();
        for line in code[at..].split_inclusive('\n') {
            let complete = line.ends_with('\n');
            let owned;
            let text = if complete {
                line
            } else {
                owned = format!("{line}\n");
                &owned
            };
            // The unfinished last line is parsed on a copy of the state.
            let saved = (!complete).then(|| (parse.clone(), stack.clone()));
            if line.len() <= MAX_LINE {
                line_spans(
                    &set.syntaxes,
                    &self.lang,
                    (&mut parse, &mut stack),
                    text,
                    at,
                    line.len(),
                    &mut self.spans,
                );
            }
            at += line.len();
            if let Some((p, s)) = saved {
                parse = p;
                stack = s;
                self.tail.push_str(line);
            } else {
                self.done.push_str(line);
                self.settled = self.spans.len();
            }
        }
        self.state = Some((parse, stack));
        &self.spans
    }
}

fn line_spans(
    syntaxes: &SyntaxSet,
    lang: &str,
    (parse, stack): (&mut ParseState, &mut ScopeStack),
    text: &str,
    base: usize,
    limit: usize,
    out: &mut Spans,
) {
    let Ok(ops) = parse.parse_line(text, syntaxes) else {
        return;
    };
    let mut from = 0;
    let mut push = |stack: &ScopeStack, a: usize, b: usize| {
        let (a, b) = (a.min(limit), b.min(limit));
        if a >= b {
            return;
        }
        let word = text.get(a..b).unwrap_or("").trim();
        if word.is_empty() {
            return;
        }
        if let Some(token) = classify(stack, word, lang) {
            match out.last_mut() {
                Some((r, t)) if *t == token && r.end == base + a => r.end = base + b,
                _ => out.push((base + a..base + b, token)),
            }
        }
    };
    for (at, op) in ops {
        push(stack, from, at);
        from = at;
        let _ = stack.apply(&op);
    }
    push(stack, from, text.len());
}

/// Highlights a whole block once.
pub fn highlight(code: &str, lang: &str) -> Spans {
    Highlighter::new(lang).update(code).clone()
}

/// Lines that reach the common patterns of the languages, run once over each so
/// that a block still growing does not compile them as it goes.
const SAMPLE: &str = "// note\nimport a from 'b';\npub fn f<T>(x: &str) -> u32 { let n = 1.5; \"s\" }\n\
    export const g = async (y: number): Promise<void> => { if (y) return new Map(); };\n\
    class C:\n    def m(self, *a): return f'{a}' # x\n\
    func (s *S) Do() error { return fmt.Errorf(\"%w\", err) }\n\
    for f in *.go; do echo \"$f\" --flag=1; done\n{\"k\": [true, null, 2]}\nkey: value\n";

#[cfg(test)]
mod tests {
    use super::*;

    // Markdown has a set to itself, so no other test holds it.
    #[test]
    fn a_grammar_is_prepared_then_freed_once_unused() {
        let code = "# Title\n\n`code` and *more*\n";
        let mut block = Highlighter::new("md");
        assert!(!block.ready(code));
        block.prepare(code);
        assert!(block.ready(code));
        assert!(Highlighter::new("markdown").ready(code));
        trim(Duration::ZERO);
        assert!(Highlighter::new("md").ready(code), "freed while in use");
        assert_eq!(block.update(code).clone(), highlight(code, "md"));
        drop(block);
        trim(Duration::ZERO);
        assert!(!Highlighter::new("md").ready(code));
    }

    #[test]
    fn known_spans_stop_where_the_parse_did() {
        let mut block = Highlighter::new("json");
        assert!(!block.known("[1,\n2").1);
        block.update("[1,\n2");
        let (spans, all) = block.known("[1,\n2");
        assert!(all && spans == highlight("[1,\n2", "json"));
        let (more, all) = block.known("[1,\n23,\n4]");
        assert!(!all && more == spans);
        assert_eq!(block.known("{}"), (Spans::new(), false));
    }

    #[test]
    fn code_with_no_grammar_is_always_ready() {
        assert!(Highlighter::new("nothing").ready("x"));
        assert!(Highlighter::new("").ready("plain words"));
    }
}
