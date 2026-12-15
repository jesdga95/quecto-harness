package tui

import (
	"fmt"
	"sort"
	"strconv"
	"strings"
)

// isSensitiveKey reports whether a header or env var name looks like a secret
// so its value stays masked in list views.
func isSensitiveKey(k string) bool {
	u := strings.ToUpper(k)
	for _, needle := range []string{"TOKEN", "KEY", "SECRET", "PASS", "AUTH", "CRED"} {
		if strings.Contains(u, needle) {
			return true
		}
	}
	return false
}

func fmtOptFloat(v *float64) string {
	if v == nil {
		return "server default"
	}
	return strconv.FormatFloat(*v, 'f', -1, 64)
}

func fmtOptInt(v *int) string {
	if v == nil {
		return "server default"
	}
	return strconv.Itoa(*v)
}

func fmtBool(v bool) string {
	if v {
		return "on"
	}
	return "off"
}

func splitCSV(s string) []string {
	var out []string
	for _, part := range strings.Split(s, ",") {
		if t := strings.TrimSpace(part); t != "" {
			out = append(out, t)
		}
	}
	return out
}

// splitArgs splits shell-style arguments honoring single and double quotes.
func splitArgs(s string) []string {
	var out []string
	var cur strings.Builder
	var quote rune
	inTok := false
	for _, r := range s {
		switch {
		case quote != 0:
			if r == quote {
				quote = 0
			} else {
				cur.WriteRune(r)
			}
		case r == '\'' || r == '"':
			quote = r
			inTok = true
		case r == ' ' || r == '\t':
			if inTok {
				out = append(out, cur.String())
				cur.Reset()
				inTok = false
			}
		default:
			cur.WriteRune(r)
			inTok = true
		}
	}
	if inTok {
		out = append(out, cur.String())
	}
	return out
}

func (a *app) editingAgent() *Agent {
	for i := range a.agents {
		if a.agents[i].ID == a.editAgentID {
			return &a.agents[i]
		}
	}
	return nil
}

func (a *app) openAgentEdit(id string) {
	a.refreshState()
	a.mu.Lock()
	a.editAgentID = id
	a.pick = true
	a.pickKind = "agent-edit"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) agentEditItems() []command {
	ag := a.editingAgent()
	if ag == nil {
		return nil
	}
	keyBadge := "(none)"
	if ag.Key != "" {
		keyBadge = "set (hidden)"
	}
	instBadge := "(none)"
	if strings.TrimSpace(ag.Instructions) != "" {
		instBadge = clip(oneLine(ag.Instructions), 24)
	}
	descBadge := "(none)"
	if strings.TrimSpace(ag.Description) != "" {
		descBadge = clip(ag.Description, 24)
	}
	return []command{
		{Category: "Connection", Name: "Name", Badge: nonEmpty(ag.Name, "(unnamed)"), Hint: "Display name for this agent"},
		{Category: "Connection", Name: "Enabled", Badge: fmtBool(ag.Enabled), Active: ag.Enabled, Hint: "Toggle whether this agent can answer or accept delegated work"},
		{Category: "Connection", Name: "URL", Badge: clip(nonEmpty(ag.URL, "(unset)"), 30), Hint: "Base http or https address of the model server"},
		{Category: "Connection", Name: "API key", Badge: keyBadge, Hint: "Bearer key sent to the model server (never shown in plaintext)"},
		{Category: "Connection", Name: "Protocol", Badge: nonEmpty(ag.Protocol, "default"), Hint: "Cycle wire protocol spoken by this server"},
		{Category: "Connection", Name: "Model", Badge: clip(nonEmpty(ag.Model, "(unset)"), 28), Hint: "Model identifier sent on requests"},
		{Category: "Connection", Name: "Effort", Badge: nonEmpty(ag.Effort, "medium"), Hint: "Cycle default reasoning effort: auto, off, low, medium, high, xhigh"},

		{Category: "Context & sampling", Name: "Max context", Badge: fmtOptInt(ag.MaxContext), Hint: "Override context window size in tokens (blank = server reported)"},
		{Category: "Context & sampling", Name: "Max output tokens", Badge: fmtOptInt(ag.MaxTokens), Hint: "Cap completion length in tokens (blank = server default)"},
		{Category: "Context & sampling", Name: "Temperature", Badge: fmtOptFloat(ag.Temperature), Hint: "0 to 2 (blank = server default)"},
		{Category: "Context & sampling", Name: "Top P", Badge: fmtOptFloat(ag.TopP), Hint: "0 to 1 (blank = server default)"},
		{Category: "Context & sampling", Name: "Top K", Badge: fmtOptInt(ag.TopK), Hint: "0 to 1000 (blank = server default)"},
		{Category: "Context & sampling", Name: "Repeat penalty", Badge: fmtOptFloat(ag.RepeatPenalty), Hint: "0 to 2 (blank = server default)"},
		{Category: "Context & sampling", Name: "Seed", Badge: fmtOptInt(ag.Seed), Hint: "Deterministic seed integer (blank = random)"},
		{Category: "Context & sampling", Name: "Preserve reasoning", Badge: fmtBool(ag.PreserveReasoning), Active: ag.PreserveReasoning, Hint: "Send earlier thinking blocks back on subsequent turns"},

		{Category: "Role & delegation", Name: "Concurrency", Badge: fmt.Sprint(max(1, ag.Concurrency)), Hint: "Parallel subagent runs allowed on this agent (1 to 8)"},
		{Category: "Role & delegation", Name: "Description", Badge: descBadge, Hint: "One-line role summary other agents read when delegating"},
		{Category: "Role & delegation", Name: "Instructions", Badge: instBadge, Hint: "Extra system instructions appended for this agent"},

		{Category: "Actions", Name: "Test connection (probe)", Badge: "probe", Hint: "Contact the server and list available models without loading them"},
		{Category: "Actions", Name: "Select as active agent", Badge: "active", Active: ag.ID == a.agentID, Hint: "Make this the primary agent answering sessions"},
		{Category: "Actions", Name: "Delete agent", Badge: "danger", Hint: "Remove this agent from ~/.quecto-harness/config.json"},
	}
}

