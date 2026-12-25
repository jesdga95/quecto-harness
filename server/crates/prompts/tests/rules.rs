//! What the prompts promise beyond their wording.

use prompts::*;

const EXEC: [&str; 6] = ["read", "grep", "write", "edit", "todo_write", "bash"];

fn tools(extra: &[&str]) -> Vec<String> {
    EXEC.iter().chain(extra).map(|s| s.to_string()).collect()
}

fn vars(extra: &[&str]) -> SystemVars {
    SystemVars {
        project: "/src/x".into(),
        os: "darwin".into(),
        tools: tools(extra),
        ..Default::default()
    }
}

/// The date moves on the first line and nowhere else, so a new day is the
/// only thing that costs a conversation its prompt cache.
#[test]
fn the_day_is_on_the_first_line() {
    let without = system(&vars(&[]));
    assert!(!without.contains("date is"));
    let with = system(&SystemVars {
        date: "2026-02-06".into(),
        ..vars(&[])
    });
    let want = without.replacen("on darwin.", "on darwin. Today's date is 2026-02-06.", 1);
    assert_eq!(with, want);
}

#[test]
fn instructions_and_rules_follow_the_built_in_prompt() {
    let base = system(&vars(&[]));
    let rules = "Answer in Latin.\nWork in {{.Project}} and {{if";
    let got = system(&SystemVars {
        rules: rules.into(),
        rules_name: "agents.md".into(),
        instructions: "Review {{range}} Go, do not write it.".into(),
        ..vars(&[])
    });
    assert!(got.starts_with(&base));
    assert!(got.contains(&format!(
        "Rules for this project, from agents.md at its root:\n{rules}"
    )));
    assert!(got.ends_with("Review {{range}} Go, do not write it."));
}

#[test]
fn blank_instructions_and_rules_change_nothing() {
    let base = system(&vars(&[]));
    for blank in ["", "   ", "\n\t\n"] {
        let rules = SystemVars {
            rules: blank.into(),
            rules_name: "AGENTS.md".into(),
            ..vars(&[])
        };
        assert_eq!(system(&rules), base);
        assert_eq!(
            system(&SystemVars {
                instructions: blank.into(),
                ..vars(&[])
            }),
            base
        );
    }
}

#[test]
fn values_are_never_parsed() {
    let got = system(&SystemVars {
        agents: vec![AgentBrief {
            name: "{{.Project}}".into(),
            role: "{{if".into(),
            slots: 1,
        }],
        launcher: "{{range}}".into(),
        ..vars(&["subagent", "send_message"])
    });
    for want in [
        "- {{.Project}} (up to 1 at a time): {{if\n",
        "{{range}} launched you",
    ] {
        assert!(got.contains(want), "{want}");
    }
}

#[test]
fn only_the_tools_sent_are_named() {
    let child = system(&SystemVars {
        launcher: "sess_a".into(),
        ..vars(&["send_message"])
    });
    for name in [
        "ask_user_question",
        "subagent",
        "web_search",
        "beside the conversation",
    ] {
        assert!(!child.contains(name), "{name}");
    }
    assert!(child.contains("send_message") && child.contains("sess_a"));
    let full = system(&vars(&["web_search", "ask_user_question"]));
    assert!(full.contains("web_search") && full.contains("ask_user_question"));
}

#[test]
fn boolean_arguments_say_how_they_are_written() {
    for (flag, text) in [
        ("background", tool_bash()),
        ("replace_all", tool_edit()),
        ("full", tool_web_search()),
        ("wait", tool_subagent()),
        ("multi_select", tool_ask_user_question()),
    ] {
        let want = format!("{flag} is the JSON literal true or false, lowercase and unquoted");
        assert!(text.contains(&want), "{flag}");
    }
}
