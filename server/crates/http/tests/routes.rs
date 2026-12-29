//! Every route over a real listener, with the real engine and a fake model
//! server behind it.

mod common;

use common::*;
use engine_api::{Event, Publisher, TurnState};
use harness_http::PickError;
use serde_json::{Value, json};
use std::io::{Read as _, Write as _};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn data(v: &str) -> String {
    format!("data: {v}")
}

fn says(text: &str) -> Vec<String> {
    vec![
        data(&json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]}).to_string()),
        data("[DONE]"),
    ]
}

fn calls(id: &str, name: &str, arguments: &str) -> Vec<String> {
    let call =
        json!({"index":0,"id":id,"type":"function","function":{"name":name,"arguments":arguments}});
    vec![
        data(&json!({"choices":[{"delta":{"tool_calls":[call]}}]}).to_string()),
        data(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
        data("[DONE]"),
    ]
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap_or_else(|| panic!("not a list: {v}"))
}

fn strings(v: &Value) -> Vec<&str> {
    list(v).iter().filter_map(Value::as_str).collect()
}

#[test]
fn a_token_in_the_address_becomes_a_cookie() {
    let f = Fixture::new();
    let w = f.request("GET", "/?token=test-token", &[("Host", HOST)], b"");
    assert_eq!(w.status, 303);
    let cookie = w.header("set-cookie");
    assert!(cookie.starts_with("qh=test-token"), "{cookie}");
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );
    assert!(!cookie.contains("Secure"), "{cookie}");
}

#[test]
fn the_cookie_and_a_bearer_token_authorize() {
    let f = Fixture::new();
    let w = f.request(
        "GET",
        "/api/state",
        &[("Host", HOST), ("Cookie", "qh=test-token")],
        b"",
    );
    assert_eq!(w.status, 200);
    assert_eq!(f.get("/api/state").status, 200);
}

#[test]
fn no_token_is_refused() {
    let f = Fixture::new();
    let w = f.request("GET", "/api/state", &[("Host", HOST)], b"");
    assert_eq!(w.status, 401);
    assert!(w.text().contains("Not authorized"), "{}", w.text());
    for wrong in [
        "Bearer ",
        "Bearer test-toke",
        "Bearer test-token2",
        "test-token",
        "bearer test-token ",
    ] {
        let w = f.request(
            "GET",
            "/api/state",
            &[("Host", HOST), ("Authorization", wrong)],
            b"",
        );
        assert_eq!(w.status, 401, "{wrong:?}");
    }
}

#[test]
fn the_root_says_the_app_is_needed() {
    let f = Fixture::new();
    for path in ["/", "/index.html", "/favicon.svg", "/?token=wrong"] {
        let w = f.request("GET", path, &[("Host", HOST)], b"");
        assert_eq!(w.status, 200, "{path}");
        assert!(
            w.text().contains("quecto-harness open"),
            "{path}: {}",
            w.text()
        );
    }
    assert!(f.get("/").text().contains("Quecto Harness app"));
}

#[test]
fn a_foreign_origin_is_refused() {
    let f = Fixture::new();
    for (origin, want) in [
        ("", 200),
        ("http://127.0.0.1:7331", 200),
        ("http://localhost:7331", 200),
        ("http://evil.example", 403),
        ("http://127.0.0.1:9999", 403),
        ("null", 403),
        ("http://127.0.0.1:7331.evil.example", 403),
    ] {
        let mut headers = Fixture::authed().to_vec();
        if !origin.is_empty() {
            headers.push(("Origin", origin));
        }
        let w = f.request("GET", "/api/state", &headers, b"");
        assert_eq!(w.status, want, "origin {origin:?}");
    }
}

#[test]
fn a_rebound_host_is_refused() {
    let f = Fixture::new();
    for (host, want) in [
        ("127.0.0.1:7331", 200),
        ("localhost:7331", 200),
        ("[::1]:7331", 200),
        ("192.168.1.20:7331", 200),
        ("evil.example:7331", 403),
        ("attacker.test", 403),
        ("localhost.evil.example:7331", 403),
        ("127.0.0.1.evil.example:7331", 403),
    ] {
        let headers = [("Host", host), ("Authorization", "Bearer test-token")];
        let w = f.request("GET", "/api/state", &headers, b"");
        assert_eq!(w.status, want, "host {host:?}");
    }
}

#[test]
fn a_cross_site_request_is_refused() {
    let f = Fixture::new();
    let mut headers = Fixture::authed().to_vec();
    headers.push(("Sec-Fetch-Site", "cross-site"));
    assert_eq!(f.request("GET", "/api/state", &headers, b"").status, 403);
}

#[test]
fn options_is_refused_and_no_cors_header_is_sent() {
    let f = Fixture::new();
    assert_eq!(f.status("OPTIONS", "/api/state", Value::Null), 405);
    assert_eq!(
        f.get("/api/state").header("access-control-allow-origin"),
        ""
    );
}

#[test]
fn the_state_names_the_server_and_the_agent() {
    let f = Fixture::new();
    let body = f.read("/api/state");
    assert_eq!(body["mode"], "router");
    assert_eq!(body["build"], "b10812-8b4b3558f");
    assert_eq!(list(&body["models"]).len(), 6);
    let first = &body["models"][0];
    assert_eq!(first["id"], "Alpha-12B");
    assert_eq!(first["ctx_hint"], 131072);
    assert_eq!(first["ctx_source"], "meta");
    assert_eq!(body["config"]["agent"], f.agent.as_str());
    let agents = list(&body["agents"]);
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0]["name"], "Local");
    assert_eq!(agents[0]["model"], "Alpha-12B");
    assert_eq!(body["detect_error"], "");
    assert_eq!(body["models_error"], "");
    assert_eq!(body["version"], "0.1.0-test");
}

#[test]
fn a_dead_model_server_is_reported_in_the_state() {
    let f = Fixture::new();
    f.point_at("http://127.0.0.1:1", "llamacpp");
    let body = f.read("/api/state");
    assert_eq!(body["mode"], "unknown");
    assert_ne!(body["detect_error"], "");
    assert_ne!(body["models_error"], "");
    assert!(body.get("config").is_some());
}

