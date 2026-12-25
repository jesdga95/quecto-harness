//! Every prompt compared with what the Go server renders for the same values.

use prompts::*;
use serde_json::Value;

fn read(path: &str) -> Value {
    let path = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_slice(&std::fs::read(&path).expect(&path)).unwrap()
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

fn list(v: &Value, key: &str) -> Vec<String> {
    let items = v[key].as_array().into_iter().flatten();
    items.map(|s| s.as_str().unwrap().to_string()).collect()
}

fn flag(v: &Value, key: &str) -> bool {
    v[key].as_bool().unwrap()
}

fn strings(of: &[&str]) -> Vec<String> {
    of.iter().map(|s| s.to_string()).collect()
}

#[test]
fn table() {
    let t = read("../../../conformance/tables/prompts.json");
    for row in t["system"].as_array().unwrap() {
        let v = &row["vars"];
        let vars = SystemVars {
            project: text(v, "Project"),
            os: text(v, "OS"),
            date: text(v, "Date"),
            agents: v["Agents"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| AgentBrief {
                    name: text(a, "Name"),
                    role: text(a, "Role"),
                    slots: a["Slots"].as_i64().unwrap(),
                })
                .collect(),
            subagent_wait: flag(v, "SubagentWait"),
            launcher: text(v, "Launcher"),
            instructions: text(v, "Instructions"),
            memory: list(v, "Memory"),
            rules: text(v, "Rules"),
            rules_name: text(v, "RulesName"),
            tools: list(v, "Tools"),
            not_all_tools: flag(v, "NotAllTools"),
            mcp_servers: list(v, "MCPServers"),
        };
        assert_eq!(system(&vars), row["out"].as_str().unwrap());
    }
    for row in t["compaction"].as_array().unwrap() {
        let v = &row["vars"];
        let vars = CompactionVars {
            summary: text(v, "Summary"),
            todos: text(v, "Todos"),
            carry: text(v, "Carry"),
            last_user: text(v, "LastUser"),
            kept: flag(v, "Kept"),
        };
        assert_eq!(compaction(&vars), row["out"].as_str().unwrap());
    }
    for row in t["mode_plan"].as_array().unwrap() {
        let mode = PlanMode {
            can_ask: flag(row, "ask"),
            question: flag(row, "question"),
            can_search: flag(row, "search"),
            slots: row["slots"].as_i64().unwrap(),
        };
        assert_eq!(mode_plan(mode), row["out"].as_str().unwrap());
    }
    for row in t["plan"].as_array().unwrap() {
        let v = &row["vars"];
        let vars = PlanVars {
            title: text(v, "Title"),
            goal: text(v, "Goal"),
            code: list(v, "Code"),
            tests: list(v, "Tests"),
            validation: list(v, "Validation"),
            migration: text(v, "Migration"),
            risks: list(v, "Risks"),
            steps: list(v, "Steps"),
            execution: list(v, "Execution"),
            open: list(v, "Open"),
            preview: text(v, "Preview"),
        };
        assert_eq!(plan(&vars), row["out"].as_str().unwrap());
    }
    assert_eq!(mode_execute(), t["mode_execute"]);
    let calls = [
        (
            "PlanContinue(2,5,\"next <x>\")",
            plan_continue(2, 5, "next <x>"),
        ),
        (
            "PlanApproved(\"t\",\"plan\",false)",
            plan_approved("t", "plan", false),
        ),
        (
            "PlanApproved(\"t\",\"plan\",true)",
            plan_approved("t", "plan", true),
        ),
        ("PlanCarried(\"plan\")", plan_carried("plan")),
        ("Compact(false)", compact(false)),
        ("Compact(true)", compact(true)),
        ("Message(\"A\",\"s\",\"x\")", message("A", "s", "x")),
        ("Denial(\"\")", denial("")),
        ("Denial(\"why\")", denial("why")),
        ("TodoNote(\"n\")", todo_note("n")),
        ("Repeat(\"bash\",3,false)", repeat("bash", 3, false)),
        ("Repeat(\"bash\",8,true)", repeat("bash", 8, true)),
        ("Reread(\"a\",4)", reread("a", 4)),
        ("SubagentResult(\"A\",\"x\")", subagent_result("A", "x")),
        ("Attachment(\"p\",\"c\\n\")", attachment("p", "c\n")),
        ("NotSent(\"n\",\"r\")", not_sent("n", "r")),
        ("BudgetSpent()", budget_spent().to_string()),
        ("NotRun()", not_run().to_string()),
        ("OutcomeUnknown()", outcome_unknown().to_string()),
        (
            "BashMoved(\"w\",\"p-1\",7,\"o\")",
            bash_moved("w", "p-1", 7, "o"),
        ),
        (
            "BashStarted(\"p-1\",7,\"/s\")",
            bash_started("p-1", 7, "/s"),
        ),
        (
            "CommitMessage(\"d\",[\"a\",\"b\"],true)",
            commit_message("d", &strings(&["a", "b"]), true),
        ),
        (
            "CommitMessage(\"d\",nil,false)",
            commit_message("d", &[], false),
        ),
        ("Title(\"x <y>\")", title("x <y>")),
    ];
    assert_eq!(t["calls"].as_object().unwrap().len(), calls.len());
    for (name, got) in calls {
        assert_eq!(got, t["calls"][name], "{name}");
    }
}

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(hash, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3))
}

