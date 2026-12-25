//! Regular expressions with RE2's syntax: which ones compile, and what \d, \w,
//! \s and \b mean, which is ASCII. An expression is rewritten atom by atom for
//! the regex crate. Only whether a line matches is kept, so captures and lazy
//! repetition are dropped.

use std::fmt::Write;

/// The expression for the regex crate, to be compiled ignoring case. None when
/// RE2 refuses the expression.
pub fn translate(expr: &str) -> Option<String> {
    let mut p = Parser {
        rest: expr,
        flags: Flags {
            fold: true,
            ..Flags::default()
        },
        groups: vec![Group::default()],
        nodes: 0,
    };
    p.run()?;
    let whole = p.groups.pop()?.close();
    (p.groups.is_empty() && p.within_limits(&whole)).then_some(whole.text)
}

/// The most copies nested repetitions may make of one thing.
const MAX_REPEAT: i64 = 1000;
const MAX_HEIGHT: usize = 1000;
const MAX_SIZE: i64 = (128 << 20) / 40;

/// Matches nothing.
const NEVER: &str = "[a&&b]";

#[derive(Clone, Copy, Default)]
struct Flags {
    fold: bool,
    multiline: bool,
    dot_newline: bool,
}

/// A parsed piece, with what the limits are measured on.
struct Item {
    text: String,
    /// The most copies repetitions make of anything in it.
    copies: i64,
    size: i64,
    height: usize,
}

impl Item {
    fn atom(text: String) -> Self {
        Item {
            text,
            copies: 1,
            size: 1,
            height: 1,
        }
    }

    /// Several pieces as one, joined by a separator.
    fn join(mut items: Vec<Item>, separator: &str) -> Item {
        if items.len() == 1
            && let Some(only) = items.pop()
        {
            return only;
        }
        let extra = if separator.is_empty() {
            0
        } else {
            items.len() as i64 - 1
        };
        Item {
            copies: items.iter().map(|i| i.copies).max().unwrap_or(1),
            size: (items.iter().map(|i| i.size).sum::<i64>() + extra).max(1),
            height: 1 + items.iter().map(|i| i.height).max().unwrap_or(0),
            text: items
                .into_iter()
                .map(|i| i.text)
                .collect::<Vec<_>>()
                .join(separator),
        }
    }
}

#[derive(Default)]
struct Group {
    /// The flags to go back to, and whether the group captures.
    outer: Flags,
    captures: bool,
    done: Vec<Item>,
    sequence: Vec<Item>,
}

impl Group {
    fn bar(&mut self) {
        let sequence = std::mem::take(&mut self.sequence);
        self.done.push(Item::join(sequence, ""));
    }

    fn close(mut self) -> Item {
        self.bar();
        Item::join(self.done, "|")
    }
}

