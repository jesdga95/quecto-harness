//! The tools with their parameters spelled out, as the settings pane shows them.

use crate::args::{object, read};
use crate::schemas::{Offer, schemas};
use protocol::{ToolParam, ToolSpec};

args! {
    pub struct Param("tools.Param") {
        pub name: String => "name",
        pub kind: String => "type",
        pub description: String => "description",
        pub required: bool => "required",
        pub minimum: Option<i64> => "minimum",
    }
}

/// The tools an offer sends, in the order the model sees them.
pub fn debug_tools(offer: &Offer) -> Vec<ToolSpec> {
    schemas(offer)
        .into_iter()
        .map(|tool| ToolSpec {
            // An estimate of what the definition adds to a request.
            tokens: gojson::to_string(&tool).map_or(0, |raw| raw.len() as i64 / 4),
            params: params(tool.function.parameters.get()),
            name: tool.function.name,
            description: tool.function.description,
        })
        .collect()
}

/// Each argument a schema takes, in the order it lists them, or None for no
/// argument. The list ends at one written in a shape that is not understood.
pub(crate) fn params(schema: &str) -> Option<Vec<ToolParam>> {
    let mut out: Vec<ToolParam> = Vec::new();
    let mut required: Vec<String> = Vec::new();
    'schema: for (key, value) in object(schema)? {
        if key == "properties" {
            for (name, value) in object(value).unwrap_or_default() {
                let (p, None) = read::<Param>(value, false) else {
                    required.clear();
                    break 'schema;
                };
                out.push(ToolParam {
                    name: if p.name.is_empty() { name } else { p.name },
                    kind: p.kind,
                    description: p.description,
                    required: p.required,
                    minimum: p.minimum,
                });
            }
        } else if key == "required" {
            let (names, None) = read::<Vec<String>>(value, false) else {
                required.clear();
                break;
            };
            required = names;
        }
    }
    for p in &mut out {
        p.required = required.contains(&p.name);
    }
    (!out.is_empty()).then_some(out)
}