#[test]
fn a_held_state_waits_for_no_model_server() {
    // Connections are taken and never answered.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = silent.local_addr().expect("an address");
    let f = Fixture::new();
    f.point_at(&format!("http://{address}"), "llamacpp");
    let began = std::time::Instant::now();
    let body = f.read("/api/state?held=1");
    assert!(began.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(body["mode"], "unknown");
    assert_eq!(body["detect_error"], "");
    assert_eq!(body["models_error"], "");
    assert_eq!(list(&body["models"]).len(), 0);
    assert_eq!(body["config"]["agent"], f.agent.as_str());

    f.point_at("http://127.0.0.1:1", "llamacpp");
    f.read("/api/state");
    assert_ne!(f.read("/api/state?held=1")["models_error"], "");
}

fn openai() -> String {
    serve(|asked| {
        if asked.path() != "/v1/models" {
            return Answer::missing();
        }
        Answer::json(200, captured("llm/testdata/captured/openai-models.json"))
    })
}

#[test]
fn the_state_reads_an_openai_compatible_server() {
    let f = Fixture::new();
    f.point_at(&openai(), "chat");
    let body = f.read("/api/state");
    assert_eq!(body["mode"], "list");
    assert_eq!(body["detect_error"], "");
    assert_eq!(body["models_error"], "");
    assert_eq!(list(&body["models"]).len(), 1);
    assert_eq!(body["models"][0]["id"], "Delta3.8-27B");
    assert_eq!(body["models"][0]["ctx_hint"], 240000);
    assert_eq!(body["models"][0]["ctx_source"], "models");
}

#[test]
fn the_models_can_be_read_again() {
    let f = Fixture::new();
    assert_eq!(list(&f.read("/api/models?refresh=1")["models"]).len(), 6);
}

#[test]
fn a_models_properties() {
    let f = Fixture::new();
    let body = f.read("/api/models/props?id=Alpha-12B");
    assert_eq!(body["n_ctx"], 131072);
    assert_eq!(body["total_slots"], 2);
    assert_eq!(body["caps"]["known"], true);
    assert_eq!(body["caps"]["tool_calls"], true);
    assert_eq!(body["caps"]["reasoning_effort"], false);
    assert_eq!(f.get("/api/models/props").status, 400);
}

#[test]
fn an_unloaded_models_properties_are_a_conflict() {
    let f = Fixture::new();
    let upstream = serve(|_| Answer::json(400, r#"{"error":{"message":"model is not loaded"}}"#));
    f.point_at(&upstream, "llamacpp");
    let w = f.get("/api/models/props?id=Beta%2030B%20Q5");
    assert_eq!(w.status, 409);
    assert!(
        w.text().contains("loads on the first message"),
        "{}",
        w.text()
    );
}

#[test]
fn projects_are_added_and_removed() {
    let f = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(dir.path()).unwrap();
    let path = dir.path().to_str().unwrap();
    let body = f.ok("POST", "/api/projects", json!({"path": path}));
    assert_eq!(list(&body["projects"]).len(), 2);
    assert_eq!(
        f.status("POST", "/api/projects", json!({"path": path})),
        409
    );
    assert_eq!(
        f.status("POST", "/api/projects", json!({"path": "/no/such/place"})),
        400
    );
    let body = f.ok(
        "DELETE",
        "/api/projects",
        json!({"path": real.to_str().unwrap()}),
    );
    assert_eq!(list(&body["projects"]).len(), 1);
}

#[test]
fn projects_are_reordered_whole() {
    let f = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(dir.path()).unwrap();
    let real = real.to_str().unwrap();
    f.ok("POST", "/api/projects", json!({"path": real}));
    assert_eq!(
        f.status("PUT", "/api/projects", json!({"paths": [real]})),
        400
    );
    assert_eq!(
        f.status("PUT", "/api/projects", json!({"paths": [real, real]})),
        400
    );
    let body = f.ok("PUT", "/api/projects", json!({"paths": [real, f.project]}));
    assert_eq!(strings(&body["projects"]), [real, &f.project]);
    let state = f.read("/api/state");
    assert_eq!(strings(&state["projects"]), [real, &f.project]);
}

#[test]
fn sessions_are_listed_newest_first() {
    let f = Fixture::new();
    let (a, b, c) = (f.new_session(), f.new_session(), f.new_session());
    let all = f.read(&format!("/api/sessions?project={}", query(&f.project)));
    let ids: Vec<&str> = list(&all["sessions"])
        .iter()
        .filter_map(|s| s["id"].as_str())
        .collect();
    assert_eq!(ids, [&c, &b, &a]);
}

#[test]
fn the_allowlist_is_read_and_cut() {
    let f = Fixture::new();
    f.cfg.add_allow(&f.project, "go test").unwrap();
    f.cfg.add_allow(&f.project, "ls").unwrap();
    let body = f.read(&format!("/api/allowlist?project={}", query(&f.project)));
    assert_eq!(strings(&body["prefixes"]), ["go test", "ls"]);
    let body = f.read("/api/allowlist?project=/nowhere");
    assert_eq!(body["prefixes"], json!([]));
    let body = f.ok(
        "DELETE",
        "/api/allowlist",
        json!({"project": f.project, "prefix": "go test"}),
    );
    assert_eq!(list(&body["prefixes"]).len(), 1);
    f.ok(
        "DELETE",
        "/api/allowlist",
        json!({"project": f.project, "prefix": "not there"}),
    );
}

#[test]
fn a_session_is_created_read_and_deleted() {
    let f = Fixture::new();
    let made = f.ok("POST", "/api/sessions", json!({"project": f.project}));
    let id = made["id"].as_str().unwrap();
    assert_eq!(made["state"], "idle");
    let filtered = f.read(&format!("/api/sessions?project={}", query(&f.project)));
    assert_eq!(list(&filtered["sessions"]).len(), 1);
    assert_eq!(list(&f.read("/api/sessions")["sessions"]).len(), 1);
    let snap = f.session(id);
    assert_eq!(snap["state"], "idle");
    assert_eq!(snap["n_ctx"], 0);
    assert!(snap.get("last_seq").is_some());
    assert!(snap["pending"].is_array());
    let target = format!("/api/sessions/{id}");
    assert_eq!(f.status("DELETE", &target, Value::Null), 204);
    assert_eq!(f.get(&target).status, 404);
    assert_eq!(
        f.status("DELETE", "/api/sessions/sess_aaaaaaaaaaaaaaaa", Value::Null),
        404
    );
}

#[test]
fn a_session_needs_a_known_project() {
    let f = Fixture::new();
    assert_eq!(
        f.status("POST", "/api/sessions", json!({"project": "/nope"})),
        400
    );
}

#[test]
fn selecting_an_agent_moves_every_session() {
    let f = Fixture::new();
    let (first, second) = (f.new_session(), f.new_session());
    let other =
        f.add_agent(json!({"name": "Other", "url": f.upstream, "model": "Delta3.8-27B Q5"}));
    let state = f.ok("POST", &format!("/api/agents/{other}/select"), Value::Null);
    assert_eq!(state["agent"], other.as_str());
    for id in [first, second] {
        f.wait_idle(&id);
        assert_eq!(f.session(&id)["model"], "Delta3.8-27B Q5");
    }
}

#[test]
fn a_message_runs_and_the_session_compacts() {
    let f = Fixture::new();
    f.frames(&[
        data(r#"{"choices":[{"delta":{"content":"hello"},"finish_reason":"stop"}]}"#),
        data(r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#),
        data("[DONE]"),
    ]);
    let id = f.new_session();
    let w = f.send(&id, "hi");
    assert_eq!(w.status, 202, "{}", w.text());
    assert_eq!(w.json()["state"], "preflight");
    f.wait_idle(&id);
    assert_eq!(f.send(&id, "  ").status, 400);
    let stopped = f.ok("POST", &format!("/api/sessions/{id}/stop"), Value::Null);
    assert_eq!(stopped["state"], "idle");

    assert_eq!(f.session(&id)["compactable"], false);
    let compact = format!("/api/sessions/{id}/compact");
    assert_eq!(f.status("POST", &compact, Value::Null), 409);
    assert_eq!(f.send(&id, &"The work so far. ".repeat(300)).status, 202);
    f.wait_idle(&id);
    assert_eq!(f.session(&id)["compactable"], true);
    f.frames(&says("a summary"));
    assert_eq!(f.status("POST", &compact, Value::Null), 202);
    f.wait_idle(&id);
    let snap = f.session(&id);
    assert_eq!(snap["compactions"], 1);
    assert_eq!(snap["compactable"], false);
}

#[test]
fn a_note_under_a_row_stays_out_of_the_page() {
    let f = Fixture::new();
    f.write("routes.go", b"one\ntwo\n");
    let id = f.new_session();
    f.next_frames(&calls(
        "call_0",
        "todo_write",
        r#"{"todos":[{"content":"Read the routes","status":"completed"},{"content":"Add the handler","status":"in_progress"}]}"#,
    ));
    f.next_frames(&calls("call_1", "read", r#"{"path":"routes.go"}"#));
    f.frames(&says("done"));
    assert_eq!(f.send(&id, "plan it, then read the file").status, 202);
    f.wait_idle(&id);

    let (doc, _) = f.engine.snapshot(&id).unwrap();
    assert!(
        doc.entries.0.iter().any(|e| e.kind == "tool"
            && e.tool_name == "read"
            && e.todo_note.contains("Add the handler")),
        "no read result carries the step in hand"
    );
    let snap = f.session(&id);
    let rows: Vec<&Value> = list(&snap["entries"])
        .iter()
        .filter(|e| e["tool_name"] == "read")
        .collect();
    assert!(!rows.is_empty());
    for row in rows {
        assert!(
            !row["content"].as_str().unwrap_or("").contains("In hand"),
            "{row}"
        );
        assert!(row.get("todo_note").is_none(), "{row}");
    }
}

fn delivered(f: &Fixture, id: &str, text: &str) -> i64 {
    let mut seq = 0;
    wait("the queued message is delivered", || {
        let snap = f.session(id);
        let found = list(&snap["entries"]).iter().find(|e| e["content"] == text);
        seq = found.and_then(|e| e["seq"].as_i64()).unwrap_or(0);
        seq != 0
    });
    seq
}

#[test]
fn a_busy_session_queues_messages() {
    let f = Fixture::new();
    let id = f.new_session();
    f.block(&[]);
    f.send(&id, "hi");
    f.wait_streaming(&id);
    let w = f.send(&id, "again");
    assert_eq!(w.status, 202);
    assert_eq!(w.json()["queued"], true);
    let snap = f.session(&id);
    let steers = list(&snap["steers"]);
    assert_eq!(steers.len(), 1);
    assert_eq!(steers[0]["text"], "again");
    let steer = format!(
        "/api/sessions/{id}/steers/{}",
        steers[0]["id"].as_str().unwrap()
    );
    f.ok("PUT", &steer, json!({"text": "once more"}));
    f.ok("DELETE", &steer, Value::Null);
    assert_eq!(f.status("DELETE", &steer, Value::Null), 410);
    f.send(&id, "again");
    assert_eq!(
        f.status("POST", &format!("/api/sessions/{id}/compact"), Value::Null),
        409
    );
    assert_eq!(
        f.status("DELETE", &format!("/api/sessions/{id}"), Value::Null),
        409
    );
    let stop = format!("/api/sessions/{id}/stop");
    f.ok("POST", &stop, Value::Null);
    delivered(&f, &id, "again");
    f.ok("POST", &stop, Value::Null);
    f.wait_idle(&id);
}

#[test]
fn a_message_event_names_its_entry() {
    let f = Fixture::new();
    let id = f.new_session();
    f.block(&[]);
    f.send(&id, "hi");
    f.wait_streaming(&id);
    f.send(&id, "again");
    let stop = format!("/api/sessions/{id}/stop");
    f.ok("POST", &stop, Value::Null);
    let entry = delivered(&f, &id, "again");
    wait("the event names the entry", || {
        f.hub.subscribe(&id, 0).replay.iter().any(|frame| {
            let v: Value = serde_json::from_str(&frame.data).unwrap();
            frame.kind == "message"
                && v["text"] == "again"
                && v["entry"] == entry
                && v["seq"] == frame.seq
        })
    });
    f.ok("POST", &stop, Value::Null);
    f.wait_idle(&id);
}

#[test]
fn an_unknown_permission_mode_is_refused() {
    let f = Fixture::new();
    assert_eq!(
        f.status("PUT", "/api/config", json!({"permissions": "everything"})),
        400
    );
    assert_eq!(f.read("/api/state")["config"]["permissions"], "ask");
}

#[test]
fn sampling_is_set_and_cleared() {
    let f = Fixture::new();
    let agent = format!("/api/agents/{}", f.agent);
    let saved = f.ok("PUT", &agent, json!({"temperature": 0.35, "top_p": 0.9}));
    assert_eq!(saved["saved"]["temperature"], 0.35);
    f.ok("PUT", &agent, json!({"effort": "low"}));
    assert_eq!(f.agent_record(&f.agent)["temperature"], 0.35);
    let saved = f.ok("PUT", &agent, json!({"temperature": null}));
    assert!(saved["saved"]["temperature"].is_null());
    assert!(f.agent_record(&f.agent)["temperature"].is_null());
    assert_eq!(f.agent_record(&f.agent)["top_p"], 0.9);
}

#[test]
fn the_agents_an_agent_may_call() {
    let f = Fixture::new();
    let other = f.add_agent(json!({"name": "Reviewer"}));
    let agent = format!("/api/agents/{}", f.agent);
    let saved = f.ok("PUT", &agent, json!({"calls": [other]}));
    assert_eq!(saved["saved"]["calls"], json!([other]));
    f.ok("PUT", &agent, json!({"description": "Main work."}));
    assert_eq!(f.agent_record(&f.agent)["calls"], json!([other]));
    f.ok("PUT", &agent, json!({"calls": null}));
    let calls = f.agent_record(&f.agent)["calls"].clone();
    assert!(calls.is_null() || calls == json!([]), "{calls}");
}

#[test]
fn the_window_can_come_from_the_agent() {
    let f = Fixture::new();
    let id = f.new_session();
    f.ok(
        "PUT",
        &format!("/api/agents/{}", f.agent),
        json!({"max_context": 200000}),
    );
    let snap = f.session(&id);
    assert_eq!(snap["n_ctx"], 200000);
    assert_eq!(snap["n_ctx_source"], "agent");
}

#[test]
fn agent_values_out_of_range_are_refused() {
    let f = Fixture::new();
    for body in [
        json!({"temperature": 2.5}),
        json!({"top_p": 1.5}),
        json!({"effort": "extreme"}),
        json!({"url": "ftp://x"}),
        json!({"max_context": 64}),
        json!({"max_context": 20000000}),
    ] {
        let status = f.status("PUT", &format!("/api/agents/{}", f.agent), body.clone());
        assert_eq!(status, 400, "{body}");
    }
}

fn ask(f: &Fixture, id: &str, tool: &str, command: &str, prefix: &str) {
    let broker = f.broker.clone();
    let request = perms::Request {
        id: id.to_owned(),
        session: "s1".to_owned(),
        project: f.project.clone(),
        tool: tool.to_owned(),
        command: command.to_owned(),
        prefix: prefix.to_owned(),
        ..Default::default()
    };
    f.runtime.spawn(async move {
        let _ = broker.ask(&Default::default(), request).await;
    });
    wait("the card is held", || f.broker.lookup(id).is_some());
}

#[test]
fn a_permission_is_answered_once() {
    let f = Fixture::new();
    ask(&f, "perm_test000000", "bash", "go test ./...", "go test");
    let target = "/api/permissions/perm_test000000";
    let w = f.call(
        "POST",
        target,
        json!({"decision": "always", "prefix": "rm -rf"}),
    );
    assert_eq!(w.status, 400);
    assert!(
        w.text().contains("does not match the command"),
        "{}",
        w.text()
    );
    f.ok(
        "POST",
        target,
        json!({"decision": "always", "prefix": "go test"}),
    );
    assert!(f.cfg.allow_match(&f.project, "go test ./...").is_some());
    assert_eq!(f.status("POST", target, json!({"decision": "once"})), 404);
    assert_eq!(
        f.status(
            "POST",
            "/api/permissions/perm_x",
            json!({"decision": "nonsense"})
        ),
        400
    );
}

#[test]
fn always_is_for_shell_commands() {
    let f = Fixture::new();
    ask(
        &f,
        "perm_search000",
        "web_search",
        "rm -rf node_modules alternatives",
        "",
    );
    let target = "/api/permissions/perm_search000";
    let w = f.call(
        "POST",
        target,
        json!({"decision": "always", "prefix": "rm -rf"}),
    );
    assert_eq!(w.status, 400);
    assert!(
        w.text().contains("shell commands and MCP tools only"),
        "{}",
        w.text()
    );
    assert!(f.cfg.allow_match(&f.project, "rm -rf").is_none());
    f.ok("POST", target, json!({"decision": "once"}));
}

#[test]
fn a_question_is_answered_over_its_route() {
    let f = Fixture::new();
    let id = f.new_session();
    f.next_frames(&calls(
        "call_1",
        "ask_user_question",
        r#"{"questions":[{"question":"Where should the cache live?","options":[{"label":"In memory"},{"label":"On disk"}]}]}"#,
    ));
    f.frames(&says("on disk then"));
    assert_eq!(f.send(&id, "add a cache").status, 202);
    let mut asked = String::new();
    wait("a question is asked", || {
        asked = f
            .engine
            .pending_question(&id)
            .map(|q| q.id)
            .unwrap_or_default();
        !asked.is_empty()
    });
    let snap = f.session(&id);
    assert_eq!(snap["question"]["id"], asked.as_str());
    assert_eq!(snap["question"]["call_id"], "call_1");
    assert_eq!(snap["question"]["index"], 0);

    let target = format!("/api/questions/{asked}");
    for (body, text) in [
        (json!({"options": [7]}), "no option with that number"),
        (json!({"options": [0, 1]}), "takes one answer"),
        (json!({"options": [], "text": "  "}), "answer is empty"),
    ] {
        let w = f.call("POST", &target, body);
        assert_eq!(w.status, 400);
        assert!(w.text().contains(text), "{}", w.text());
    }
    assert_eq!(
        f.status(
            "POST",
            "/api/questions/ask_nothing",
            json!({"options": [0]})
        ),
        404
    );

    let count = f.hub.seq(&id) as usize;
    let mut events = f.events(&format!("/api/events?session={id}&from=0"), &[]);
    let carried = events
        .take(count)
        .into_iter()
        .rfind(|e| e["type"] == "question")
        .unwrap();
    assert_eq!(carried["ask"], asked.as_str());
    assert_eq!(carried["id"], "call_1");

    f.ok("POST", &target, json!({"options": [1]}));
    assert_eq!(f.status("POST", &target, json!({"options": [0]})), 404);
    f.wait_idle(&id);
    let snap = f.session(&id);
    assert!(snap.get("question").is_none());
    assert!(
        list(&snap["entries"])
            .iter()
            .any(|e| e["tool_name"] == "ask_user_question" && e["content"] == "On disk"),
        "{snap}"
    );
}

const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00";

#[test]
fn the_file_route_stays_in_the_project() {
    let f = Fixture::new();
    let id = f.new_session();
    f.write("hello.py", b"print('Hello, World!')\n");
    f.write(
        "drawing.svg",
        br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#,
    );
    f.write("dot.png", PNG);
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "no").unwrap();
    std::os::unix::fs::symlink(&secret, format!("{}/link.txt", f.project)).unwrap();
    std::os::unix::fs::symlink(outside.path(), format!("{}/out", f.project)).unwrap();
    let get = |path: &str| f.get(&format!("/api/sessions/{id}/file?path={}", query(path)));

    let body = get("hello.py").json();
    assert_eq!(body["kind"], "text");
    assert_eq!(body["content"], "print('Hello, World!')\n");
    assert_eq!(body["path"], "hello.py");
    assert_eq!(
        get(&format!("{}/hello.py", f.project)).json()["path"],
        "hello.py"
    );
    assert_eq!(get("drawing.svg").json()["kind"], "text");
    let image = get("dot.png").json();
    assert_eq!(image["kind"], "image");
    assert_eq!(image["content"], "");
    for path in [
        "../secret.txt",
        secret.to_str().unwrap(),
        "link.txt",
        "out/secret.txt",
        "a/../../secret.txt",
        "/etc/passwd",
    ] {
        let w = get(path);
        assert_eq!(w.status, 403, "{path}: {}", w.text());
    }
    assert_eq!(get("missing.txt").status, 404);
    assert_eq!(get(".").status, 400);
    let nul = f.get(&format!("/api/sessions/{id}/file?path=hello.py%00.png"));
    assert!(nul.status >= 400, "{}", nul.status);

    let raw = |path: &str| {
        f.get(&format!(
            "/api/sessions/{id}/file?raw=1&path={}",
            query(path)
        ))
    };
    let w = raw("dot.png");
    assert_eq!(w.status, 200);
    assert_eq!(w.header("content-type"), "image/png");
    assert_eq!(w.body, PNG);
    assert!(w.header("content-security-policy").contains("sandbox"));
    for path in ["drawing.svg", "hello.py"] {
        assert_eq!(raw(path).status, 415, "{path}");
    }
    assert_eq!(raw("link.txt").status, 403);
}

#[test]
fn folders_are_listed_inside_the_project() {
    let f = Fixture::new();
    let id = f.new_session();
    std::fs::create_dir_all(format!("{}/web/src", f.project)).unwrap();
    f.write("Makefile", b"all:\n");
    f.write("AGENTS.md", b"# rules\n");
    f.write("web/index.html", b"<p>hi</p>");
    let get = |path: &str| f.get(&format!("/api/sessions/{id}/dir?path={}", query(path)));
    let body = get("").json();
    assert_eq!(body["path"], "");
    assert_eq!(body["root"], f.project.as_str());
    let names: Vec<&str> = list(&body["entries"])
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert_eq!(names, ["web", "AGENTS.md", "Makefile"]);
    let web = get("web").json();
    assert_eq!(web["path"], "web");
    assert_eq!(list(&web["entries"]).len(), 2);
    assert_eq!(get("..").status, 403);
    assert_eq!(get("/").status, 403);
    assert_eq!(get("Makefile").status, 400);
    assert_eq!(get("nope").status, 404);
}

#[test]
fn the_file_routes_answer_a_project_with_no_session() {
    let f = Fixture::new();
    std::fs::create_dir_all(format!("{}/web", f.project)).unwrap();
    f.write("hello.py", b"print('hi')\n");
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "no").unwrap();
    let q = |extra: &str| {
        format!(
            "/api/projects{}?project={}&{}",
            extra,
            query(&f.project),
            ""
        )
    };

    let body = f.get(&q("/dir")).json();
    assert_eq!(body["root"], f.project.as_str());
    assert_eq!(body["path"], "");
    let names: Vec<&str> = list(&body["entries"])
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert_eq!(names, ["web", "hello.py"]);
    let w = f.get(&format!(
        "/api/projects/dir?project={}&path={}",
        query(&f.project),
        query("..")
    ));
    assert_eq!(w.status, 403, "{}", w.text());

    let file = f.get(&format!(
        "/api/projects/file?project={}&path={}",
        query(&f.project),
        query("hello.py")
    ));
    assert_eq!(file.json()["content"], "print('hi')\n");
    let w = f.get(&format!(
        "/api/projects/file?project={}&path={}",
        query(&f.project),
        query(secret.to_str().unwrap())
    ));
    assert_eq!(w.status, 403, "{}", w.text());

    let w = f.get("/api/projects/dir?project=/nope");
    assert_eq!(w.status, 404, "{}", w.text());
    let w = f.call(
        "POST",
        &format!("/api/projects/files/nope?project={}", query(&f.project)),
        json!({}),
    );
    assert_eq!(w.status, 404, "{}", w.text());
}

#[test]
fn project_files_are_found_by_name() {
    let f = Fixture::new();
    for name in [
        "hello.py",
        "web/src/hello_test.py",
        "node_modules/hello.py",
        "notes/say-hello.md",
        "readme.md",
    ] {
        f.write(name, b"x");
    }
    let body = f.read(&format!(
        "/api/projects/files?project={}&q=hello",
        query(&f.project)
    ));
    assert_eq!(
        strings(&body["files"]),
        ["hello.py", "web/src/hello_test.py", "notes/say-hello.md"]
    );
    let other = tempfile::tempdir().unwrap();
    let w = f.get(&format!(
        "/api/projects/files?project={}&q=x",
        query(other.path().to_str().unwrap())
    ));
    assert_eq!(w.status, 404);
}

#[test]
fn the_config_is_written() {
    let f = Fixture::new();
    let body = f.ok(
        "PUT",
        "/api/config",
        json!({"permissions": "full", "compact_at": 0.5, "max_tool_calls": 10}),
    );
    assert_eq!(body["permissions"], "full");
    assert_eq!(body["compact_at"], 0.5);
    assert_eq!(body["max_tool_calls"], 10);
    assert_eq!(f.read("/api/state")["config"]["permissions"], "full");
    assert_eq!(
        f.status("PUT", "/api/config", json!({"permissions": "sometimes"})),
        400
    );
    let body = f.ok("PUT", "/api/config", json!({"listen": "127.0.0.1:9999"}));
    assert_eq!(body["note"], "Listen changes take effect on restart");
    for remote in ["0.0.0.0:80", ":8137", "192.0.2.10:8137"] {
        let w = f.call("PUT", "/api/config", json!({"listen": remote}));
        assert_eq!(w.status, 400, "{remote}");
    }
}

#[test]
fn the_tools_view_lists_every_tool() {
    let f = Fixture::new();
    let body = f.read("/api/tools");
    assert_eq!(list(&body["tools"]).len(), 16);
    let minimal = strings(&body["sent"]["minimal"]);
    assert_eq!(
        (minimal.len(), minimal[0], minimal[4]),
        (5, "read", "processes")
    );
    let prompt = body["prompts"]["minimal"].as_str().unwrap();
    assert!(
        prompt.contains("Tools: read, write, edit, bash, processes."),
        "{prompt}"
    );
    assert!(!prompt.contains("grep"), "{prompt}");
    let prompt = body["prompts"]["full"].as_str().unwrap();
    assert!(
        prompt.contains("Tools: read, read_image, grep, web_search, write, edit, remember, schedule, todo_write, ask_user_question, write_plan, exit_plan_mode, subagent, send_message, bash, processes."),
        "{prompt}"
    );
}

#[test]
fn the_config_route_does_not_set_a_model() {
    let f = Fixture::new();
    f.ok("PUT", "/api/config", json!({"model": "Delta3.8-27B Q5"}));
    assert_eq!(f.agent_record(&f.agent)["model"], "Alpha-12B");
}

#[test]
fn moving_an_agent_drops_what_was_read() {
    let f = Fixture::new();
    f.read("/api/state");
    f.point_at("http://127.0.0.1:1", "llamacpp");
    assert_ne!(f.read("/api/state")["detect_error"], "");
}

#[test]
fn agents_are_created_renamed_and_deleted() {
    let f = Fixture::new();
    let second = f.add_agent(json!({"name": "Studio", "url": f.upstream, "model": "Beta 30B Q5"}));
    let body = f.read("/api/agents");
    assert_eq!(list(&body["agents"]).len(), 2);
    assert_eq!(body["agent"], f.agent.as_str());
    assert_eq!(
        f.status("POST", "/api/agents", json!({"name": "studio"})),
        409
    );
    assert_eq!(f.status("POST", "/api/agents", json!({"name": "  "})), 400);
    assert_eq!(
        f.status("PUT", "/api/agents/agt_nothing", json!({"name": "x"})),
        404
    );
    let saved = f.ok(
        "PUT",
        &format!("/api/agents/{second}"),
        json!({"name": "Renamed", "instructions": " Be brief. "}),
    );
    assert_eq!(saved["saved"]["name"], "Renamed");
    assert_eq!(saved["saved"]["instructions"], "Be brief.");
    let body = f.ok("DELETE", &format!("/api/agents/{}", f.agent), Value::Null);
    assert_eq!(body["agent"], second.as_str());
    let body = f.ok("DELETE", &format!("/api/agents/{second}"), Value::Null);
    assert_eq!(body["agent"], "");
    assert_eq!(body["agents"], json!([]));
    assert_eq!(
        f.status("POST", "/api/sessions", json!({"project": f.project})),
        400
    );
}

#[test]
fn concurrency_is_kept_in_range() {
    let f = Fixture::new();
    let id = f.add_agent(json!({"name": "Fanning", "url": f.upstream}));
    let agent = format!("/api/agents/{id}");
    assert_eq!(
        f.ok("PUT", &agent, json!({"name": "Fanning"}))["saved"]["concurrency"],
        1
    );
    assert_eq!(
        f.ok("PUT", &agent, json!({"concurrency": 6}))["saved"]["concurrency"],
        6
    );
    for bad in [0, config::MAX_CONCURRENCY + 1] {
        assert_eq!(
            f.status("PUT", &agent, json!({"concurrency": bad})),
            400,
            "{bad}"
        );
    }
    assert_eq!(f.agent_record(&id)["concurrency"], 6);
}

#[test]
fn a_key_round_trips() {
    let f = Fixture::new();
    let id = f.add_agent(json!({"name": "Keyed", "url": f.upstream, "key": "sk-a-key"}));
    let agent = format!("/api/agents/{id}");
    assert_eq!(f.agent_record(&id)["key"], "sk-a-key");
    assert_eq!(
        f.ok("PUT", &agent, json!({"name": "Keyed"}))["saved"]["key"],
        "sk-a-key"
    );
    assert_eq!(f.ok("PUT", &agent, json!({"key": ""}))["saved"]["key"], "");
    assert_eq!(f.agent_record(&id)["key"], "");
}

#[test]
fn a_probe_takes_a_key_that_is_not_stored() {
    let f = Fixture::new();
    let guarded = serve(|asked| {
        if asked.header("authorization") != "Bearer sk-typed" {
            return Answer::json(401, r#"{"error":{"message":"bad key"}}"#);
        }
        Answer::json(200, captured("llm/testdata/captured/openai-models.json"))
    });
    let body = f.ok(
        "POST",
        "/api/agents/probe",
        json!({"url": guarded, "key": "sk-typed"}),
    );
    assert_eq!(list(&body["models"]).len(), 1, "{body}");
    let body = f.ok("POST", "/api/agents/probe", json!({"url": guarded}));
    assert_eq!(body["models_kind"], "auth", "{body}");
}

#[test]
fn the_model_list_follows_the_active_agent() {
    let f = Fixture::new();
    let other = openai();
    assert_eq!(list(&f.read("/api/models")["models"]).len(), 6);
    let id = f.add_agent(json!({"name": "Elsewhere", "url": other, "model": "Delta3.8-27B"}));
    f.ok("POST", &format!("/api/agents/{id}/select"), Value::Null);
    assert_eq!(list(&f.read("/api/models")["models"]).len(), 1);
}

#[test]
fn a_probe_reports_a_failure_in_the_body() {
    let f = Fixture::new();
    let body = f.ok("POST", "/api/agents/probe", json!({"url": f.upstream}));
    assert_eq!(body["mode"], "router");
    assert_eq!(list(&body["models"]).len(), 6);
    let body = f.ok(
        "POST",
        "/api/agents/probe",
        json!({"url": "http://127.0.0.1:1"}),
    );
    assert_eq!(body["mode"], "unknown");
    assert_ne!(body["detect_error"], "");
    assert_eq!(body["detect_kind"], "unreachable");
    assert_eq!(
        f.status("POST", "/api/agents/probe", json!({"url": "ftp://x"})),
        400
    );
}

#[test]
fn the_state_with_no_agents() {
    let f = Fixture::new();
    f.ok("DELETE", &format!("/api/agents/{}", f.agent), Value::Null);
    let body = f.read("/api/state");
    assert_eq!(body["mode"], "unknown");
    assert_eq!(body["agent"], "");
    assert_eq!(body["agents"], json!([]));
    assert_eq!(body["models"], json!([]));
    assert!(
        body["detect_error"]
            .as_str()
            .unwrap()
            .contains("No agent is selected"),
        "{body}"
    );
}

fn note(f: &Fixture, session: &str, text: &str) {
    f.hub
        .publish(session, Event::new("status_entry").field("content", text));
}

#[test]
fn a_stream_replays_and_resyncs() {
    let f = Fixture::new();
    for i in 0..3 {
        note(&f, "s1", &i.to_string());
    }
    let got = f.events("/api/events?session=s1&from=1", &[]).take(2);
    assert_eq!(got[0]["seq"], 2);
    assert_eq!(got[1]["content"], "2");
    let got = f
        .events("/api/events?session=s1", &[("Last-Event-ID", "2")])
        .next();
    assert_eq!(got["seq"], 3);
    for _ in 0..522 {
        note(&f, "s1", "x");
    }
    let got = f.events("/api/events?session=s1&from=1", &[]).next();
    assert_eq!(got["type"], "resync");
}

#[test]
fn a_mark_from_before_a_restart_resyncs() {
    let f = Fixture::new();
    note(&f, "s1", "0");
    let ahead = f.hub.subscribe("s1", 800);
    assert_eq!(ahead.replay.len(), 1);
    assert_eq!(ahead.replay[0].kind, "resync");
    assert!(f.hub.subscribe("s1", 1).replay.is_empty());
}

#[test]
fn a_slow_reader_is_told_to_resync_and_stays() {
    let f = Fixture::new();
    let slow = f.hub.subscribe("s2", 0);
    for _ in 0..306 {
        note(&f, "s2", "x");
    }
    assert_eq!(slow.live.try_next().unwrap().kind, "resync");
    assert!(slow.live.try_next().is_none());
}

fn text(f: &Fixture, session: &str, kind: &'static str, word: &str) {
    f.hub.publish(session, Event::new(kind).field("text", word));
}

#[test]
fn streamed_text_goes_out_as_one_frame() {
    let f = Fixture::new();
    for word in ["one ", "two ", "three"] {
        text(&f, "s4", "delta", word);
    }
    let got = f.events("/api/events?session=s4&from=0", &[]).next();
    assert_eq!(got["text"], "one two three");
}

#[test]
fn an_event_sends_the_text_waiting_before_it() {
    let f = Fixture::new();
    text(&f, "s5", "delta", "hi");
    f.hub.publish("s5", Event::new("done"));
    let got = f.events("/api/events?session=s5&from=0", &[]).take(2);
    assert_eq!(got[0]["text"], "hi");
    assert_eq!(got[1]["type"], "done");
}

#[test]
fn thinking_and_the_reply_are_separate_frames() {
    let f = Fixture::new();
    text(&f, "s6", "reasoning", "why");
    text(&f, "s6", "delta", "because");
    let got = f.events("/api/events?session=s6&from=0", &[]).take(2);
    assert_eq!(
        (got[0]["type"].as_str(), got[0]["text"].as_str()),
        (Some("reasoning"), Some("why"))
    );
    assert_eq!(
        (got[1]["type"].as_str(), got[1]["text"].as_str()),
        (Some("delta"), Some("because"))
    );
}

#[test]
fn a_frame_names_its_id_in_lowercase() {
    let f = Fixture::new();
    note(&f, "s7", "x");
    let mut events = f.events("/api/events?session=s7&from=0", &[]);
    events.next();
    assert_eq!(
        events.seen.first().map(String::as_str),
        Some("id: 1"),
        "{:?}",
        events.seen
    );
}

#[test]
fn a_reconnect_resumes_from_the_header() {
    let f = Fixture::new();
    for i in 0..4 {
        note(&f, "s8", &i.to_string());
    }
    let got = f
        .events("/api/events?session=s8&from=1", &[("Last-Event-ID", "3")])
        .next();
    assert_eq!(got["seq"], 4);
}

#[test]
fn a_view_carries_the_reply_still_streaming() {
    let f = Fixture::new();
    let id = f.new_session();
    f.block(&[
        data(r#"{"choices":[{"delta":{"reasoning_content":"Thinking"}}]}"#),
        data(r#"{"choices":[{"delta":{"content":"Hello "}}]}"#),
        data(r#"{"choices":[{"delta":{"content":"world"}}]}"#),
        data(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read","arguments":"{\"pa"}}]}}]}"#),
    ]);
    f.send(&id, "hi");
    let mut body = Value::Null;
    wait("the reply holds the call", || {
        body = f.session(&id);
        body["reply"]["tool_calls"]
            .as_array()
            .is_some_and(|c| c.len() == 1)
    });
    let reply = &body["reply"];
    assert_eq!(reply["content"], "Hello world");
    assert_eq!(reply["reasoning"], "Thinking");
    assert!(
        reply["since"]
            .as_str()
            .is_some_and(|s| !s.starts_with("0001"))
    );
    assert_eq!(reply["tool_calls"][0]["id"], "call_1");
    assert_eq!(reply["tool_calls"][0]["name"], "read");
    assert_eq!(reply["tool_calls"][0]["arguments"], "{\"pa");

    let seq = body["last_seq"].as_u64().unwrap() as usize;
    let (mut said, mut thought) = (String::new(), String::new());
    for e in f
        .events(&format!("/api/events?session={id}&from=0"), &[])
        .take(seq)
    {
        match e["type"].as_str() {
            Some("delta") => said += e["text"].as_str().unwrap(),
            Some("reasoning") => thought += e["text"].as_str().unwrap(),
            _ => {}
        }
    }
    assert_eq!(
        (said.as_str(), thought.as_str()),
        ("Hello world", "Thinking")
    );
    f.ok("POST", &format!("/api/sessions/{id}/stop"), Value::Null);
    f.wait_idle(&id);
    assert!(f.session(&id).get("reply").is_none());
}

#[test]
fn the_session_feed_reports_every_session() {
    let f = Fixture::new();
    let (busy, quiet) = (f.new_session(), f.new_session());
    f.block(&[]);
    f.send(&busy, "hi");
    f.wait_streaming(&busy);
    let mut events = f.events("/api/events/sessions", &[]);
    let first = events.next();
    assert_eq!(first["states"][&busy], "streaming", "{first}");
    assert!(first["states"].get(&quiet).is_none(), "{first}");
    f.ok("POST", &format!("/api/sessions/{busy}/stop"), Value::Null);
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let e = events.next();
        if e["session"] == busy.as_str() && e["state"] == "idle" {
            break;
        }
        assert!(Instant::now() < until, "the stop did not reach the feed");
    }
    f.wait_idle(&busy);
    assert_eq!(f.engine.state(&busy), TurnState::Idle);
}

#[test]
fn a_process_count_reaches_the_watchers() {
    let f = Fixture::new();
    let id = f.new_session();
    let mut events = f.events("/api/events/sessions", &[]);
    assert!(events.next().get("running").is_some());
    f.hub.publish(&id, Event::new("procs").field("running", &2));
    loop {
        let e = events.next();
        if e["session"] == id.as_str() && e["running"] == 2 {
            break;
        }
    }
}

#[test]
fn a_stream_needs_a_session() {
    let f = Fixture::new();
    assert_eq!(f.get("/api/events").status, 400);
}

#[test]
fn tool_events_carry_their_index() {
    let f = Fixture::new();
    f.hub.publish(
        "s3",
        Event::new("tool_call")
            .field("index", &0)
            .field("id", "call_0"),
    );
    f.hub.publish(
        "s3",
        Event::new("tool_output")
            .field("index", &0)
            .field("output", "x"),
    );
    for e in f.events("/api/events?session=s3&from=0", &[]).take(2) {
        assert!(e.get("index").is_some(), "{e}");
    }
}

#[test]
fn an_unknown_route_is_not_found() {
    let f = Fixture::new();
    assert_eq!(f.get("/api/nothing").status, 404);
}

#[test]
fn a_panic_is_contained() {
    let f = Fixture::new();
    f.desktop.0.clear_poison();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = f.desktop.0.lock().unwrap();
        panic!("poison the fake desktop");
    }));
    let w = f.call("POST", "/api/fs/pick", Value::Null);
    assert_eq!(w.status, 500);
    assert!(w.text().contains("Internal error"), "{}", w.text());
    f.desktop.0.clear_poison();
    assert_eq!(f.get("/api/state").status, 200);
}