struct Parser<'a> {
    rest: &'a str,
    flags: Flags,
    groups: Vec<Group>,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn eat(&mut self, prefix: &str) -> bool {
        match self.rest.strip_prefix(prefix) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn within_limits(&self, item: &Item) -> bool {
        item.size <= MAX_SIZE && (self.nodes < MAX_HEIGHT || item.height <= MAX_HEIGHT)
    }

    fn push(&mut self, item: Item) -> Option<()> {
        self.nodes += 1;
        let ok = self.within_limits(&item);
        self.groups.last_mut()?.sequence.push(item);
        ok.then_some(())
    }

    fn atom(&mut self, text: &str) -> Option<()> {
        self.push(Item::atom(text.to_owned()))
    }

    /// An atom whose letters match either case only while the flag is on.
    fn cased(&mut self, text: String) -> Option<()> {
        let text = if self.flags.fold {
            text
        } else {
            format!("(?-i:{text})")
        };
        self.push(Item::atom(text))
    }

    fn literal(&mut self, c: u32) -> Option<()> {
        match char::from_u32(c) {
            Some(c) => self.cased(regex::escape(c.encode_utf8(&mut [0; 4]))),
            None => self.atom(NEVER),
        }
    }

    fn run(&mut self) -> Option<()> {
        // Whether the piece before was a repetition, which another may not follow.
        let mut repeated = false;
        while let Some(c) = self.rest.chars().next() {
            let was_repeated = std::mem::take(&mut repeated);
            match c {
                '(' => self.open()?,
                ')' => {
                    self.next();
                    let group = self.groups.pop()?;
                    self.flags = group.outer;
                    let captures = group.captures;
                    let mut item = group.close();
                    // The outermost group is not one a bracket opened.
                    if self.groups.is_empty() {
                        return None;
                    }
                    item.text = format!("(?:{})", item.text);
                    if captures {
                        item.size += 2;
                        item.height += 1;
                    }
                    self.push(item)?;
                }
                '|' => {
                    self.next();
                    self.groups.last_mut()?.bar();
                }
                '^' => {
                    self.next();
                    self.atom(if self.flags.multiline {
                        "(?m:^)"
                    } else {
                        r"\A"
                    })?;
                }
                '$' => {
                    self.next();
                    self.atom(if self.flags.multiline {
                        "(?m:$)"
                    } else {
                        r"\z"
                    })?;
                }
                '.' => {
                    self.next();
                    self.atom(if self.flags.dot_newline {
                        "(?s:.)"
                    } else {
                        "."
                    })?;
                }
                '[' => self.class()?,
                '*' | '+' | '?' => {
                    self.next();
                    let (min, max) = match c {
                        '*' => (0, None),
                        '+' => (1, None),
                        _ => (0, Some(1)),
                    };
                    self.repeat(was_repeated, min, max, &c.to_string())?;
                    repeated = true;
                }
                '{' => match counted(self.rest) {
                    Some((min, max, rest)) => {
                        if min > MAX_REPEAT || max.is_some_and(|m| m > MAX_REPEAT || min > m) {
                            return None;
                        }
                        let sign = &self.rest[..self.rest.len() - rest.len()];
                        self.rest = rest;
                        self.repeat(was_repeated, min, max, sign)?;
                        repeated = true;
                    }
                    None => {
                        self.next();
                        self.literal(u32::from('{'))?;
                    }
                },
                '\\' => self.escape()?,
                _ => {
                    self.next();
                    self.literal(u32::from(c))?;
                }
            }
        }
        Some(())
    }

    fn open(&mut self) -> Option<()> {
        let mut group = Group {
            outer: self.flags,
            captures: true,
            ..Group::default()
        };
        if !self.rest.starts_with("(?") {
            self.next();
            self.groups.push(group);
            return Some(());
        }
        let named = self
            .rest
            .strip_prefix("(?P<")
            .or_else(|| self.rest.strip_prefix("(?<"));
        if let Some(name) = named {
            let (name, rest) = name.split_once('>')?;
            if name.is_empty() || !name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) {
                return None;
            }
            self.rest = rest;
            self.groups.push(group);
            return Some(());
        }
        self.rest = &self.rest[2..];
        let (mut on, mut negated, mut any) = (true, false, true);
        let mut flags = self.flags;
        loop {
            match self.next()? {
                'i' => (flags.fold, any) = (on, true),
                'm' => (flags.multiline, any) = (on, true),
                's' => (flags.dot_newline, any) = (on, true),
                'U' => any = true,
                '-' if !negated => (on, negated, any) = (false, true, false),
                c @ (':' | ')') if any => {
                    if c == ':' {
                        group.captures = false;
                        self.groups.push(group);
                    }
                    self.flags = flags;
                    return Some(());
                }
                _ => return None,
            }
        }
    }

    fn repeat(&mut self, was_repeated: bool, min: i64, max: Option<i64>, sign: &str) -> Option<()> {
        self.eat("?");
        if was_repeated {
            return None;
        }
        let item = self.groups.last_mut()?.sequence.last_mut()?;
        item.text = format!("(?:{}){sign}", item.text);
        item.height += 1;
        if sign.starts_with('{') {
            let most = max.unwrap_or(min);
            // Nothing in a thing repeated zero times counts.
            item.copies = if max == Some(0) {
                1
            } else {
                item.copies * most.max(1)
            };
            if (min >= 2 || most >= 2) && item.copies > MAX_REPEAT {
                return None;
            }
            item.size = match max {
                Some(max) => max * item.size + max - min,
                None if min == 0 => 2 + item.size,
                None => 1 + min * item.size,
            };
            item.size = item.size.max(1);
        } else {
            item.size += if sign == "*" { 2 } else { 1 };
        }
        self.nodes += 1;
        let (size, height) = (item.size, item.height);
        (size <= MAX_SIZE && (self.nodes < MAX_HEIGHT || height <= MAX_HEIGHT)).then_some(())
    }

    fn escape(&mut self) -> Option<()> {
        for (sign, atom) in [
            (r"\A", r"\A"),
            (r"\b", r"(?-u:\b)"),
            (r"\B", r"(?-u:\B)"),
            (r"\z", r"\z"),
        ] {
            if self.eat(sign) {
                return self.atom(atom);
            }
        }
        if self.eat(r"\Q") {
            let (text, rest) = self.rest.split_once(r"\E").unwrap_or((self.rest, ""));
            self.rest = rest;
            return text.chars().try_for_each(|c| self.literal(u32::from(c)));
        }
        if let Some(class) = self.named_class()? {
            return self.cased(format!("[{class}]"));
        }
        let c = self.escaped_char()?;
        self.literal(c)
    }

    /// A class named by an escape, for inside brackets. The outer None is an
    /// expression that is refused.
    fn named_class(&mut self) -> Option<Option<String>> {
        let class = match self.rest.as_bytes() {
            [b'\\', b'p' | b'P', ..] => return self.unicode_class().map(Some),
            [b'\\', b'd', ..] => "0-9",
            [b'\\', b'D', ..] => "[^0-9]",
            [b'\\', b's', ..] => r"\t\n\f\r\x20",
            [b'\\', b'S', ..] => r"[^\t\n\f\r\x20]",
            [b'\\', b'w', ..] => "0-9A-Za-z_",
            [b'\\', b'W', ..] => "[^0-9A-Za-z_]",
            _ => return Some(None),
        };
        self.rest = &self.rest[2..];
        Some(Some(class.to_owned()))
    }

    fn unicode_class(&mut self) -> Option<String> {
        let mut negated = self.rest.starts_with(r"\P");
        self.rest = &self.rest[2..];
        let name = if self.eat("{") {
            let (name, rest) = self.rest.split_once('}')?;
            self.rest = rest;
            name.to_owned()
        } else {
            self.next()?.to_string()
        };
        let name = match name.strip_prefix('^') {
            Some(name) => {
                negated = !negated;
                name
            }
            None => &name,
        };
        let mut wanted = String::new();
        for c in name.chars().filter(|c| !matches!(c, '_' | '-' | ' ')) {
            wanted.push(if wanted.is_empty() {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            });
        }
        let class = NAMES.split_ascii_whitespace().find_map(|entry| {
            let (name, class) = entry.split_once('=').unwrap_or((entry, entry));
            (name == wanted).then_some(class)
        })?;
        Some(match (class, negated) {
            // No text holds a surrogate.
            ("Cs", false) => NEVER.to_owned(),
            ("Cs", true) => r"\p{Any}".to_owned(),
            (_, false) => format!(r"\p{{{class}}}"),
            (_, true) => format!(r"\P{{{class}}}"),
        })
    }

    /// One escaped character, as its code point.
    fn escaped_char(&mut self) -> Option<u32> {
        self.next()?;
        let c = self.next()?;
        let octal = |r: &str| {
            r.chars()
                .next()
                .filter(|c| matches!(c, '0'..='7'))
                .and_then(|c| c.to_digit(8))
        };
        match c {
            '1'..='7' if octal(self.rest).is_none() => None,
            '0'..='7' => {
                let mut value = c.to_digit(8)?;
                for _ in 0..2 {
                    let Some(digit) = octal(self.rest) else { break };
                    value = value * 8 + digit;
                    self.next();
                }
                Some(value)
            }
            'x' if self.eat("{") => {
                let (digits, rest) = self.rest.split_once('}')?;
                self.rest = rest;
                let mut value = 0u32;
                for c in digits.chars() {
                    value = value * 16 + c.to_digit(16)?;
                    if value > u32::from(char::MAX) {
                        return None;
                    }
                }
                (!digits.is_empty()).then_some(value)
            }
            'x' => Some(self.next()?.to_digit(16)? * 16 + self.next()?.to_digit(16)?),
            'a' => Some(7),
            'f' => Some(12),
            'n' => Some(10),
            'r' => Some(13),
            't' => Some(9),
            'v' => Some(11),
            c if c.is_ascii() && !c.is_ascii_alphanumeric() => Some(u32::from(c)),
            _ => None,
        }
    }

    fn class(&mut self) -> Option<()> {
        self.next();
        let negated = self.eat("^");
        let mut members = String::new();
        let mut first = true;
        while first || !self.rest.starts_with(']') {
            first = false;
            if self.rest.starts_with("[:")
                && let Some(end) = self.rest[2..].find(":]")
            {
                let name = &self.rest[2..2 + end];
                if !POSIX.contains(&name.strip_prefix('^').unwrap_or(name)) {
                    return None;
                }
                write!(members, "[:{name}:]").ok()?;
                self.rest = &self.rest[end + 4..];
                continue;
            }
            if let Some(class) = self.named_class()? {
                members.push_str(&class);
                continue;
            }
            let low = self.class_char()?;
            let mut high = low;
            if self.rest.len() >= 2 && self.rest.starts_with('-') && !self.rest.starts_with("-]") {
                self.next();
                high = self.class_char()?;
                if high < low {
                    return None;
                }
            }
            // A range skips the surrogates, which no text holds.
            let low = if (0xd800..0xe000).contains(&low) {
                0xe000
            } else {
                low
            };
            let high = if (0xd800..0xe000).contains(&high) {
                0xd7ff
            } else {
                high
            };
            if low <= high {
                write!(members, r"\x{{{low:x}}}-\x{{{high:x}}}").ok()?;
            }
        }
        self.next();
        let sign = if negated { "^" } else { "" };
        match (members.is_empty(), negated) {
            (true, false) => self.atom(NEVER),
            (true, true) => self.atom("(?s:.)"),
            _ => self.cased(format!("[{sign}{members}]")),
        }
    }

    fn class_char(&mut self) -> Option<u32> {
        if self.rest.starts_with('\\') {
            self.escaped_char()
        } else {
            self.next().map(u32::from)
        }
    }
}

