package tui

import (
	"reflect"
	"strings"
	"testing"
)

func TestAgentEditMasksAPIKeyAndShowsFields(t *testing.T) {
	a := &app{
		agentID: "ag_1",
		agents: []Agent{{
			ID:       "ag_1",
			Name:     "Gyro",
			Enabled:  true,
			URL:      "http://127.0.0.1:8080",
			Key:      "sk-top-secret-value",
			Protocol: "chat",
			Model:    "gyro-purplehat-41",
			Effort:   "high",
		}},
		editAgentID: "ag_1",
	}
	items := a.agentEditItems()
	if len(items) < 15 {
		t.Fatalf("expected full agent editor fields, got %d", len(items))
	}
	for _, it := range items {
		if strings.Contains(it.Badge, "sk-top-secret") || strings.Contains(it.Hint, "sk-top-secret") {
			t.Fatalf("raw API key leaked into UI item: %+v", it)
		}
	}
	if items[3].Name != "API key" || items[3].Badge != "set (hidden)" {
		t.Fatalf("unexpected API key badge: %+v", items[3])
	}
}

func TestMCPEditSwitchesBetweenStdioAndHTTP(t *testing.T) {
	a := &app{
		mcpList: []MCPServer{
			{Name: "local", Enabled: true, Transport: "stdio", Command: "npx", Args: []string{"-y", "srv"}, Env: map[string]string{"API_TOKEN": "secret123", "PORT": "8080"}},
			{Name: "remote", Enabled: true, Transport: "http", URL: "https://mcp.example.com", Headers: map[string]string{"Authorization": "Bearer xyz"}},
		},
	}

	a.openMCPEdit(0)
	stdioNames := map[string]bool{}
	for _, it := range a.mcpEditItems() {
		stdioNames[it.Name] = true
	}
	if !stdioNames["Command"] || !stdioNames["Args"] || stdioNames["URL"] {
		t.Fatalf("stdio editor fields mismatch: %+v", stdioNames)
	}

	// Verify sensitive env var is masked in KV view.
	a.openMCPKV("env")
	for _, it := range a.mcpKVItems() {
		if strings.Contains(it.Badge, "secret123") {
			t.Fatalf("sensitive env var leaked: %+v", it)
		}
		if it.Name == "API_TOKEN" && it.Badge != "••••••" {
			t.Fatalf("expected masked token, got %q", it.Badge)
		}
		if it.Name == "PORT" && it.Badge != "8080" {
			t.Fatalf("expected plain PORT, got %q", it.Badge)
		}
	}

	// Esc navigates back: mcp-kv -> mcp-edit -> mcp.
	a.pickKey(key{Name: "esc"})
	if !a.pick || a.pickKind != "mcp-edit" {
		t.Fatalf("expected mcp-edit after esc from mcp-kv, got pick=%v kind=%q", a.pick, a.pickKind)
	}
	a.pickKey(key{Name: "esc"})
	if !a.pick || a.pickKind != "mcp" {
		t.Fatalf("expected mcp list after esc from mcp-edit, got pick=%v kind=%q", a.pick, a.pickKind)
	}

	a.openMCPEdit(1)
	httpNames := map[string]bool{}
	for _, it := range a.mcpEditItems() {
		httpNames[it.Name] = true
	}
	if !httpNames["URL"] || !httpNames["Headers"] || httpNames["Command"] {
		t.Fatalf("http editor fields mismatch: %+v", httpNames)
	}
}

func TestSplitArgsAndCSV(t *testing.T) {
	got := splitArgs(`-y "@modelcontextprotocol/server-fs" '/tmp/my dir'`)
	want := []string{"-y", "@modelcontextprotocol/server-fs", "/tmp/my dir"}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("splitArgs = %q, want %q", got, want)
	}
	csv := splitCSV(" read , write, , search ")
	wantCSV := []string{"read", "write", "search"}
	if !reflect.DeepEqual(csv, wantCSV) {
		t.Fatalf("splitCSV = %q, want %q", csv, wantCSV)
	}
}
