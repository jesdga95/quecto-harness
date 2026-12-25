{{if .Approved}}approved{{else}}not approved: {{if .Changes}}{{.Changes}}{{else}}the user wants changes and did not say which: ask with ask_user_question{{end}}{{end}}