func (a *app) saveAgentPatch(id string, patch map[string]any, reopenEdit bool, okMsg string) {
	if a.c == nil || a.root == nil {
		return
	}
	if _, err := a.c.UpdateAgent(a.root, id, patch); err != nil {
		a.noticeErr(err.Error())
		return
	}
	a.refreshState()
	if id == a.agentID {
		if ag := a.editingAgent(); ag != nil {
			a.mu.Lock()
			a.m.Model = ag.Model
			a.mu.Unlock()
		}
	}
	if okMsg != "" {
		a.notice(okMsg)
	}
	if reopenEdit {
		a.mu.Lock()
		a.pick = true
		a.pickKind = "agent-edit"
		a.mu.Unlock()
		a.ping()
	}
}

func (a *app) agentEditSelect(idx int) {
	ag := a.editingAgent()
	if ag == nil {
		a.pick = false
		return
	}
	id := ag.ID
	keepIdx := idx
	reopen := func() {
		a.openAgentEdit(id)
		a.mu.Lock()
		a.pickIdx = keepIdx
		a.mu.Unlock()
		a.ping()
	}
	switch idx {
	case 0: // Name
		a.pick = false
		a.openPrompt("Agent name", "Display name for this agent.", ag.Name, func(v string) {
			if t := strings.TrimSpace(v); t != "" {
				a.saveAgentPatch(id, map[string]any{"name": t}, false, "")
			}
			reopen()
		})
	case 1: // Enabled
		a.saveAgentPatch(id, map[string]any{"enabled": !ag.Enabled}, true, "")
	case 2: // URL
		a.pick = false
		a.openPrompt("Agent URL", "Model server http/https base URL (e.g. http://127.0.0.1:8080).", ag.URL, func(v string) {
			a.saveAgentPatch(id, map[string]any{"url": strings.TrimSpace(v)}, false, "")
			reopen()
		})
	case 3: // API key
		a.pick = false
		a.openPrompt("Agent API key", "Enter a new API key, or leave blank to clear.", "", func(v string) {
			a.saveAgentPatch(id, map[string]any{"key": strings.TrimSpace(v)}, false, "")
			reopen()
		})
	case 4: // Protocol cycle
		protos := a.protocolNames()
		next := protos[0]
		for i, p := range protos {
			if p == ag.Protocol {
				next = protos[(i+1)%len(protos)]
				break
			}
		}
		a.saveAgentPatch(id, map[string]any{"protocol": next}, true, "")
	case 5: // Model
		a.pick = false
		a.openPrompt("Agent model", "Model ID sent on requests.", ag.Model, func(v string) {
			a.saveAgentPatch(id, map[string]any{"model": strings.TrimSpace(v)}, false, "")
			reopen()
		})
	case 6: // Effort cycle
		next := effortLevels[0].id
		for i, lv := range effortLevels {
			if lv.id == ag.Effort {
				next = effortLevels[(i+1)%len(effortLevels)].id
				break
			}
		}
		a.saveAgentPatch(id, map[string]any{"effort": next}, true, "")
	case 7: // Max context
		a.pick = false
		cur := ""
		if ag.MaxContext != nil {
			cur = strconv.Itoa(*ag.MaxContext)
		}
		a.openPrompt("Max context", "Token window override (e.g. 131072), or blank for server default.", cur, func(v string) {
			t := strings.TrimSpace(v)
			if t == "" {
				a.saveAgentPatch(id, map[string]any{"max_context": nil}, false, "")
			} else if n, err := strconv.Atoi(t); err == nil {
				a.saveAgentPatch(id, map[string]any{"max_context": n}, false, "")
			} else {
				a.noticeErr("Enter an integer token count or leave blank")
			}
			reopen()
		})
	case 8: // Max output tokens
		a.pick = false
		cur := ""
		if ag.MaxTokens != nil {
			cur = strconv.Itoa(*ag.MaxTokens)
		}
		a.openPrompt("Max output tokens", "Maximum output tokens per reply, or blank for server default.", cur, func(v string) {
			t := strings.TrimSpace(v)
			if t == "" {
				a.saveAgentPatch(id, map[string]any{"max_tokens": nil}, false, "")
			} else if n, err := strconv.Atoi(t); err == nil {
				a.saveAgentPatch(id, map[string]any{"max_tokens": n}, false, "")
			} else {
				a.noticeErr("Enter an integer token count or leave blank")
			}
			reopen()
		})
	case 9: // Temperature
		a.pick = false
		cur := ""
		if ag.Temperature != nil {
			cur = fmtOptFloat(ag.Temperature)
		}
		a.openPrompt("Temperature", "Sampling temperature (0 to 2), or blank for server default.", cur, func(v string) {
			t := strings.TrimSpace(v)
			if t == "" {
				a.saveAgentPatch(id, map[string]any{"temperature": nil}, false, "")
			} else if f, err := strconv.ParseFloat(t, 64); err == nil {
				a.saveAgentPatch(id, map[string]any{"temperature": f}, false, "")
			} else {
				a.noticeErr("Enter a number between 0 and 2 or leave blank")
			}
			reopen()
		})
	case 10: // Top P
		a.pick = false
		cur := ""
		if ag.TopP != nil {
			cur = fmtOptFloat(ag.TopP)
		}
		a.openPrompt("Top P", "Nucleus sampling (0 to 1), or blank for server default.", cur, func(v string) {
			t := strings.TrimSpace(v)
			if t == "" {
				a.saveAgentPatch(id, map[string]any{"top_p": nil}, false, "")
			} else if f, err := strconv.ParseFloat(t, 64); err == nil {
				a.saveAgentPatch(id, map[string]any{"top_p": f}, false, "")
			} else {
				a.noticeErr("Enter a number between 0 and 1 or leave blank")
			}
			reopen()
		})
	case 11: // Top K
		a.pick = false
		cur := ""
		if ag.TopK != nil {
			cur = strconv.Itoa(*ag.TopK)
		}
		a.openPrompt("Top K", "Top K sampling (0 to 1000), or blank for server default.", cur, func(v string) {
			t := strings.TrimSpace(v)
			if t == "" {
				a.saveAgentPatch(id, map[string]any{"top_k": nil}, false, "")
			} else if n, err := strconv.Atoi(t); err == nil {
				a.saveAgentPatch(id, map[string]any{"top_k": n}, false, "")
			} else {
				a.noticeErr("Enter an integer between 0 and 1000 or leave blank")
			}
			reopen()
		})
	case 12: // Repeat penalty
		a.pick = false
		cur := ""
		if ag.RepeatPenalty != nil {
			cur = fmtOptFloat(ag.RepeatPenalty)
		}
		a.openPrompt("Repeat penalty", "Penalty between 0 and 2, or blank for server default.", cur, func(v string) {
			t := strings.TrimSpace(v)
			if t == "" {
				a.saveAgentPatch(id, map[string]any{"repeat_penalty": nil}, false, "")
			} else if f, err := strconv.ParseFloat(t, 64); err == nil {
				a.saveAgentPatch(id, map[string]any{"repeat_penalty": f}, false, "")
			} else {
				a.noticeErr("Enter a number between 0 and 2 or leave blank")
			}
			reopen()
		})
	case 13: // Seed
		a.pick = false
		cur := ""
		if ag.Seed != nil {
			cur = strconv.Itoa(*ag.Seed)
		}
		a.openPrompt("Seed", "Integer RNG seed, or blank for random.", cur, func(v string) {
			t := strings.TrimSpace(v)
			if t == "" {
				a.saveAgentPatch(id, map[string]any{"seed": nil}, false, "")
			} else if n, err := strconv.Atoi(t); err == nil {
				a.saveAgentPatch(id, map[string]any{"seed": n}, false, "")
			} else {
				a.noticeErr("Enter an integer seed or leave blank")
			}
			reopen()
		})
	case 14: // Preserve reasoning
		a.saveAgentPatch(id, map[string]any{"preserve_reasoning": !ag.PreserveReasoning}, true, "")
	case 15: // Concurrency
		a.pick = false
		a.openPrompt("Concurrency", "Max simultaneous subagent runs (1 to 8).", fmt.Sprint(max(1, ag.Concurrency)), func(v string) {
			if n, err := strconv.Atoi(strings.TrimSpace(v)); err == nil {
				a.saveAgentPatch(id, map[string]any{"concurrency": n}, false, "")
			} else {
				a.noticeErr("Enter an integer between 1 and 8")
			}
			reopen()
		})
	case 16: // Description
		a.pick = false
		a.openPrompt("Agent description", "Short role summary read by other agents.", ag.Description, func(v string) {
			a.saveAgentPatch(id, map[string]any{"description": strings.TrimSpace(v)}, false, "")
			reopen()
		})
	case 17: // Instructions
		a.pick = false
		a.openPrompt("Agent instructions", "System instructions appended for this agent.", ag.Instructions, func(v string) {
			a.saveAgentPatch(id, map[string]any{"instructions": strings.TrimSpace(v)}, false, "")
			reopen()
		})
	case 18: // Probe
		a.pick = false
		a.probeAgentView(ag)
	case 19: // Select active
		a.pick = false
		if err := a.c.SelectAgent(a.root, id); err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.refreshState()
		a.mu.Lock()
		a.m.Model = ag.Model
		a.mu.Unlock()
		if a.m.ID == "" && a.project != "" {
			a.ensureSession()
		}
		a.notice("Active agent: " + ag.Name)
	case 20: // Delete
		a.pick = false
		a.deleteAgentConfirm(*ag)
	}
}

