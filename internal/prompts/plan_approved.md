The plan "{{.Title}}" is approved and plan mode is over. Carry it out.
Your todo list holds its steps: mark each one in_progress, then completed, with todo_write.
Follow the steps in order, and say where the work leaves the plan.
{{if .Execution}}Agent 0 is you: write its files yourself. Start the other agents of the execution section together, in one reply, with subagent, giving each its number as slot, and wait for them.
{{end}}
{{.Plan}}
