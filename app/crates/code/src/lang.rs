//! What a file name says about its language.

/// The language a path implies, or an empty string when nothing is known.
pub fn language_of_path(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    match name.rfind('.') {
        Some(dot) if dot > 0 => by_extension(&name[dot + 1..]),
        // Makefile and Dockerfile are named rather than suffixed.
        _ => match name.as_str() {
            "makefile" => "makefile",
            "dockerfile" => "dockerfile",
            "gemfile" | "rakefile" => "ruby",
            _ => "",
        },
    }
}

fn by_extension(extension: &str) -> &'static str {
    match extension {
        "bash" | "sh" | "zsh" => "bash",
        "c" | "h" => "c",
        "cc" | "cpp" | "hpp" => "cpp",
        "cjs" | "js" | "jsx" | "mjs" => "javascript",
        "conf" | "ini" | "toml" => "ini",
        "cs" => "csharp",
        "css" | "scss" => "css",
        "diff" | "patch" => "diff",
        "go" => "go",
        "htm" | "html" | "svelte" | "svg" | "vue" | "xml" => "xml",
        "java" => "java",
        "json" => "json",
        "kt" => "kotlin",
        "lua" => "lua",
        "markdown" | "md" => "markdown",
        "mk" => "makefile",
        "php" => "php",
        "py" => "python",
        "rb" => "ruby",
        "rs" => "rust",
        "sql" => "sql",
        "swift" => "swift",
        "ts" | "tsx" => "typescript",
        "yaml" | "yml" => "yaml",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_names_its_language() {
        assert_eq!(language_of_path("a/b.d/Makefile"), "makefile");
        assert_eq!(language_of_path("x/App.SVELTE"), "xml");
        assert_eq!(language_of_path(".zshrc"), "");
    }
}