func (a *app) protocolNames() []string {
	if len(a.protocols) > 0 {
		out := make([]string, 0, len(a.protocols))
		for _, p := range a.protocols {
			out = append(out, p.Name)
		}
		return out
	}
	return []string{"llamacpp", "chat", "responses", "anthropic"}
}

func (a *app) createAgentPrompt() {
	a.pick = false
	a.openPrompt("Create new agent", "Name the new agent (you can configure URL, protocol and model next).", "", func(v string) {
		name := strings.TrimSpace(v)
		if name == "" {
			return
		}
		created, err := a.c.CreateAgent(a.root, map[string]any{"name": name, "enabled": true})
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.refreshState()
		a.openAgentEdit(created.ID)
	})
}

func (a *app) deleteAgentConfirm(ag Agent) {
	a.openConfirm("Delete agent", "Delete agent \""+clip(ag.Name, 40)+"\"?", func() {
		if err := a.c.DeleteAgent(a.root, ag.ID); err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.refreshState()
		a.notice("Deleted agent " + ag.Name)
		a.openAgents()
	})
}

func (a *app) probeAgentView(ag *Agent) {
	if a.c == nil || a.root == nil || ag == nil {
		return
	}
	res, err := a.c.ProbeAgent(a.root, ag.ID)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	th := a.theme
	var out []string
	out = append(out, bold+th.Edge+"Endpoint"+reset)
	out = append(out, fmt.Sprintf("  %sURL:%s %s", th.Subtle, reset, nonEmpty(ag.URL, "(unset)")))
	out = append(out, fmt.Sprintf("  %sProtocol:%s %s   %sMode:%s %s", th.Subtle, reset, nonEmpty(ag.Protocol, "default"), th.Subtle, reset, nonEmpty(res.Mode, "unknown")))
	if res.Build != "" {
		out = append(out, fmt.Sprintf("  %sBuild:%s %s", th.Subtle, reset, res.Build))
	}
	if res.DetectError != "" {
		out = append(out, "", th.Red+"Detect error: "+res.DetectError+reset)
	}
	if res.ModelsError != "" {
		out = append(out, "", th.Red+"Models error: "+res.ModelsError+reset)
	}
	out = append(out, "", bold+th.Accent+fmt.Sprintf("Models (%d)", len(res.Models))+reset)
	for _, m := range res.Models {
		dot := th.Subtle + "○"
		if m.Status == "loaded" {
			dot = th.Ok + "●"
		}
		extra := m.Status
		if m.CtxHint > 0 {
			extra += " · " + fmtTokens(m.CtxHint)
		}
		mark := ""
		if m.ID == ag.Model {
			mark = " " + th.Warn + "(selected)" + reset
		}
		out = append(out, fmt.Sprintf("  %s%s %s%s %s%s%s", dot, reset, th.Text, m.ID, th.Subtle, extra, reset)+mark)
	}
	a.mu.Lock()
	a.viewModal = &viewer{Title: "Probe · " + ag.Name, Subtitle: ag.URL, Lines: out, Footer: "↑↓ scroll · Esc close"}
	a.viewKind = "probe-agent"
	a.mu.Unlock()
	a.ping()
}

