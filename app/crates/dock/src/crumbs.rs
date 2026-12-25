//! The path row's folders, from the project root down to what is shown.

/// Characters the path row holds at the narrowest dock, separators included.
const BUDGET: usize = 40;

#[derive(Debug, PartialEq)]
pub(crate) struct Crumb {
    pub name: String,
    pub path: String,
    pub last: bool,
    /// Folders were left out before this one.
    pub gap: bool,
}

/// The root's label and the folders under it. A deep path drops its middle
/// folders so the file at the end stays readable.
pub(crate) fn crumbs(root: &str, rel: &str) -> (String, Vec<Crumb>) {
    let home = root
        .strip_prefix("/Users/")
        .map(|rest| rest.find('/').map_or("", |at| &rest[at..]))
        .map(|rest| format!("~{rest}"));
    let full = home.unwrap_or_else(|| root.to_owned());
    let parts: Vec<&str> = if rel.is_empty() {
        Vec::new()
    } else {
        rel.split('/').collect()
    };
    let mut kept: Vec<usize> = (0..parts.len()).collect();
    let width = |base: &str, kept: &[usize]| {
        base.len() + kept.iter().map(|&i| parts[i].len() + 1).sum::<usize>()
    };
    let label = if width(&full, &kept) > BUDGET {
        root.rsplit('/').next().unwrap_or(root).to_owned()
    } else {
        full
    };
    while kept.len() > 2 && width(&label, &kept) > BUDGET {
        kept.remove(1);
    }
    let list = kept
        .iter()
        .enumerate()
        .map(|(at, &i)| Crumb {
            name: parts[i].to_owned(),
            path: parts[..=i].join("/"),
            last: i == parts.len() - 1,
            gap: at > 0 && kept[at - 1] != i - 1,
        })
        .collect();
    (label, list)
}

#[cfg(test)]
mod tests {
    use super::crumbs;

    #[test]
    fn home_is_shortened_and_deep_paths_drop_their_middle() {
        let (label, list) = crumbs("/Users/demo/Projects/app", "src/main.rs");
        assert_eq!(label, "~/Projects/app");
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].path, "src/main.rs");
        assert!(list[1].last && !list[1].gap);

        let (label, list) = crumbs(
            "/Users/demo/Projects/app",
            "internal/server/handlers/session_stream.go",
        );
        assert_eq!(label, "app");
        let names: Vec<_> = list.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["internal", "handlers", "session_stream.go"]);
        assert!(list[1].gap && !list[2].gap);
        assert_eq!(list[2].path, "internal/server/handlers/session_stream.go");
    }
}