fn chooses(f: &Fixture, answer: Result<Vec<String>, PickError>) {
    *f.desktop.0.lock().unwrap() = answer;
}

#[test]
fn a_folder_is_picked() {
    let f = Fixture::new();
    chooses(&f, Ok(vec!["/Users/user/src/thing".to_owned()]));
    assert_eq!(
        f.ok("POST", "/api/fs/pick", Value::Null)["path"],
        "/Users/user/src/thing"
    );
    chooses(&f, Ok(Vec::new()));
    let w = f.call("POST", "/api/fs/pick", Value::Null);
    assert_eq!(w.status, 200);
    assert!(w.text().contains(r#""path":null"#), "{}", w.text());
    chooses(&f, Err(PickError::NoDialog));
    let w = f.call("POST", "/api/fs/pick", Value::Null);
    assert_eq!(w.status, 501);
    assert!(
        w.text().contains("install zenity or kdialog"),
        "{}",
        w.text()
    );
}

#[test]
fn a_dialog_failure_reads_the_same_for_folders_and_files() {
    let f = Fixture::new();
    for error in [
        PickError::NoDialog,
        PickError::Failed("The dialog did not answer in time: try again".to_owned()),
    ] {
        chooses(&f, Err(error.clone()));
        for body in [Value::Null, json!({"kind": "file"})] {
            let said = f.call("POST", "/api/fs/pick", body).json()["error"].clone();
            assert_eq!(said, error.to_string().as_str());
            assert!(
                !said
                    .as_str()
                    .unwrap()
                    .to_lowercase()
                    .contains("type the path")
            );
        }
    }
}

#[test]
fn only_a_chosen_file_is_previewed() {
    let f = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, data: &[u8]| {
        let path = dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let (img, other, note) = (
        put("shot.png", PNG),
        put("other.png", PNG),
        put("note.txt", b"hello"),
    );
    let preview = |path: &str| f.get(&format!("/api/fs/picked?path={}", query(path)));
    let pick = |paths: Vec<String>| {
        chooses(&f, Ok(paths));
        f.ok("POST", "/api/fs/pick", json!({"kind": "file"}));
    };
    pick(vec![img.clone(), note.clone()]);
    let w = preview(&img);
    assert_eq!((w.status, w.header("content-type")), (200, "image/png"));
    assert_eq!(preview(&other).status, 404);
    let w = preview(&note);
    assert_eq!((w.status, w.text().as_str()), (200, "hello"));
    assert!(w.header("content-type").starts_with("text/plain"));
    assert_ne!(w.header("content-security-policy"), "");
    let pdf = put("spec.pdf", b"%PDF-1.4\n%%EOF\n");
    pick(vec![pdf.clone()]);
    let w = preview(&pdf);
    assert_eq!(
        (w.status, w.header("content-type")),
        (200, "application/pdf")
    );
    assert_eq!(w.header("content-security-policy"), "");
    let deck = put("deck.pptx", b"PK\x03\x04rest");
    pick(vec![deck.clone()]);
    assert_eq!(preview(&deck).status, 415);
}

#[test]
fn a_paste_is_stored_under_its_name() {
    use base64::Engine as _;
    let f = Fixture::new();
    let encode = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let words = encode(b"pasted words\n");
    let body = f.ok(
        "POST",
        "/api/fs/paste",
        json!({"name": "Pasted text.txt", "data": words}),
    );
    let path = std::path::PathBuf::from(body["path"].as_str().unwrap());
    assert_eq!(path.file_name().unwrap(), "Pasted text.txt");
    assert_eq!(std::fs::read(&path).unwrap(), b"pasted words\n");
    let uploads = path.parent().unwrap().parent().unwrap();
    for name in [
        "../../escape.txt",
        "/etc/escape.txt",
        "a/b/../../../escape.txt",
    ] {
        let body = f.ok(
            "POST",
            "/api/fs/paste",
            json!({"name": name, "data": words}),
        );
        let got = std::path::PathBuf::from(body["path"].as_str().unwrap());
        assert_eq!(got.file_name().unwrap(), "escape.txt");
        assert_eq!(got.parent().unwrap().parent().unwrap(), uploads, "{name}");
    }
    let big = encode(&vec![b'a'; tools::MAX_ATTACHMENT as usize + 1]);
    let w = f.call(
        "POST",
        "/api/fs/paste",
        json!({"name": "Huge.txt", "data": big}),
    );
    assert_eq!(w.status, 413);
    assert!(w.text().contains("the limit is 256 kb"), "{}", w.text());
    assert_eq!(
        f.status(
            "POST",
            "/api/fs/paste",
            json!({"name": "Empty.txt", "data": ""})
        ),
        400
    );
    assert_eq!(
        f.status(
            "POST",
            "/api/fs/paste",
            json!({"name": "Bad.png", "data": "not base64!"})
        ),
        400
    );
}

#[test]
fn a_resend_rewrites_the_last_message() {
    let f = Fixture::new();
    f.frames(&says("hello"));
    let id = f.new_session();
    let w = f.send(&id, "hi");
    assert_eq!(w.status, 202);
    let seq = w.json()["seq"].as_i64().unwrap();
    assert_ne!(seq, 0);
    f.wait_idle(&id);
    let resend = format!("/api/sessions/{id}/resend");
    assert_eq!(
        f.status("POST", &resend, json!({"seq": seq + 100, "text": "ho"})),
        409
    );
    let mark = f.session(&id)["last_seq"].as_i64().unwrap();
    let mut events = f.events(&format!("/api/events?session={id}&from={mark}"), &[]);
    assert_eq!(
        f.status("POST", &resend, json!({"seq": seq, "text": "ho"})),
        202
    );
    // A title written for the first turn can arrive ahead of the resync.
    assert!((0..6).any(|_| events.next()["type"] == "resync"));
    f.wait_idle(&id);
    let snap = f.session(&id);
    let entries = list(&snap["entries"]);
    assert_eq!(entries.len(), 2, "{snap}");
    assert_eq!(entries[0]["content"], "ho");
    assert_eq!(entries[0]["edited"], true);
}

#[test]
fn a_turn_follows_the_agents_address() {
    let f = Fixture::new();
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    let other = serve(move |request| {
        seen.lock().unwrap().push(request.path().to_owned());
        match request.path() {
            "/props" => Answer::json(200, captured("llm/testdata/captured/props-router.json")),
            "/v1/models" => Answer::json(200, captured("llm/testdata/captured/v1-models.json")),
            _ => Answer::stream(&says("hi")),
        }
    });
    f.point_at(&other, "llamacpp");
    let id = f.new_session();
    assert_eq!(f.send(&id, "hi").status, 202);
    f.wait_idle(&id);
    let asked = asked.lock().unwrap();
    assert!(
        asked.iter().any(|p| p == "/v1/chat/completions"),
        "{asked:?}"
    );
}

#[test]
fn an_attachment_is_served_by_its_id() {
    let f = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("shot.png");
    std::fs::write(&src, PNG).unwrap();
    let (id, _) = f.files.put(src.to_str().unwrap()).unwrap();
    let w = f.get(&format!("/api/files/{id}"));
    assert_eq!((w.status, w.header("content-type")), (200, "image/png"));
    assert_eq!(w.body, PNG);
    assert_eq!(f.get("/api/files/file_nope").status, 404);
}

#[test]
fn the_protocol_is_carried_and_checked() {
    let f = Fixture::new();
    let id = f.add_agent(json!({
        "name": "Cloud", "url": "https://api.openai.com",
        "protocol": "responses", "model": "gpt-5.6-luna",
    }));
    assert_eq!(f.agent_record(&id)["protocol"], "responses");
    assert_eq!(
        f.status(
            "PUT",
            &format!("/api/agents/{id}"),
            json!({"protocol": "grpc"})
        ),
        400
    );
    assert_eq!(f.agent_record(&f.agent)["protocol"], "llamacpp");
    assert_eq!(f.agent_record(&id)["protocol"], "responses");
}

#[test]
fn a_probe_reads_the_address_as_the_protocol_named() {
    let f = Fixture::new();
    let upstream = serve(|asked| match asked.path() {
        "/props" => Answer::json(200, captured("llm/testdata/captured/props-router.json")),
        "/v1/models" => Answer::json(200, captured("llm/testdata/captured/openai-models.json")),
        _ => Answer::missing(),
    });
    for (protocol, mode) in [
        ("llamacpp", "router"),
        ("chat", "list"),
        ("responses", "list"),
    ] {
        let body = f.ok(
            "POST",
            "/api/agents/probe?refresh=1",
            json!({"url": upstream, "protocol": protocol}),
        );
        assert_eq!(body["mode"], mode, "{protocol}: {body}");
        assert_eq!(body["detect_error"], "", "{protocol}");
    }
}

#[test]
fn a_subagent_run_is_not_listed() {
    let f = Fixture::new();
    let parent = f.ok("POST", "/api/sessions", json!({"project": f.project}));
    let parent = parent["id"].as_str().unwrap();
    let mut child = f.sessions.load(parent).unwrap();
    child.id = store::new_id();
    child.parent = parent.to_owned();
    child.title = "review internal/llm".to_owned();
    child.entries.0 = vec![store::Entry {
        seq: 1,
        kind: "assistant".into(),
        role: "assistant".into(),
        content: "reviewed".into(),
        in_context: true,
        visible: true,
        usage: Some(store::CallUsage {
            reported: true,
            prompt: 9000,
            completion: 200,
            ..Default::default()
        }),
        ..Default::default()
    }];
    child.entries.1 = true;
    f.sessions.save(&child).unwrap();

    let all = f.read("/api/sessions");
    assert!(
        list(&all["sessions"])
            .iter()
            .all(|s| s["id"] != child.id.as_str()),
        "{all}"
    );
    assert_eq!(f.session(&child.id)["parent"], parent);
    let held = f.session(parent);
    let kids = list(&held["children"]);
    assert_eq!(kids.len(), 1, "{held}");
    assert_eq!(kids[0]["id"], child.id.as_str());
    assert_eq!(kids[0]["agent"], "Local");
    assert_eq!(kids[0]["state"], "idle");
    assert_eq!(kids[0]["fill"], 9200);
}

#[test]
fn the_state_carries_the_search_block() {
    let f = Fixture::new();
    let s = f.read("/api/state")["search"].clone();
    assert_eq!(s["provider"], "");
    assert_eq!(s["ready"], false);
    assert_eq!(
        (&s["max_hits"], &s["max_chars"], &s["timeout_s"]),
        (&json!(10), &json!(4000), &json!(20))
    );
    assert_eq!(s["known"], json!(["exa"]));
    assert_eq!(list(&s["providers"]).len(), 1);
    assert_eq!(s["providers"][0]["name"], "exa");
    assert_eq!(s["providers"][0]["url"], "https://api.exa.ai");
    assert_eq!(s["providers"][0]["key"], "");
}

#[test]
fn the_search_settings_round_trip() {
    let f = Fixture::new();
    let account = json!([{"name": "exa", "url": "https://api.exa.ai", "key": "sk-exa-test"}]);
    let s = f.ok(
        "PUT",
        "/api/search",
        json!({"provider": "exa", "max_hits": 5, "max_chars": 8000, "timeout_s": 30, "providers": account}),
    )["search"]
        .clone();
    assert_eq!(s["provider"], "exa");
    assert_eq!(s["ready"], true);
    assert_eq!(s["max_hits"], 5);
    assert_eq!(s["timeout_s"], 30);
    let s = f.ok(
        "PUT",
        "/api/search",
        json!({"provider": "", "providers": account}),
    )["search"]
        .clone();
    assert_eq!(s["provider"], "");
    assert_eq!(s["ready"], false);
    assert_eq!(s["providers"][0]["key"], "sk-exa-test");
}

#[test]
fn search_settings_out_of_range_are_refused() {
    let f = Fixture::new();
    for (body, says) in [
        (
            json!({"provider": "nope"}),
            "Provider \"nope\" is not in the list of allowed providers: leave it empty to turn search off",
        ),
        (json!({"max_hits": 0}), "Results is outside 1 to 25"),
        (json!({"max_hits": 26}), "Results is outside 1 to 25"),
        (
            json!({"max_chars": 100}),
            "Characters is outside 500 to 100000",
        ),
        (
            json!({"max_chars": 200000}),
            "Characters is outside 500 to 100000",
        ),
        (
            json!({"timeout_s": 0}),
            "Timeout is outside 1 to 120 seconds",
        ),
        (
            json!({"providers": [{"name": "exa", "url": "ftp://x"}]}),
            "Address \"ftp://x\" is not an http or https URL with a host",
        ),
    ] {
        let w = f.call("PUT", "/api/search", body.clone());
        assert_eq!(w.status, 400, "{body}");
        assert_eq!(w.json()["error"], says, "{body}");
    }
    assert_eq!(f.read("/api/state")["search"]["ready"], false);
}

#[test]
fn a_search_probe_answers_in_the_body() {
    let f = Fixture::new();
    let good = serve(|asked| {
        if asked.path() != "/search" || asked.header("authorization") != "Bearer sk-exa-test" {
            return Answer::missing();
        }
        Answer::json(200, captured("search/testdata/exa-check.json"))
    });
    let body = f.ok(
        "POST",
        "/api/search/probe",
        json!({"provider": "exa", "url": good, "key": "sk-exa-test"}),
    );
    assert_eq!(body["ok"], true, "{body}");
    let bad = serve(|_| Answer::json(401, captured("search/testdata/exa-401.json")));
    let body = f.ok(
        "POST",
        "/api/search/probe",
        json!({"provider": "exa", "url": bad, "key": "sk-wrong"}),
    );
    assert_eq!(body["ok"], false);
    assert!(
        body["error"].as_str().unwrap().contains("Invalid API key"),
        "{body}"
    );
    for body in [
        json!({"provider": "", "key": "k"}),
        json!({"provider": "nope", "key": "k"}),
        json!({"provider": "exa", "url": "ftp://x", "key": "k"}),
    ] {
        assert_eq!(
            f.status("POST", "/api/search/probe", body.clone()),
            400,
            "{body}"
        );
    }
}

#[test]
fn memory_that_cannot_be_read() {
    let f = Fixture::new();
    let path = f.cfg.paths().memory.clone();
    std::fs::write(&path, "x".repeat(config::MAX_MEMORY_BYTES + 1)).unwrap();
    let w = f.get("/api/memory");
    assert_eq!(w.status, 200);
    assert!(!w.json()["problem"].is_null(), "{}", w.text());
    assert_eq!(
        f.status("PUT", "/api/memory", json!({"base": [], "notes": ["one"]})),
        400
    );
    let put = json!({"notes": ["one"], "replace": true});
    f.ok("PUT", "/api/memory", put.clone());
    assert_eq!(f.status("PUT", "/api/memory", put), 409);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(f.get("/api/memory").status, 500);
}

#[test]
fn mcp_servers_are_saved_and_probed() {
    let f = Fixture::new();
    assert_eq!(f.read("/api/mcp")["servers"], json!([]));
    let body = f.ok(
        "PUT",
        "/api/mcp",
        json!({"servers": [
            {"name": "blender", "transport": "stdio", "command": "uvx", "args": ["blender-mcp"],
             "env": {"A": "1", " ": "dropped"}, "allow": ["get_objects_summary"]},
            {"name": "figma", "transport": "http", "url": "not-a-url"},
        ]}),
    );
    let servers = list(&body["servers"]);
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0]["name"], "blender");
    assert_eq!(servers[0]["state"], "idle");
    assert_eq!(servers[0]["env"], json!({"A": "1"}));
    assert!(
        servers[1]["problem"]
            .as_str()
            .unwrap()
            .starts_with("An http server needs a url")
    );
    let held = f
        .mcp
        .server("blender")
        .expect("the running servers were not told");
    assert!(held.allow.iter().any(|t| t == "get_objects_summary"));
    for bad in [
        json!({"servers": [{"name": "bad name"}]}),
        json!({"servers": [{"name": "a", "command": "x"}, {"name": "a", "command": "y"}]}),
        json!({"servers": [{"name": "a", "command": "x", "timeout_s": 99999}]}),
    ] {
        assert_eq!(f.status("PUT", "/api/mcp", bad.clone()), 400, "{bad}");
    }
    let w = f.call(
        "POST",
        "/api/mcp/probe",
        json!({"name": "x", "transport": "stdio"}),
    );
    assert_eq!(w.status, 200);
    assert!(
        w.text().contains(r#""ok":false"#) && w.text().contains("needs a command"),
        "{}",
        w.text()
    );
    let w = f.call(
        "POST",
        "/api/mcp/probe",
        json!({"name": "x", "command": "/no/such/server"}),
    );
    assert_eq!(w.status, 200);
    assert!(
        w.text().contains("The server did not start"),
        "{}",
        w.text()
    );
}

#[test]
fn git_from_no_repository_to_a_commit() {
    let f = Fixture::new();
    let q = format!("?project={}", query(&f.project));
    let body = f.read(&format!("/api/git{q}"));
    assert_eq!(
        (&body["available"], &body["repo"]),
        (&json!(true), &json!(false)),
        "{body}"
    );
    f.ok("POST", "/api/git/init", json!({"project": f.project}));
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
    ] {
        let done = std::process::Command::new("git")
            .args(["-C", &f.project, "config", key, value])
            .status()
            .unwrap();
        assert!(done.success());
    }
    f.write("a.txt", b"one\n");
    let body = f.read(&format!("/api/git{q}"));
    assert_eq!(body["repo"], true);
    let unstaged = list(&body["status"]["unstaged"]);
    assert_eq!(unstaged.len(), 1);
    assert_eq!(unstaged[0]["path"], "a.txt");
    assert_eq!(unstaged[0]["state"], "untracked");
    f.ok(
        "POST",
        "/api/git/stage",
        json!({"project": f.project, "paths": ["a.txt"]}),
    );
    let made = f.ok(
        "POST",
        "/api/git/commit",
        json!({"project": f.project, "message": "First"}),
    );
    assert_ne!(made["hash"].as_str().unwrap_or(""), "");
    let log = f.read(&format!("/api/git/log{q}"));
    assert_eq!(list(&log["commits"]).len(), 1);
    assert_eq!(log["commits"][0]["subject"], "First");
    let w = f.call(
        "POST",
        "/api/git/commit",
        json!({"project": f.project, "message": "Nothing"}),
    );
    assert_eq!(w.status, 409, "{}", w.text());
    assert!(
        w.json()["error"]
            .as_str()
            .unwrap()
            .starts_with("Commit failed: "),
        "{}",
        w.text()
    );
    assert_eq!(f.get("/api/git?project=/nowhere").status, 404);
}

#[test]
fn a_project_path_is_revealed_copied_and_opened() {
    let f = Fixture::new();
    let id = f.new_session();
    f.write("page.html", b"<p>hi</p>");
    f.write("run.sh", b"#!/bin/sh\n");
    f.write("web/refused.html", b"x");
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("x.html"), "no").unwrap();
    std::os::unix::fs::symlink(outside.path(), format!("{}/out", f.project)).unwrap();
    let act = |action: &str, path: &str| {
        let target = format!("/api/sessions/{id}/files/{action}?path={}", query(path));
        f.call("POST", &target, Value::Null)
    };
    assert_eq!(act("reveal", "web").status, 204);
    assert_eq!(act("copy", "page.html").status, 204);
    assert_eq!(act("open", "page.html").status, 204);
    assert_eq!(act("copy", "web").status, 400);
    assert_eq!(act("open", "run.sh").status, 400);
    assert_eq!(act("open", "web").status, 400);
    assert_eq!(act("delete", "page.html").status, 404);
    assert_eq!(act("open", "missing.html").status, 404);
    for path in ["../x.html", "out/x.html", "/etc/hosts"] {
        assert_eq!(act("reveal", path).status, 403, "{path}");
    }
    let w = act("open", "web/refused.html");
    assert_eq!(w.status, 501);
    assert!(w.text().contains("The desktop refused"), "{}", w.text());
    let ran = f.desktop.1.lock().unwrap();
    let seen: Vec<(&str, &str, bool)> = ran
        .iter()
        .map(|(a, p, d)| (a.as_str(), p.strip_prefix(&f.project).unwrap(), *d))
        .collect();
    assert_eq!(
        seen,
        [
            ("reveal", "/web", true),
            ("copy", "/page.html", false),
            ("open", "/page.html", false),
            ("open", "/web/refused.html", false),
        ]
    );
}

