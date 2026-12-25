use crate::{Backend, Client};

/// The sampling fields of a request, by the name a Spec lists them under.
pub mod sampling {
    pub const TEMPERATURE: &str = "temperature";
    pub const TOP_P: &str = "top_p";
    pub const TOP_K: &str = "top_k";
    pub const REPEAT_PENALTY: &str = "repeat_penalty";
    pub const SEED: &str = "seed";
}

/// One protocol as the harness offers it. The file that implements it submits
/// one of these with `inventory::submit!`.
pub struct Spec {
    pub name: &'static str,
    /// What the agent settings show.
    pub label: &'static str,
    pub hint: &'static str,
    /// The sampling fields its requests carry. The rest are dropped.
    pub sampling: &'static [&'static str],
    /// Its place in the list.
    pub order: i32,
    /// Marks the protocol a new agent starts with.
    pub default: bool,
    /// The header that carries the key. None sends it as a bearer token.
    pub key_header: Option<&'static str>,
    pub new: fn(Client) -> Box<dyn Backend>,
}

inventory::collect!(Spec);

/// Every registered protocol in its order.
pub fn protocols() -> Vec<&'static Spec> {
    let mut all: Vec<&Spec> = inventory::iter::<Spec>.into_iter().collect();
    all.sort_by_key(|s| (s.order, s.name));
    all
}

pub(crate) fn lookup(name: &str) -> Option<&'static Spec> {
    inventory::iter::<Spec>.into_iter().find(|s| s.name == name)
}

pub fn is_protocol(name: &str) -> bool {
    lookup(name).is_some()
}

/// The protocol a new agent starts with: the one marked default, or the first.
pub fn default_protocol() -> &'static str {
    let all = protocols();
    let marked = all.iter().find(|s| s.default);
    marked.or(all.first()).map_or("", |s| s.name)
}

/// The registered names for a message about a refused value, "a, b or c".
pub fn protocol_names() -> String {
    let names: Vec<&str> = protocols().iter().map(|s| s.name).collect();
    match names.split_last() {
        None => "a registered protocol".to_owned(),
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
    }
}