// --- MCP Server full CRUD & Probe editor ---

func (a *app) editingMCP() *MCPServer {
	if a.editMCPIdx < 0 || a.editMCPIdx >= len(a.mcpList) {
		return nil
	}
	return &a.mcpList[a.editMCPIdx]
}

func (a *app) openMCPEdit(idx int) {
	if idx < 0 || idx >= len(a.mcpList) {
		return
	}
	a.mu.Lock()
	a.editMCPIdx = idx
	a.pick = true
	a.pickKind = "mcp-edit"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) mcpEditItems() []command {
	srv := a.editingMCP()
	if srv == nil {
		return nil
	}
	tr := nonEmpty(srv.Transport, "stdio")
	out := []command{
		{Category: "Server", Name: "Name", Badge: srv.Name, Hint: "Letters, digits, - and _, up to 32 chars"},
		{Category: "Server", Name: "Enabled", Badge: fmtBool(srv.Enabled), Active: srv.Enabled, Hint: "Toggle whether this MCP server is offered to turns"},
		{Category: "Server", Name: "Transport", Badge: tr, Hint: "Toggle between stdio (local command) and http (remote endpoint)"},
	}
	if tr == "http" {
		out = append(out,
			command{Category: "HTTP endpoint", Name: "URL", Badge: clip(nonEmpty(srv.URL, "(unset)"), 32), Hint: "MCP HTTP endpoint URL"},
			command{Category: "HTTP endpoint", Name: "Headers", Badge: fmt.Sprintf("%d entries", len(srv.Headers)), Hint: "Open key-value editor for HTTP headers"},
		)
	} else {
		out = append(out,
			command{Category: "Stdio command", Name: "Command", Badge: clip(nonEmpty(srv.Command, "(unset)"), 30), Hint: "Executable to spawn (e.g. npx, uvx, node, python3)"},
			command{Category: "Stdio command", Name: "Args", Badge: clip(nonEmpty(strings.Join(srv.Args, " "), "(none)"), 30), Hint: "Space-separated arguments (supports quotes)"},
			command{Category: "Stdio command", Name: "Working dir (cwd)", Badge: clip(nonEmpty(srv.Cwd, "(project)"), 28), Hint: "Optional working folder (blank runs in the project folder)"},
			command{Category: "Stdio command", Name: "Environment vars", Badge: fmt.Sprintf("%d entries", len(srv.Env)), Hint: "Open key-value editor for environment variables"},
		)
	}
	allowBadge := "(ask)"
	if len(srv.Allow) > 0 {
		allowBadge = clip(strings.Join(srv.Allow, ", "), 26)
	}
	disBadge := "(none)"
	if len(srv.Disabled) > 0 {
		disBadge = clip(strings.Join(srv.Disabled, ", "), 26)
	}
	timeoutBadge := "default"
	if srv.TimeoutS > 0 {
		timeoutBadge = fmt.Sprintf("%ds", srv.TimeoutS)
	}
	out = append(out,
		command{Category: "Policy & limits", Name: "Timeout (s)", Badge: timeoutBadge, Hint: "Tool call timeout in seconds (0 = default, max 3600)"},
		command{Category: "Policy & limits", Name: "Read only", Badge: fmtBool(srv.ReadOnly), Active: srv.ReadOnly, Hint: "Allow this server in Plan mode and read-only turns"},
		command{Category: "Policy & limits", Name: "Auto-allowed tools", Badge: allowBadge, Hint: "Comma-separated tool names allowed without prompting (* for all)"},
		command{Category: "Policy & limits", Name: "Disabled tools", Badge: disBadge, Hint: "Comma-separated tool names hidden from the model"},
		command{Category: "Actions", Name: "Test server (probe & list tools)", Badge: "probe", Hint: "Start the server, inspect every exposed tool and stop it"},
		command{Category: "Actions", Name: "Delete MCP server", Badge: "danger", Hint: "Remove this server from ~/.quecto-harness/mcp.json"},
	)
	return out
}

