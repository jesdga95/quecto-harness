use text_md::plain;
use text_md::{Block, Inline, Options, parse, safe_url, to_html};

fn html(source: &str) -> String {
    to_html(&parse(source, Options::default()))
}

#[test]
fn model_html_is_text() {
    assert_eq!(
        html("<script>alert(1)</script>"),
        "<div>&lt;script&gt;alert(1)&lt;/script&gt;</div>"
    );
    assert!(html("a <b onclick=x>b</b>").contains("&lt;b onclick=x&gt;"));
}

#[test]
fn only_safe_addresses_link() {
    for bad in [
        "javascript:alert(1)",
        "JaVa\tScript:x",
        "data:text/html,x",
        "//evil.example",
        "file:///etc/x",
        "vbscript:x",
        "",
    ] {
        assert_eq!(safe_url(bad), None, "{bad}");
    }
    for good in [
        "https://a.example/x",
        "HTTP://A",
        "mailto:a@b.c",
        "docs/a",
        "#x",
    ] {
        assert!(safe_url(good).is_some(), "{good}");
    }
    assert!(!html("[x](javascript:alert(1)) ![y](data:text/html,z)").contains("href"));
}

#[test]
fn images_are_links() {
    assert_eq!(
        html("![cat](http://a.example/c.png)"),
        "<p><a href=\"http://a.example/c.png\">cat</a></p>"
    );
}

#[test]
fn unclosed_constructs_stay_literal() {
    for source in [
        "a $x and more",
        "**bold",
        "`code",
        "$$\n\\frac",
        "\\(x",
        "| a | b |",
        "[x](http://",
    ] {
        let blocks = parse(source, Options::default());
        let Some(Block::Paragraph(inlines)) = blocks.first() else {
            panic!("{source}: {blocks:?}");
        };
        assert!(
            inlines.iter().all(|i| !matches!(i, Inline::Math(..))),
            "{source}: {inlines:?}"
        );
    }
    assert!(matches!(
        &parse("```rs\nfn", Options::default())[..],
        [Block::Code { .. }]
    ));
}

#[test]
fn math_keeps_out_of_prices_and_code() {
    assert!(!html("costs $5 and $10 today").contains("<math"));
    assert_eq!(html("`$x$`"), "<p><code>$x$</code></p>");
    assert_eq!(html("    $x$"), "<pre><code>$x$</code></pre>");
    assert!(
        matches!(&parse("$$a+b$$", Options::default())[..], [Block::Math(f)] if f.tex == "a+b")
    );
    assert!(matches!(
        &parse("$$\n```\n$$", Options::default())[0],
        Block::Paragraph(_)
    ));
    // A private use character cannot forge a formula slot.
    assert_eq!(html("\u{E000}0\u{E001} $y$").matches('$').count(), 2);
}

/// A small generator, so a failure repeats.
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const PARTS: &[&str] = &[
    "a", " ", "  ", "\n", "\n\n", "`", "``", "```", "~~~", "$", "$$", "\\", "\\(", "\\)", "\\[",
    "\\]", "*", "**", "_", "~", "[", "]", "(", ")", "<", ">", "!", "|", "-", "#", "1.", "> ", "- ",
    "    ", "\t", "http://", "www.", "@", ".rs", ":12", "&amp;", "&", "é", "中", "😀", "\u{E000}",
    "\u{E001}", "\u{202e}", "\0", "\r", "<div>", "</div>", "<!--", "[x]", "|---|", ":-", "=", "\"",
    "'", "file://", "%", "%e", "{", "}", "^",
];

#[test]
fn typed_text_links_only_quoted_files() {
    let blocks = plain(
        "see @src/a.rs:3, not a@b.rs or @someone <b>",
        Options { files: true },
    );
    let html = text_md::to_html(&blocks);
    assert_eq!(
        html,
        "<p style=\"white-space:pre-wrap\">see <code>a.rs</code>, not a@b.rs or @someone &lt;b&gt;</p>"
    );
}

#[test]
fn fuzz_never_panics() {
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let rounds = std::env::var("FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000);
    for _ in 0..rounds {
        let source: String = (0..rng.next(60))
            .map(|_| PARTS[rng.next(PARTS.len())])
            .collect();
        let _ = html(&source);
        // Every prefix a stream could show.
        let cut = (0..=source.len())
            .rev()
            .find(|&i| source.is_char_boundary(i) && i <= rng.next(source.len() + 1));
        let _ = html(&source[..cut.unwrap_or(0)]);
        let _ = plain(&source, Options { files: true });
    }
}

#[test]
fn deep_and_huge_input_is_bounded() {
    let cases = [
        "> ".repeat(50_000) + "x",
        "- ".repeat(20_000) + "x",
        (0..2_000).map(|i| " ".repeat(i) + "- x\n").collect(),
        "*".repeat(50_000) + "x" + &"*".repeat(50_000),
        "[".repeat(50_000),
        "](".repeat(50_000),
        "`a``".repeat(30_000),
        "$x ".repeat(30_000),
        "\\(".repeat(50_000),
        format!(
            "{}\n{}\n{}",
            "|a".repeat(5_000),
            "|-".repeat(5_000),
            "|x\n".repeat(5_000)
        ),
        format!("|a|b|c|\n|-|-|-|\n{}", "|x|y|z|\n".repeat(20_000)),
        "a".repeat(2_000_000),
    ];
    for source in cases {
        let start = std::time::Instant::now();
        let _ = html(&source);
        let took = start.elapsed();
        assert!(
            took.as_secs() < 20,
            "{took:?} for {:?}",
            &source[..40.min(source.len())]
        );
    }
}
