Delegate a task to an agent.

agent: required. The name of the agent to run, one of those listed in the system prompt, spelled as it is there.
title: required. A short name for the task in a few words, in sentence case, at most 60 characters. The run is listed and shown under it.
task: required. The full brief, since it sees none of this conversation; state what to do, where to look, and what to answer with.
wait: true waits for the result. false starts the agent and carries on. Do not wait for it or poll it: you are told when it finishes, and the result arrives as a message. send_message reaches it before then. Left out, the harness's setting decides. wait is the JSON literal true or false, lowercase and unquoted.

Calls to subagent in one reply run at the same time, so start independent tasks together, up to the number of runs named for an agent.
Use when the work is separable or better suited to another agent.