func (a *app) saveMCPList(next []MCPServer, keepIdx int, reopenEdit bool) {
	if a.c == nil || a.root == nil {
		return
	}
	updated, err := a.c.SetMCP(a.root, next)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	a.mcpList = updated
	go a.refreshTelemetry()
	if reopenEdit && a.editMCPIdx >= 0 && a.editMCPIdx < len(a.mcpList) {
		a.mu.Lock()
		a.pick = true
		a.pickKind = "mcp-edit"
		a.pickIdx = keepIdx
		a.mu.Unlock()
		a.ping()
	}
}

func (a *app) mcpEditSelect(idx int) {
	srv := a.editingMCP()
	if srv == nil {
		a.pick = false
		return
	}
	items := a.mcpEditItems()
	if idx < 0 || idx >= len(items) {
		return
	}
	field := items[idx].Name
	saveField := func(mutate func(*MCPServer)) {
		next := append([]MCPServer(nil), a.mcpList...)
		mutate(&next[a.editMCPIdx])
		a.saveMCPList(next, idx, true)
	}
	switch field {
	case "Name":
		a.pick = false
		a.openPrompt("MCP server name", "Letters, digits, - and _, up to 32 characters.", srv.Name, func(v string) {
			if t := strings.TrimSpace(v); t != "" {
				saveField(func(s *MCPServer) { s.Name = t })
			} else {
				a.openMCPEdit(a.editMCPIdx)
			}
		})
	case "Enabled":
		saveField(func(s *MCPServer) { s.Enabled = !s.Enabled })
	case "Transport":
		saveField(func(s *MCPServer) {
			if s.Transport == "http" {
				s.Transport = "stdio"
			} else {
				s.Transport = "http"
			}
		})
	case "URL":
		a.pick = false
		a.openPrompt("MCP HTTP URL", "Full http or https endpoint URL.", srv.URL, func(v string) {
			saveField(func(s *MCPServer) { s.URL = strings.TrimSpace(v) })
		})
	case "Headers":
		a.openMCPKV("headers")
	case "Command":
		a.pick = false
		a.openPrompt("MCP command", "Executable to run (e.g. npx, uvx, node).", srv.Command, func(v string) {
			saveField(func(s *MCPServer) { s.Command = strings.TrimSpace(v) })
		})
	case "Args":
		a.pick = false
		a.openPrompt("MCP arguments", "Space-separated arguments (quotes supported).", strings.Join(srv.Args, " "), func(v string) {
			saveField(func(s *MCPServer) { s.Args = splitArgs(v) })
		})
	case "Working dir (cwd)":
		a.pick = false
		a.openPrompt("Working directory", "Optional cwd, or leave blank to use the active project.", srv.Cwd, func(v string) {
			saveField(func(s *MCPServer) { s.Cwd = strings.TrimSpace(v) })
		})
	case "Environment vars":
		a.openMCPKV("env")
	case "Timeout (s)":
		a.pick = false
		a.openPrompt("MCP timeout (s)", "Seconds before a tool call times out (0 to 3600).", strconv.Itoa(srv.TimeoutS), func(v string) {
			if n, err := strconv.Atoi(strings.TrimSpace(v)); err == nil && n >= 0 && n <= 3600 {
				saveField(func(s *MCPServer) { s.TimeoutS = n })
			} else {
				a.noticeErr("Enter seconds between 0 and 3600")
				a.openMCPEdit(a.editMCPIdx)
			}
		})
	case "Read only":
		saveField(func(s *MCPServer) { s.ReadOnly = !s.ReadOnly })
	case "Auto-allowed tools":
		a.pick = false
		a.openPrompt("Auto-allowed tools", "Comma-separated tool names allowed without prompting (* for all).", strings.Join(srv.Allow, ", "), func(v string) {
			saveField(func(s *MCPServer) { s.Allow = splitCSV(v) })
		})
	case "Disabled tools":
		a.pick = false
		a.openPrompt("Disabled tools", "Comma-separated tool names hidden from the model.", strings.Join(srv.Disabled, ", "), func(v string) {
			saveField(func(s *MCPServer) { s.Disabled = splitCSV(v) })
		})
	case "Test server (probe & list tools)":
		a.pick = false
		a.probeMCPView(*srv)
	case "Delete MCP server":
		a.pick = false
		a.deleteMCPConfirm(a.editMCPIdx)
	}
}