/// Reads {n}, {n,} or {n,m}. Any other brace is itself. A number too large to
/// hold is still a number.
fn counted(text: &str) -> Option<(i64, Option<i64>, &str)> {
    let int = |s: &str| -> Option<(i64, usize)> {
        let len = s.bytes().take_while(u8::is_ascii_digit).count();
        let leading_zero = len > 1 && s.starts_with('0');
        (len > 0 && !leading_zero).then(|| (s[..len].parse().unwrap_or(i64::MAX), len))
    };
    let rest = text.strip_prefix('{')?;
    let (min, len) = int(rest)?;
    let rest = &rest[len..];
    let Some(rest) = rest.strip_prefix(',') else {
        return Some((min, Some(min), rest.strip_prefix('}')?));
    };
    if let Some(rest) = rest.strip_prefix('}') {
        return Some((min, None, rest));
    }
    let (max, len) = int(rest)?;
    Some((min, Some(max), rest[len..].strip_prefix('}')?))
}

const POSIX: &[&str] = &[
    "alnum", "alpha", "ascii", "blank", "cntrl", "digit", "graph", "lower", "print", "punct",
    "space", "upper", "word", "xdigit",
];

/// The Unicode classes RE2 knows, each with the regex crate's name for it where
/// the two differ. Scripts of two words are not among them.
const NAMES: &str = "
Adlam Ahom Any Arabic Armenian Ascii=ASCII Assigned Avestan Balinese Bamum Batak Bengali
Bhaiksuki Bopomofo Brahmi Braille Buginese Buhid C Carian Casedletter=LC Cc Cf Chakma Cham
Cherokee Chorasmian Closepunctuation=Pe Cn Cntrl=Cc Co Combiningmark=M Common
Connectorpunctuation=Pc Control=Cc Coptic Cs Cuneiform Currencysymbol=Sc Cypriot Cyrillic
Dashpunctuation=Pd Decimalnumber=Nd Deseret Devanagari Digit=Nd Dogra Duployan Elbasan Elymaic
Enclosingmark=Me Ethiopic Finalpunctuation=Pf Format=Cf Georgian Glagolitic Gothic Grantha
Greek Gujarati Gurmukhi Han Hangul Hanunoo Hatran Hebrew Hiragana Inherited
Initialpunctuation=Pi Javanese Kaithi Kannada Katakana Kawi Kharoshthi Khmer Khojki Khudawadi L
Lao Latin Lc=LC Lepcha Letter=L Letternumber=Nl Limbu Lineseparator=Zl Lisu Ll Lm Lo
Lowercaseletter=Ll Lt Lu Lycian Lydian M Mahajani Makasar Malayalam Mandaic Manichaean Marchen
Mark=M Mathsymbol=Sm Mc Me Medefaidrin Miao Mn Modi Modifierletter=Lm Modifiersymbol=Sk
Mongolian Mro Multani Myanmar N Nabataean Nandinagari Nd Newa Nko Nl No Nonspacingmark=Mn
Number=N Nushu Ogham Openpunctuation=Ps Oriya Osage Osmanya Other=C Otherletter=Lo
Othernumber=No Otherpunctuation=Po Othersymbol=So P Palmyrene Paragraphseparator=Zp Pc Pd Pe Pf
Phoenician Pi Po Privateuse=Co Ps Punct=P Punctuation=P Rejang Runic S Samaritan Saurashtra Sc
Separator=Z Sharada Shavian Siddham Sinhala Sk Sm So Sogdian Soyombo Spaceseparator=Zs
Spacingmark=Mc Sundanese Surrogate=Cs Symbol=S Syriac Tagalog Tagbanwa Takri Tamil Tangsa
Tangut Telugu Thaana Thai Tibetan Tifinagh Tirhuta Titlecaseletter=Lt Toto Ugaritic
Unassigned=Cn Uppercaseletter=Lu Vai Vithkuqi Wancho Yezidi Yi Z Zl Zp Zs";