#[test]
fn malformed_requests_are_refused() {
    let f = Fixture::new();
    let mut headers = Fixture::authed().to_vec();
    headers.push(("Host", "evil.example"));
    assert_eq!(f.request("GET", "/api/state", &headers, b"").status, 400);
    assert_eq!(f.request("GET", "*", &Fixture::authed(), b"").status, 400);
    for open in ["[", "{\"a\":"] {
        let w = f.raw("POST", "/api/projects", open.repeat(20000).as_bytes());
        assert_eq!(w.status, 400);
        assert!(w.text().contains("exceeded max depth"), "{}", w.text());
    }
}

#[test]
fn hundreds_of_streams_leave_the_server_answering() {
    let f = Fixture::new();
    let id = f.new_session();
    let streams: Vec<Events> = (0..300)
        .map(|_| f.events(&format!("/api/events?session={id}"), &[]))
        .collect();
    assert_eq!(f.get("/api/state").status, 200);
    drop(streams);
    // A reader that never reads, while the session's frames pile up.
    let stalled = f.events(&format!("/api/events?session={id}"), &[]);
    for _ in 0..2000 {
        note(&f, &id, &"x".repeat(4000));
    }
    assert_eq!(f.get("/api/state").status, 200);
    drop(stalled);
}

#[test]
fn a_pipe_is_not_opened() {
    let f = Fixture::new();
    let id = f.new_session();
    let made = std::process::Command::new("mkfifo")
        .arg(format!("{}/pipe", f.project))
        .status()
        .unwrap();
    assert!(made.success());
    for raw in ["", "&raw=1"] {
        let w = f.get(&format!("/api/sessions/{id}/file?path=pipe{raw}"));
        assert_eq!(w.status, 400, "{}", w.text());
    }
}

