---
description: Plan mode - turn Dusk to-do items into a build plan, asking questions first. Changes no code.
---
Plan mode, as CLAUDE.md describes it. Items: $ARGUMENTS (if empty, ask which ones, or use the list the user pasted).

1. Refresh the graph if it is stale, then use graphify to find each item's code; read it.
2. Ask the important questions in one batch (AskUserQuestion), and wait.
3. Write `.claude/plan.md`: one `- [ ]` section per item, in build order, with files, change, version bump, and check (marking any test that needs approval).
4. Reply with one line per item and the questions still open. Change no code.