func (a *app) createMCPPrompt() {
	a.pick = false
	a.openPrompt("Add MCP server", "Server name (letters, digits, - and _, max 32).", "", func(v string) {
		name := strings.TrimSpace(v)
		if name == "" {
			return
		}
		fresh := MCPServer{Name: name, Enabled: true, Transport: "stdio", TimeoutS: 30}
		next := append(append([]MCPServer(nil), a.mcpList...), fresh)
		updated, err := a.c.SetMCP(a.root, next)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.mcpList = updated
		go a.refreshTelemetry()
		for i, s := range a.mcpList {
			if s.Name == name {
				a.openMCPEdit(i)
				return
			}
		}
		a.openMCP()
	})
}

func (a *app) deleteMCPConfirm(idx int) {
	if idx < 0 || idx >= len(a.mcpList) {
		return
	}
	name := a.mcpList[idx].Name
	a.openConfirm("Delete MCP server", "Remove MCP server \""+name+"\"?", func() {
		next := make([]MCPServer, 0, len(a.mcpList)-1)
		for i, s := range a.mcpList {
			if i != idx {
				next = append(next, s)
			}
		}
		a.saveMCPList(next, 0, false)
		a.notice("Removed MCP server " + name)
		a.openMCP()
	})
}

func (a *app) probeMCPView(srv MCPServer) {
	if a.c == nil || a.root == nil {
		return
	}
	res, err := a.c.ProbeMCP(a.root, srv)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	th := a.theme
	var out []string
	if !res.OK {
		out = append(out, bold+th.Red+"Probe failed"+reset, "", th.Text+res.Error+reset)
	} else {
		out = append(out, bold+th.Ok+"Connected"+reset)
		if res.Server.Name != "" {
			out = append(out, fmt.Sprintf("  %sServer:%s %s %s  (%s)", th.Subtle, reset, res.Server.Name, res.Server.Version, res.Server.Protocol))
		}
		for _, n := range res.Notes {
			out = append(out, "  "+th.Warn+"Note: "+n+reset)
		}
		out = append(out, "", bold+th.Accent+fmt.Sprintf("Exposed tools (%d)", len(res.Tools))+reset)
		inner := clamp(a.width-14, 36, 92)
		for _, t := range res.Tools {
			out = append(out, "  "+bold+th.Text+t.Name+reset)
			if t.Description != "" {
				for _, wl := range wrap(t.Description, inner-4) {
					out = append(out, "    "+th.Subtle+wl+reset)
				}
			}
		}
	}
	a.mu.Lock()
	a.viewModal = &viewer{Title: "MCP probe · " + srv.Name, Subtitle: nonEmpty(srv.Transport, "stdio"), Lines: out, Footer: "↑↓ scroll · Esc close"}
	a.viewKind = "probe-mcp"
	a.mu.Unlock()
	a.ping()
}

