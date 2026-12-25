//! Prints each markdown file of a folder as canonical HTML, for comparison
//! with another renderer.

use text_md::{Block, Inline, Options, Style, escape_html as esc, parse};

fn inlines(items: &[Inline]) -> String {
    let wrap = |s: &Style, mut t: String| {
        for (on, tag) in [
            (s.code, "code"),
            (s.strike, "del"),
            (s.emphasis, "em"),
            (s.strong, "strong"),
        ] {
            if on {
                t = format!("<{tag}>{t}</{tag}>");
            }
        }
        match &s.link {
            Some(l) => format!("<a href=\"{}\">{t}</a>", esc(&l.url)),
            None => t,
        }
    };
    items
        .iter()
        .map(|i| match i {
            Inline::Text(t, s) => wrap(s, esc(t)),
            Inline::Break => "<br>".into(),
            Inline::Math(f, s) => wrap(s, format!("<math>{}</math>", esc(&f.tex))),
            Inline::File {
                file, label, style, ..
            } => wrap(
                style,
                format!("<file p=\"{}\">{}</file>", esc(&file.path), esc(label)),
            ),
        })
        .collect()
}

fn blocks(list: &[Block]) -> String {
    list.iter()
        .map(|b| match b {
            Block::Paragraph(i) => format!("<p>{}</p>", inlines(i)),
            Block::Heading(n, i) => format!("<h{n}>{}</h{n}>", inlines(i)),
            Block::Code { lang, text } => format!("<pre lang=\"{lang}\">{}</pre>", esc(text)),
            Block::Math(f) => format!("<math>{}</math>", esc(&f.tex)),
            Block::Quote(b) => format!("<blockquote>{}</blockquote>", blocks(b)),
            Block::Rule => "<hr>".into(),
            Block::Raw(t) => esc(t),
            Block::Plain(i) => inlines(i),
            Block::List(l) => {
                let tag = if l.start.is_some() { "ol" } else { "ul" };
                let start = match l.start {
                    Some(n) if n != 1 => format!(" start=\"{n}\""),
                    _ => String::new(),
                };
                let items: String = l
                    .items
                    .iter()
                    .map(|item| {
                        let mark = match item.task {
                            Some(true) => "[x]",
                            Some(false) => "[ ]",
                            None => "",
                        };
                        let body: String = item
                            .blocks
                            .iter()
                            .map(|b| match b {
                                Block::Paragraph(i) if l.tight => inlines(i),
                                b => blocks(std::slice::from_ref(b)),
                            })
                            .collect();
                        format!("<li>{mark}{body}</li>")
                    })
                    .collect();
                format!("<{tag}{start}>{items}</{tag}>")
            }
            Block::Table(t) => {
                let row = |c: &[Vec<Inline>], tag: &str| {
                    let cells: String = c
                        .iter()
                        .map(|c| format!("<{tag}>{}</{tag}>", inlines(c)))
                        .collect();
                    format!("<tr>{cells}</tr>")
                };
                let body: String = t.rows.iter().map(|r| row(r, "td")).collect();
                format!("<table>{}{body}</table>", row(&t.head, "th"))
            }
        })
        .collect()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(from), Some(to)) = (args.next(), args.next()) else {
        eprintln!("Give an input folder and an output folder.");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&to).expect("create output folder");
    for entry in std::fs::read_dir(from).expect("read input folder") {
        let path = entry.expect("read entry").path();
        let source = std::fs::read_to_string(&path).expect("read file");
        let out = path
            .file_stem()
            .expect("file name")
            .to_string_lossy()
            .into_owned();
        std::fs::write(
            format!("{to}/{out}.html"),
            blocks(&parse(&source, Options::default())),
        )
        .expect("write file");
    }
}
