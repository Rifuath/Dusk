---
description: Build mode - carry out .claude/plan.md one item at a time, one commit each.
---
Build mode, as CLAUDE.md describes it. Scope: $ARGUMENTS (if empty, every unticked item in `.claude/plan.md`).

For each item, in order: change the code, `cargo build` the crate, ask before any test beyond that, bump that app's version, commit (one item per commit), tick it in `.claude/plan.md`. Ask if the plan doesn't fit the code. At the end list the commits and anything skipped. Don't push unless asked.
