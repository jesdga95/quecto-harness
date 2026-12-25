//! The messages' text as the selection sees it, whether or not a row is drawn.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::App;
use state::client::TranscriptItem as Item;
use state::quote::split_quotes;
use state::session::SessionData;
use state::steps::{step_desc, step_name};
use state::turns::is_long;
use text::{Place, Row, TextId};

use crate::rows::{self, Kind, Model, Opened};
use crate::view::{first_line, order};

/// The row one message is, the same wherever it is drawn.
pub fn text_id(item: &str) -> TextId {
    let mut hasher = DefaultHasher::new();
    item.hash(&mut hasher);
    TextId(hasher.finish())
}

/// Where a row that shows an item stands.
#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Open,
    /// A note or a steered message inside a fold.
    Said,
    Step,
}

enum Form {
    Reply {
        files: bool,
    },
    Typed,
    Prose,
    /// The passage's length, which the note follows.
    Quote(usize),
}

struct Part {
    id: TextId,
    place: Place,
    form: Form,
    text: String,
}

impl Part {
    fn row(&self) -> Row {
        let source = self.text.clone().into();
        match self.form {
            Form::Reply { files } => Row::Markdown { source, files },
            Form::Typed => Row::Typed {
                source,
                files: true,
            },
            Form::Prose => Row::Prose(source),
            Form::Quote(passage) => Row::Quote {
                text: source,
                passage,
            },
        }
    }
}

/// The text one item copies as, in the order it is drawn: a message's quoted
/// passages before what was typed. A closed long row gives its first line.
fn parts(item: &Item, i: usize, spot: Spot, opened: &Opened, title: &str) -> Vec<Part> {
    let part = |id: &str, at: u64, quotable: bool, form: Form, text: String| Part {
        id: text_id(id),
        place: Place {
            scope: 0,
            order: order(i, at),
            quotable,
        },
        form,
        text,
    };
    let closed =
        |id: &str, text: &str| spot == Spot::Said && is_long(text) && !opened.text.contains(id);
    match item {
        Item::Assistant(a) if !a.text.is_empty() => {
            let said = spot == Spot::Said;
            let text = if closed(&a.id, &a.text) {
                first_line(&a.text)
            } else {
                a.text.clone()
            };
            vec![part(&a.id, 0, !said, Form::Reply { files: !said }, text)]
        }
        Item::User(u) if !u.text.is_empty() => {
            if closed(&u.id, &u.text) {
                let line = first_line(&u.text);
                return vec![part(&u.id, 2, false, Form::Typed, line)];
            }
            let (quotes, body) = split_quotes(&u.text);
            let mut out: Vec<Part> = quotes
                .into_iter()
                .enumerate()
                .map(|(n, q)| {
                    let passage = q.text.len();
                    let text = if q.note.is_empty() {
                        q.text
                    } else {
                        format!("{}\n{}", q.text, q.note)
                    };
                    part(
                        &format!("{}#q{n}", u.id),
                        1,
                        false,
                        Form::Quote(passage),
                        text,
                    )
                })
                .collect();
            if !body.is_empty() {
                out.push(part(&u.id, 2, false, Form::Typed, body.to_string()));
            }
            out
        }
        Item::Tool(_)
        | Item::Reasoning(_)
        | Item::Permission(_)
        | Item::Report(_)
        | Item::Proc(_)
            if spot == Spot::Step =>
        {
            let (name, desc) = (step_name(item), step_desc(item, false, title));
            let line = if desc.is_empty() {
                name
            } else {
                format!("{name} \u{b7} {}", desc.replace('\n', " "))
            };
            let id = format!("step:{i}");
            vec![part(&id, 0, false, Form::Prose, line)]
        }
        _ => Vec::new(),
    }
}

/// What an item's rows were made of when they were last told.
#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    index: usize,
    spot: Spot,
    open: bool,
    len: usize,
}

#[derive(Default)]
pub struct Document {
    told: HashMap<TextId, (Stamp, Vec<TextId>)>,
    shown: Vec<TextId>,
}

/// What has to be said to the selection after a change.
pub struct Update {
    changed: Vec<(TextId, Place, Row)>,
    shown: Option<Vec<TextId>>,
}

