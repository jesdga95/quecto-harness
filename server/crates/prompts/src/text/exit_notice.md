Background process {{.ID}} ({{.Command}}) {{if .Stopped}}was stopped{{else}}exited with code {{.Code}}{{end}}.{{if .Lines}}
Last lines of its output{{if .Cut}}, earlier ones left out to fit{{end}}:{{range .Lines}}
{{.}}{{end}}{{end}}
