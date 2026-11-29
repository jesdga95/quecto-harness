Plan: {{.Title}}
Goal: {{.Goal}}
Code:
{{range .Code}}- {{.}}
{{end}}Tests:
{{range .Tests}}- {{.}}
{{end}}Validation:
{{range .Validation}}- {{.}}
{{end}}Migration: {{.Migration}}
Risks:
{{range .Risks}}- {{.}}
{{end}}Steps:
{{range .Steps}}- {{.}}
{{end}}{{if .Execution}}Execution:
{{range .Execution}}- {{.}}
{{end}}{{end}}{{if .Open}}Open:
{{range .Open}}- {{.}}
{{end}}{{end}}{{if .Preview}}
Preview:
{{.Preview}}
{{end}}
