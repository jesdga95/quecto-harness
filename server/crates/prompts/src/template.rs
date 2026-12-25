//! Renders the prompt templates. The syntax is the part of Go's text/template
//! the prompt files use: fields, if, else, range, has, and, not, gt and the
//! {{- trim marker. Values are inserted as they are and never parsed.

pub enum Value<'a> {
    Text(&'a str),
    Int(i64),
    Flag(bool),
    List(Vec<Value<'a>>),
    Record(Fields<'a>),
}

pub type Fields<'a> = Vec<(&'static str, Value<'a>)>;

impl<'a> From<&'a str> for Value<'a> {
    fn from(v: &'a str) -> Self {
        Value::Text(v)
    }
}

impl<'a> From<&'a String> for Value<'a> {
    fn from(v: &'a String) -> Self {
        Value::Text(v)
    }
}

impl From<i64> for Value<'_> {
    fn from(v: i64) -> Self {
        Value::Int(v)
    }
}

impl From<bool> for Value<'_> {
    fn from(v: bool) -> Self {
        Value::Flag(v)
    }
}

impl<'a> From<&'a [String]> for Value<'a> {
    fn from(v: &'a [String]) -> Self {
        Value::List(v.iter().map(Value::from).collect())
    }
}

impl<'a> From<&'a Vec<String>> for Value<'a> {
    fn from(v: &'a Vec<String>) -> Self {
        Value::from(v.as_slice())
    }
}

impl Value<'_> {
    fn truthy(&self) -> bool {
        match self {
            Value::Text(s) => !s.is_empty(),
            Value::Int(n) => *n != 0,
            Value::Flag(b) => *b,
            Value::List(l) => !l.is_empty(),
            Value::Record(_) => true,
        }
    }
}

enum Token<'t> {
    Text(&'t str),
    Action(&'t str),
}

enum Node<'t> {
    Text(&'t str),
    Print(&'t str),
    If(&'t str, Vec<Node<'t>>, Vec<Node<'t>>),
    Range(&'t str, Vec<Node<'t>>),
}

/// Renders a template that is part of this crate, so a mistake in one is a
/// panic the tests reach.
pub fn render(template: &str, fields: Fields) -> String {
    let mut tokens = tokens(template).into_iter();
    let (nodes, end) = parse(&mut tokens);
    assert!(end.is_none(), "prompts: stray {end:?}");
    let mut out = String::with_capacity(template.len());
    write(&nodes, &Value::Record(fields), &mut out);
    out
}

fn tokens(mut rest: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    while let Some((text, after)) = rest.split_once("{{") {
        let (action, next) = after
            .split_once("}}")
            .expect("prompts: an action is not closed");
        let (text, action) = match action.strip_prefix("- ") {
            Some(action) => (text.trim_end_matches(crate::BLANK), action),
            None => (text, action),
        };
        out.push(Token::Text(text));
        out.push(Token::Action(action.trim()));
        rest = next;
    }
    out.push(Token::Text(rest));
    out
}

/// Reads nodes up to the end or else that closes them, which it returns.
fn parse<'t>(tokens: &mut std::vec::IntoIter<Token<'t>>) -> (Vec<Node<'t>>, Option<&'t str>) {
    let mut nodes = Vec::new();
    while let Some(token) = tokens.next() {
        let action = match token {
            Token::Text(text) => {
                nodes.push(Node::Text(text));
                continue;
            }
            Token::Action(action) => action,
        };
        if action == "end" || action == "else" {
            return (nodes, Some(action));
        }
        if let Some(cond) = action.strip_prefix("if ") {
            let (then, mut end) = parse(tokens);
            let mut other = Vec::new();
            if end == Some("else") {
                (other, end) = parse(tokens);
            }
            assert_eq!(end, Some("end"), "prompts: an if is not closed");
            nodes.push(Node::If(cond, then, other));
        } else if let Some(list) = action.strip_prefix("range ") {
            let (body, end) = parse(tokens);
            assert_eq!(end, Some("end"), "prompts: a range is not closed");
            nodes.push(Node::Range(list, body));
        } else {
            nodes.push(Node::Print(action));
        }
    }
    (nodes, None)
}

fn write(nodes: &[Node], dot: &Value, out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Print(field) => match lookup(field, dot) {
                Value::Text(s) => out.push_str(s),
                Value::Int(n) => out.push_str(&n.to_string()),
                _ => panic!("prompts: {field} is not text"),
            },
            Node::If(cond, then, other) => {
                write(if test(cond, dot) { then } else { other }, dot, out)
            }
            Node::Range(list, body) => match lookup(list, dot) {
                Value::List(items) => items.iter().for_each(|item| write(body, item, out)),
                _ => panic!("prompts: {list} is not a list"),
            },
        }
    }
}

fn lookup<'v, 'a>(field: &str, dot: &'v Value<'a>) -> &'v Value<'a> {
    if field == "." {
        return dot;
    }
    let name = field.strip_prefix('.');
    match (name, dot) {
        (Some(name), Value::Record(fields)) => fields.iter().find(|(n, _)| *n == name),
        _ => None,
    }
    .map(|(_, v)| v)
    .unwrap_or_else(|| panic!("prompts: no value for {field}"))
}

fn test(cond: &str, dot: &Value) -> bool {
    let args = split(cond);
    match args.as_slice() {
        [field] => lookup(field, dot).truthy(),
        ["not", arg] => !test(arg, dot),
        ["and", all @ ..] => all.iter().all(|arg| test(arg, dot)),
        ["has", name, list] => match lookup(list, dot) {
            Value::List(items) => items
                .iter()
                .any(|i| matches!(i, Value::Text(s) if *s == name.trim_matches('"'))),
            _ => panic!("prompts: {list} is not a list"),
        },
        ["gt", field, than] => match (lookup(field, dot), than.parse::<i64>()) {
            (Value::Int(n), Ok(than)) => *n > than,
            _ => panic!("prompts: cannot compare {field} with {than}"),
        },
        _ => panic!("prompts: cannot read the condition {cond}"),
    }
}

/// Splits a condition at its spaces, taking a parenthesised group as one
/// argument without its parentheses.
fn split(cond: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = cond.trim_start();
    while !rest.is_empty() {
        let (arg, next) = match rest.strip_prefix('(') {
            Some(group) => group
                .split_once(')')
                .expect("prompts: a group is not closed"),
            None => rest.split_once(' ').unwrap_or((rest, "")),
        };
        out.push(arg);
        rest = next.trim_start();
    }
    out
}
