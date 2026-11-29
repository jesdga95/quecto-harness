Delegate a task to an agent and wait for its result.

agent: required. The name of the agent to run, one of those listed in the system prompt, spelled as it is there.
title: required. A short name for the task in a few words, in sentence case, at most 60 characters. The run is listed and shown under it.
task: required. The full brief, since it sees none of this conversation; state what to do, where to look, and what to answer with.

Calls to subagent in one reply run one after another.
Use when the work is separable or better suited to another agent.
