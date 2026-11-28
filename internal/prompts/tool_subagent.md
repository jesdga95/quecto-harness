Delegate a task to an agent and wait for its result.

agent: the agent to run.
title: a short name for the task in a few words, in sentence case, at most 60 characters. The run is listed and shown under it.
task: the full brief, since it sees none of this conversation; state what to do, where to look, and what to answer with.
slot: the number of an agent in the approved plan's execution section. The run then writes only that agent's files and is told its goal. Leave it out when the task is not part of the plan.
wait: false to start it and carry on without its result, which then arrives as a message; send_message reaches it before then. wait is the JSON literal true or false, lowercase and unquoted.

Calls to subagent in one reply run at the same time, so start independent tasks together, up to the number of runs named for an agent.
Use when the work is separable or better suited to another agent.
