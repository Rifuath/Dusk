# Working on Dusk with Claude

The user writes their requests as a Markdown list grouped by app (Notification, Quick Setting, Notes app, …), each item a `- [ ]` under `### Bugs` or `### Features`. Work goes in two modes: `/plan` then `/build`.

## Finding code: graphify first
- `graphify-out/graph.json` is the map of the repo. Before grepping, ask it: the `def`, `callers`, `callees`, `outline` lookups for one symbol, `/graphify query "<question>"` for how a feature spans files.
- The graph goes stale with every commit. At the start of `/plan`, if `graphify-out/` is older than the last commits touching the code you need (`git log -1 --format=%cs -- <path>`), run `/graphify . --update` first (it re-reads only changed files).
- The graph gives places; read the actual lines before changing them.

## Plan mode (`/plan`)
- Take the open `- [ ]` items the user names (or all of them), and for each find the code with graphify, read it, and work out the cause (bug) or the smallest design (feature).
- Ask the important questions in one batch, before writing the plan: anything where two readings lead to different code, any UI wording or key choice, anything that changes existing behaviour. Don't ask what the code or the dusk_v2 skill already answers.
- Write the plan to `.claude/plan.md` (not committed): one section per item, in build order, each with the files to touch, the change, which version it bumps (Dusk, Notes, Music or Remote), and how it will be checked.
- Look at screenshots the user links (read the image files).
- Flag items that need hardware or a running session to verify, and items that conflict or depend on each other.
- Change no code in plan mode.

## Build mode (`/build`)
- Follow `.claude/plan.md` from the top, one item at a time: change, `cargo build` (the crate touched), check, commit, tick the item in the plan, next.
- One commit per bug or feature, never several items in one. The commit carries the version bump of the app it touches, and its subject is the version plus what was fixed or added, e.g. "Notes 1.8.1: mind map opens fully unfolded" (see Versions below).
- Ask when the plan turns out wrong or the code isn't what the plan assumed; don't improvise a different design silently.
- UI work follows the dusk_v2 skill.
- Stop after the last item and report: what was committed (subjects), what was skipped and why. Push only when asked.

## Tests need approval
Before running anything beyond `cargo build`/`cargo check` (`cargo test`, launching a popup, restarting the bar, anything touching the live session, network or hardware), say which test, what it runs and what it touches, and wait for a yes.

## Versions
Dusk, Notes, Music and Remote each have their own version; bump only the one whose code changed.
- Dusk: `Cargo.toml:6`, `README.md:6` (`**Version X.Y.Z**`), new row in `CHANGELOG.md` right after line 6. Commit "vX.Y.Z: …".
- Notes: `apps/notes/Cargo.toml:5`, row in `apps/notes/CHANGELOG.md` after line 6. Commit "Notes X.Y.Z: …".
- Music: `apps/music/Cargo.toml:5`, row in `apps/music/CHANGELOG.md` after line 6. Commit "Music X.Y.Z: …".
- Remote: `apps/remote/Cargo.toml:5`, row in `apps/remote/CHANGELOG.md` after line 6. Commit "Remote X.Y.Z: …".
Bug fix = patch, feature = minor. If these lines move, fix them here.

## Commits
No Claude attribution lines in commit messages.