/// Every combination of the optional values, for 22 tool lists.
#[test]
fn system_combinations() {
    let golden = read("tests/data/render.json");
    for row in golden["system"].as_array().unwrap() {
        let mut hash = 0xcbf29ce484222325;
        for m in 0..1 << 9 {
            let bit = |i: u32| m >> i & 1 == 1;
            let mut v = SystemVars {
                project: "/p".into(),
                os: "darwin".into(),
                tools: list(row, "tools"),
                subagent_wait: bit(2),
                not_all_tools: bit(7),
                ..Default::default()
            };
            if bit(0) {
                v.date = "2026-12-24".into();
            }
            if bit(1) {
                v.agents = vec![
                    AgentBrief {
                        name: "A".into(),
                        role: "r".into(),
                        slots: 2,
                    },
                    AgentBrief {
                        name: "B".into(),
                        ..Default::default()
                    },
                ];
            }
            if bit(3) {
                v.launcher = "sess_1".into();
            }
            if bit(4) {
                v.instructions = " do {{it}}\u{a0}\n\n".into();
            }
            if bit(5) {
                v.memory = strings(&["m1", "m2 "]);
            }
            if bit(6) {
                v.rules = "\u{a0}\u{85} rule\n\nx \n".into();
                v.rules_name = "AGENTS.md".into();
            }
            if bit(8) {
                v.mcp_servers = strings(&["s", "t"]);
            }
            hash = fnv(fnv(hash, system(&v).as_bytes()), &[0]);
        }
        assert_eq!(format!("{hash:016x}"), row["hash"], "{}", row["tools"]);
    }
}

#[test]
fn other_combinations() {
    let golden = read("tests/data/render.json");
    for (key, want) in golden["mode_plan"].as_object().unwrap() {
        let (m, slots) = key.split_once(',').unwrap();
        let m: u8 = m.parse().unwrap();
        let mode = PlanMode {
            can_ask: m & 1 != 0,
            question: m & 2 != 0,
            can_search: m & 4 != 0,
            slots: slots.parse().unwrap(),
        };
        assert_eq!(mode_plan(mode), *want, "{key}");
    }
    for (m, want) in golden["compaction"].as_array().unwrap().iter().enumerate() {
        let on = |bit: usize, s: &str| {
            if m & bit != 0 {
                s.to_string()
            } else {
                String::new()
            }
        };
        let vars = CompactionVars {
            summary: "S\n".into(),
            todos: on(2, "T\n"),
            carry: on(4, "C"),
            last_user: on(8, "U\n\n"),
            kept: m & 1 != 0,
        };
        assert_eq!(compaction(&vars), *want, "{m}");
    }
    for (m, want) in golden["plan"].as_array().unwrap().iter().enumerate() {
        let on = |bit: usize| match m >> bit & 1 {
            1 => strings(&["one", "two\n"]),
            _ => Vec::new(),
        };
        let vars = PlanVars {
            title: "T".into(),
            goal: "G \n".into(),
            migration: "M".into(),
            code: on(0),
            tests: on(1),
            validation: on(2),
            risks: on(3),
            steps: on(4),
            execution: on(5),
            open: on(6),
            preview: if m >> 7 == 1 {
                "<p>\n".into()
            } else {
                String::new()
            },
        };
        assert_eq!(plan(&vars), *want, "{m}");
    }
    let plain = [
        ("tool_read", tool_read()),
        ("tool_read_image", tool_read_image()),
        ("tool_grep", tool_grep()),
        ("tool_web_search", tool_web_search()),
        ("tool_write", tool_write()),
        ("tool_edit", tool_edit()),
        ("tool_bash", tool_bash()),
        ("tool_processes", tool_processes()),
        ("tool_remember", tool_remember()),
        ("tool_schedule", tool_schedule()),
        ("tool_todo_write", tool_todo_write()),
        ("tool_ask_user_question", tool_ask_user_question()),
        ("tool_subagent", tool_subagent()),
        ("tool_send_message", tool_send_message()),
        ("tool_exit_plan_mode", tool_exit_plan_mode()),
        ("tool_write_plan", tool_write_plan()),
    ];
    assert_eq!(golden["plain"].as_object().unwrap().len(), plain.len());
    for (name, got) in plain {
        assert_eq!(got, golden["plain"][name], "{name}");
    }
    let calls = [
        message("A", "", "x\n"),
        message("A", "s", ""),
        denial(" \n"),
        denial(" why \n"),
        bash_moved("w", "p", 0, ""),
        bash_moved("w", "p", 1, "o\n"),
        bash_started("p", 1, ""),
        commit_message("d\n", &[], true),
        commit_message("", &strings(&["a"]), false),
        attachment("", ""),
        attachment("a", "x\n\n"),
        title(""),
        title("{{.Text}}\n"),
        subagent_result("A", ""),
        plan_approved("", "", true),
        plan_carried(""),
        plan_continue(0, 0, ""),
        not_sent("", ""),
        reread("", 0),
        todo_note(""),
        repeat("", 0, true),
    ];
    assert_eq!(golden["calls"].as_array().unwrap().len(), calls.len());
    for (i, got) in calls.iter().enumerate() {
        assert_eq!(*got, golden["calls"][i], "call {i}");
    }
}
