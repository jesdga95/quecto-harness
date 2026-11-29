The plan "{{.Title}}" is approved and plan mode is over. Carry it out.
Your todo list holds its steps: mark each one in_progress, then completed, with todo_write.
Follow the steps in order, and say where the work leaves the plan.
{{if .Execution}}Agent 0 is you: do its work yourself. Start the other agents of the execution section together, in one reply, with subagent, writing each one's brief from its entry. Then do agent 0's work, and check the others' once their results are in.
{{end}}
{{.Plan}}