// --- Key-Value Sub-editor for MCP Env / Headers ---

func (a *app) openMCPKV(kind string) {
	a.mu.Lock()
	a.mcpKVKind = kind
	a.pick = true
	a.pickKind = "mcp-kv"
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) mcpKVMap(srv *MCPServer) map[string]string {
	if a.mcpKVKind == "headers" {
		return srv.Headers
	}
	return srv.Env
}

func (a *app) mcpKVKeys(srv *MCPServer) []string {
	m := a.mcpKVMap(srv)
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

func (a *app) mcpKVItems() []command {
	srv := a.editingMCP()
	if srv == nil {
		return nil
	}
	addLabel := "+ Add environment variable"
	if a.mcpKVKind == "headers" {
		addLabel = "+ Add HTTP header"
	}
	out := []command{{Name: addLabel, Badge: "KEY=VALUE"}}
	m := a.mcpKVMap(srv)
	for _, k := range a.mcpKVKeys(srv) {
		val := m[k]
		if isSensitiveKey(k) && val != "" {
			val = "••••••"
		}
		out = append(out, command{Name: k, Badge: clip(val, 30)})
	}
	return out
}

func (a *app) mcpKVSelect(idx int) {
	srv := a.editingMCP()
	if srv == nil {
		return
	}
	title := "Environment variable"
	promptMsg := "Enter KEY=VALUE (e.g. API_URL=http://127.0.0.1:8080)."
	if a.mcpKVKind == "headers" {
		title = "HTTP header"
		promptMsg = "Enter Name=Value (e.g. Authorization=Bearer ...)."
	}
	initial := ""
	if idx > 0 {
		keys := a.mcpKVKeys(srv)
		if idx-1 < len(keys) {
			k := keys[idx-1]
			val := a.mcpKVMap(srv)[k]
			if isSensitiveKey(k) {
				initial = k + "="
			} else {
				initial = k + "=" + val
			}
		}
	}
	a.pick = false
	a.openPrompt(title, promptMsg, initial, func(v string) {
		sep := strings.IndexAny(v, "=:")
		if sep <= 0 {
			a.noticeErr("Use KEY=VALUE format")
			a.openMCPKV(a.mcpKVKind)
			return
		}
		k := strings.TrimSpace(v[:sep])
		val := strings.TrimSpace(v[sep+1:])
		if k == "" {
			a.openMCPKV(a.mcpKVKind)
			return
		}
		next := append([]MCPServer(nil), a.mcpList...)
		target := &next[a.editMCPIdx]
		if a.mcpKVKind == "headers" {
			cp := map[string]string{}
			for ek, ev := range target.Headers {
				cp[ek] = ev
			}
			cp[k] = val
			target.Headers = cp
		} else {
			cp := map[string]string{}
			for ek, ev := range target.Env {
				cp[ek] = ev
			}
			cp[k] = val
			target.Env = cp
		}
		a.saveMCPList(next, 0, false)
		a.openMCPKV(a.mcpKVKind)
	})
}

func (a *app) mcpKVDelete(idx int) {
	srv := a.editingMCP()
	if srv == nil || idx <= 0 {
		return
	}
	keys := a.mcpKVKeys(srv)
	if idx-1 >= len(keys) {
		return
	}
	delKey := keys[idx-1]
	next := append([]MCPServer(nil), a.mcpList...)
	target := &next[a.editMCPIdx]
	if a.mcpKVKind == "headers" {
		cp := map[string]string{}
		for ek, ev := range target.Headers {
			if ek != delKey {
				cp[ek] = ev
			}
		}
		target.Headers = cp
	} else {
		cp := map[string]string{}
		for ek, ev := range target.Env {
			if ek != delKey {
				cp[ek] = ev
			}
		}
		target.Env = cp
	}
	a.saveMCPList(next, 0, false)
	a.openMCPKV(a.mcpKVKind)
}
