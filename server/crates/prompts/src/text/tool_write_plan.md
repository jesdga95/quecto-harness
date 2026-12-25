Write sections of the plan draft. Each section sent replaces that section; the rest stay as they are.
The draft shows beside the conversation as it grows. It is not submitted.

title: the change, in a few words.
goal: what the change is for, the approach taken and the one not taken.
code: each file to change, with the functions or sections in it and what changes there.
tests: each unit test to add or change, and what it asserts.
validation: the commands to run, and what to check by hand or against a running instance.
migration: stored data, config or API shapes that change and how. Write None when nothing does.
risks: what could break: callers, behaviour a user sees, performance.
steps: the work in order, one line each, naming its files. They become the todo list.
execution: who does what. One entry for each agent, with its number (0 is you), a label of two to four words and what it does, naming the files it writes. No file is given to two agents. Agent 0 may only check the others' work.
open: what is still undecided. Leave it empty when nothing is.
preview: optional. One self-contained HTML page, with inline CSS and no scripts or external requests, showing how the change will look on screen. It is drawn in a 16:9 frame about 460 px wide and 260 px tall, so lay it out for that size, show only the part that changes, and leave nothing to scroll. Write it for a change a person sees, and leave it out otherwise.