#[test]
fn a_write_finishes_though_its_reader_leaves() {
    let f = Fixture::new();
    // A connection noticed as closed before its request starts is a matter of
    // timing, so each shape of request is sent many times.
    let renamed: Vec<String> = (0..40).map(|_| f.new_session()).collect();
    let deleted: Vec<String> = (0..40).map(|_| f.new_session()).collect();
    for (rename, delete) in renamed.iter().zip(&deleted) {
        for (method, id, body) in [
            ("PUT", rename, &br#"{"title":"kept"}"#[..]),
            ("DELETE", delete, &b""[..]),
        ] {
            let target = format!("/api/sessions/{id}");
            drop(open(f.addr, method, &target, &Fixture::authed(), body));
        }
    }
    wait("every title is stored and every session deleted", || {
        renamed
            .iter()
            .all(|id| f.sessions.load(id).is_ok_and(|s| s.title == "kept"))
            && deleted.iter().all(|id| !f.sessions.has(id))
    });
}

#[test]
fn a_write_whose_body_never_arrived_whole_is_not_made() {
    let f = Fixture::new();
    let id = f.new_session();
    let body = br#"{"title":"cut"}"#;
    for half_close in [false, true] {
        for sent in [0, body.len() - 3] {
            let mut stream = std::net::TcpStream::connect(f.addr).unwrap();
            let mut head = format!("PUT /api/sessions/{id} HTTP/1.1\r\n");
            for (name, value) in Fixture::authed() {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body[..sent]).unwrap();
            if half_close {
                stream.shutdown(std::net::Shutdown::Write).unwrap();
                // Read to the end, so the server is done with the request.
                let _ = stream.read_to_end(&mut Vec::new());
            }
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_ne!(f.sessions.load(&id).unwrap().title, "cut");
}

/// Every route, with a value where one stands.
const ROUTES: &[(&str, &str)] = &[
    ("GET", "state"),
    ("GET", "models"),
    ("GET", "models/props"),
    ("GET", "tools"),
    ("PUT", "config"),
    ("PUT", "search"),
    ("POST", "search/probe"),
    ("POST", "fs/pick"),
    ("GET", "fs/picked"),
    ("POST", "fs/paste"),
    ("GET", "files/x"),
    ("POST", "projects"),
    ("PUT", "projects"),
    ("DELETE", "projects"),
    ("GET", "projects/files"),
    ("GET", "allowlist"),
    ("DELETE", "allowlist"),
    ("GET", "git"),
    ("GET", "git/log"),
    ("GET", "git/show"),
    ("GET", "git/branches"),
    ("GET", "git/patch"),
    ("POST", "git/init"),
    ("POST", "git/x"),
    ("GET", "sessions"),
    ("POST", "sessions"),
    ("GET", "sessions/x"),
    ("PUT", "sessions/x"),
    ("DELETE", "sessions/x"),
    ("POST", "sessions/x/git/draft"),
    ("GET", "sessions/x/processes"),
    ("POST", "sessions/x/processes/y/stop"),
    ("GET", "sessions/x/processes/y/output"),
    ("POST", "sessions/x/calls/y/z"),
    ("GET", "sessions/x/file"),
    ("GET", "sessions/x/dir"),
    ("POST", "sessions/x/files/y"),
    ("PUT", "sessions/x/mode"),
    ("PUT", "sessions/x/effort"),
    ("PUT", "sessions/x/permissions"),
    ("POST", "sessions/x/message"),
    ("POST", "sessions/x/resend"),
    ("POST", "sessions/x/stop"),
    ("POST", "sessions/x/answer-now"),
    ("PUT", "sessions/x/steers/y"),
    ("DELETE", "sessions/x/steers/y"),
    ("POST", "sessions/x/steers/y/now"),
    ("POST", "sessions/x/compact"),
    ("POST", "permissions/x"),
    ("POST", "questions/x"),
    ("GET", "agents"),
    ("POST", "agents"),
    ("POST", "agents/probe"),
    ("PUT", "agents/x"),
    ("DELETE", "agents/x"),
    ("POST", "agents/x/select"),
    ("GET", "memory"),
    ("PUT", "memory"),
    ("GET", "routines"),
    ("POST", "routines"),
    ("PUT", "routines/x"),
    ("DELETE", "routines/x"),
    ("POST", "routines/x/run"),
    ("GET", "mcp"),
    ("PUT", "mcp"),
    ("POST", "mcp/probe"),
    ("GET", "events"),
    ("GET", "events/sessions"),
];

fn escaped(segment: &str) -> String {
    format!("%{:02x}{}", segment.as_bytes()[0], &segment[1..])
}

/// The ways one path can be written so that a check and a router might differ.
fn forms(route: &str) -> Vec<String> {
    let parts: Vec<&str> = std::iter::once("api").chain(route.split('/')).collect();
    let mut out = vec![format!("/{}", parts.join("/"))];
    for i in 0..parts.len() {
        for part in [
            escaped(parts[i]),
            escaped(parts[i]).replace('%', "%25"),
            format!("/{}", parts[i]),
            format!("./{}", parts[i]),
            format!("x/../{}", parts[i]),
            format!("%2e%2e/{}", parts[i]),
            format!("x%2f..%2f{}", parts[i]),
        ] {
            let mut bent: Vec<String> = parts.iter().map(|p| (*p).to_owned()).collect();
            bent[i] = part;
            out.push(format!("/{}", bent.join("/")));
        }
    }
    // A bad escape in any place a value can stand, with "api" itself escaped.
    for i in 1..parts.len() {
        let mut bent: Vec<String> = parts.iter().map(|p| (*p).to_owned()).collect();
        bent[0] = "%61pi".to_owned();
        bent[i] = "%zz".to_owned();
        out.push(format!("/{}", bent.join("/")));
    }
    out.push(format!("/%61pi/{route}/%zz"));
    out.push(format!("/{}%2f{}", parts[0], parts[1..].join("/")));
    out
}

#[test]
fn no_way_of_writing_a_path_skips_the_token() {
    let f = Fixture::new();
    for (method, route) in ROUTES {
        for path in forms(route) {
            let w = f.request(method, &path, &[("Host", HOST)], b"{}");
            let front = w.status == 200 && w.text().starts_with("Open the URL");
            assert!(
                front || [307, 400, 401].contains(&w.status),
                "{method} {path} = {} {}",
                w.status,
                w.text()
            );
        }
    }
    assert_eq!(
        f.request("GET", "/%61pi/git/%zz", &[("Host", HOST)], b"")
            .status,
        400
    );
}

#[test]
fn a_host_or_origin_that_cannot_be_read_is_refused() {
    let f = Fixture::new();
    let auth = "Authorization: Bearer test-token\r\nConnection: close\r\n";
    for (version, lines, want) in [
        ("1.1", "Host: \u{e9}vil.com\r\n".to_owned(), "400"),
        ("1.1", "Host: a b\r\n".to_owned(), "400"),
        ("1.1", String::new(), "400"),
        ("1.0", String::new(), "200"),
        (
            "1.1",
            format!("Host: {HOST}\r\nOrigin: http://\u{e9}vil.com\r\n"),
            "403",
        ),
    ] {
        let mut stream = std::net::TcpStream::connect(f.addr).unwrap();
        let head = format!("GET /api/allowlist HTTP/{version}\r\n{auth}{lines}\r\n");
        stream.write_all(head.as_bytes()).unwrap();
        let mut said = [0; 12];
        stream.read_exact(&mut said).unwrap();
        assert_eq!(&said[9..], want.as_bytes(), "HTTP/{version} {lines:?}");
    }
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
fn an_abandoned_mcp_probe_stops_its_server() {
    let f = Fixture::new();
    let held = f.home.path().join("pid");
    let script = format!("echo $$ > {}; exec sleep 60", held.display());
    let body = json!({"name": "s", "command": "sh", "args": ["-c", script]}).to_string();
    let request = open(
        f.addr,
        "POST",
        "/api/mcp/probe",
        &Fixture::authed(),
        body.as_bytes(),
    );
    let mut pid = String::new();
    wait("the probe starts", || {
        pid = std::fs::read_to_string(&held)
            .unwrap_or_default()
            .trim()
            .to_owned();
        !pid.is_empty()
    });
    drop(request);
    wait("the probed server stops", || !alive(&pid));
}

#[test]
fn an_abandoned_dialog_is_closed() {
    let f = Fixture::new();
    chooses(&f, Ok(vec!["/wait".to_owned()]));
    let request = open(f.addr, "POST", "/api/fs/pick", &Fixture::authed(), b"");
    wait("the dialog opens", || OPEN_DIALOG.load(Ordering::Relaxed));
    drop(request);
    wait("the dialog closes", || {
        CLOSED_DIALOG.load(Ordering::Relaxed)
    });
}

/// An address that takes a request and never answers, and says when the
/// caller has gone.
fn silent() -> (String, std::sync::mpsc::Receiver<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (gone, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let gone = gone.clone();
            std::thread::spawn(move || {
                let mut buffer = [0; 4096];
                while stream.read(&mut buffer).is_ok_and(|n| n > 0) {}
                let _ = gone.send(());
            });
        }
    });
    (url, heard)
}

#[test]
fn an_abandoned_agent_probe_leaves_the_address() {
    let f = Fixture::new();
    let (url, heard) = silent();
    let body = json!({"url": url}).to_string();
    let request = open(
        f.addr,
        "POST",
        "/api/agents/probe",
        &Fixture::authed(),
        body.as_bytes(),
    );
    std::thread::sleep(Duration::from_millis(300));
    drop(request);
    heard
        .recv_timeout(Duration::from_secs(2))
        .expect("the address is still being read");
}

#[test]
fn a_commit_finishes_though_its_reader_leaves() {
    let f = Fixture::new();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-C", &f.project])
            .args(args)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    for args in [
        &["init"][..],
        &["config", "user.name", "Test"],
        &["config", "user.email", "test@example.com"],
        &["config", "commit.gpgsign", "false"],
    ] {
        assert!(git(args).0);
    }
    f.write("a.txt", b"one\n");
    assert!(git(&["add", "a.txt"]).0);
    let hook = format!("{}/.git/hooks/pre-commit", f.project);
    std::fs::write(&hook, "#!/bin/sh\ntouch \"$0.ran\"\nsleep 1\n").unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let body = json!({"project": f.project, "message": "Kept"}).to_string();
    let request = open(
        f.addr,
        "POST",
        "/api/git/commit",
        &Fixture::authed(),
        body.as_bytes(),
    );
    wait("the hook runs", || {
        std::path::Path::new(&format!("{hook}.ran")).exists()
    });
    drop(request);
    wait("the commit is made", || {
        git(&["log", "--format=%s"]).1.trim() == "Kept"
    });
}