impl Document {
    pub fn update(&mut self, session: &SessionData, model: &Model, opened: &Opened) -> Update {
        let items = &session.items;
        let mut visible = Vec::new();
        for row in &model.rows {
            match &row.kind {
                Kind::Item { item } => visible.push((*item, Spot::Open)),
                Kind::Step { item, .. } => visible.push((*item, Spot::Step)),
                Kind::Said { item } => visible.push((*item, Spot::Said)),
                Kind::Live { turn } => {
                    let Some(held) = model.turns.get(*turn) else {
                        continue;
                    };
                    for row in rows::fold_rows(*turn, held, items, opened) {
                        match row.kind {
                            Kind::Said { item } | Kind::Item { item } => {
                                visible.push((item, Spot::Said))
                            }
                            Kind::Step { item, .. } => visible.push((item, Spot::Step)),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        let title = session.draft.as_ref().map_or("", |d| d.title.as_str());
        let mut changed = Vec::new();
        let mut shown = Vec::new();
        for (i, spot) in visible {
            let Some(item) = items.get(i) else {
                continue;
            };
            // A step's line is short and can change without its length doing so.
            let len = match item {
                Item::Assistant(a) => Some(a.text.len()),
                Item::User(u) => Some(u.text.len()),
                _ => None,
            };
            let key = text_id(item.id());
            let stamp = len.map(|len| Stamp {
                index: i,
                spot,
                open: opened.text.contains(item.id()),
                len,
            });
            if let Some((told, ids)) = self.told.get(&key)
                && Some(*told) == stamp
            {
                shown.extend_from_slice(ids);
                continue;
            }
            let parts = parts(item, i, spot, opened, title);
            let ids: Vec<TextId> = parts.iter().map(|p| p.id).collect();
            shown.extend_from_slice(&ids);
            for part in parts {
                let row = part.row();
                changed.push((part.id, part.place, row));
            }
            let stamp = stamp.unwrap_or(Stamp {
                index: i,
                spot,
                open: false,
                len: 0,
            });
            self.told.insert(key, (stamp, ids));
        }
        let shown = (shown != self.shown).then(|| {
            self.shown = shown.clone();
            shown
        });
        Update { changed, shown }
    }

    /// Takes every row out, for another conversation.
    pub fn clear(&mut self, cx: &mut App) {
        for id in std::mem::take(&mut self.told)
            .into_values()
            .flat_map(|(_, ids)| ids)
        {
            text::remove_row(cx, id);
        }
        self.shown.clear();
    }
}

impl Update {
    pub fn apply(self, cx: &mut App) {
        for (id, place, row) in self.changed {
            text::set_row(cx, id, place, row);
        }
        if let Some(shown) = self.shown {
            text::set_document(cx, 0, shown);
        }
    }
}

#[cfg(all(test, feature = "headless"))]
mod tests {
    use gpui::TestAppContext;
    use state::client::{AssistantItem, ReasoningItem, ToolItem, TranscriptItem as Item, UserItem};
    use state::quote::{Quote, with_quotes};
    use state::session::SessionData;

    use super::Document;
    use crate::rows::{self, Opened};

    fn session() -> SessionData {
        let user = |id: &str, text: String, steer: bool| {
            Item::User(UserItem {
                id: id.into(),
                text,
                steer,
                ..Default::default()
            })
        };
        let reply = |id: &str, text: &str| {
            Item::Assistant(AssistantItem {
                id: id.into(),
                text: text.into(),
                ..Default::default()
            })
        };
        let quoted = [Quote {
            text: "quoted passage".into(),
            note: "its note".into(),
        }];
        let note = format!(
            "Note first line\n\nnote second paragraph {}",
            "word ".repeat(60)
        );
        let steer = format!("Steer first line\nsteer second line {}", "word ".repeat(60));
        SessionData {
            items: vec![
                user("u1", with_quotes(&quoted, "Fix it"), false),
                Item::Reasoning(ReasoningItem {
                    id: "r1".into(),
                    text: "Look at the hub.".into(),
                    ..Default::default()
                }),
                reply("a1", &note),
                user("u2", steer, true),
                Item::Tool(ToolItem {
                    id: "t1".into(),
                    name: "bash".into(),
                    ..Default::default()
                }),
                reply("a2", "Done."),
            ],
            ..Default::default()
        }
    }

    fn copied(cx: &mut TestAppContext, opened: &Opened) -> String {
        cx.update(|cx| {
            theme::init(cx).expect("theme");
            text::init(cx).expect("fonts");
        });
        let session = session();
        let model = rows::build(&session, opened);
        cx.add_empty_window().update(|window, cx| {
            Document::default()
                .update(&session, &model, opened)
                .apply(cx);
            text::select_all(window, cx, 0);
            text::selection(window, cx).expect("a selection").0
        })
    }

    fn in_order(text: &str, parts: &[&str]) {
        let mut rest = text;
        for part in parts {
            let at = rest.find(part);
            assert!(at.is_some(), "{part:?} missing or out of order in {text:?}");
            rest = &rest[at.unwrap_or(0) + part.len()..];
        }
    }

    #[gpui::test]
    fn an_opened_fold_copies_its_notes_and_long_text(cx: &mut TestAppContext) {
        let mut opened = Opened::default();
        opened.turns.insert("u1".into());
        opened.flat.insert("u1".into());
        let closed = copied(cx, &opened);
        in_order(
            &closed,
            &[
                "quoted passage",
                "its note",
                "Fix it",
                "Think \u{b7} Look at the hub.",
                "Note first line",
                "Steer first line",
                "Done.",
            ],
        );
        assert!(!closed.contains("second"), "{closed:?}");

        opened.text.insert("a1".into());
        opened.text.insert("u2".into());
        in_order(
            &copied(cx, &opened),
            &[
                "Note first line",
                "note second paragraph",
                "Steer first line",
                "steer second line",
                "Done.",
            ],
        );
    }
}
