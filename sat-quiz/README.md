# sat-quiz (app internals)

For installing and running on Linux or Windows, see the [main README](../README.md). This page covers how the app is built.

## Source layout

| File | Responsibility |
|---|---|
| `src/main.rs` | UI (picker, quiz, results, status, flashcards, job panel), and the `--job` headless CLI |
| `src/data.rs` | file formats, scanning rounds and drills, atomic writes, time formatting |
| `src/study.rs` | progress model, flashcard parsing and picking, Obsidian links |
| `src/engine.rs` | deterministic rules: round and drill planning, difficulty steps, format validation, progress updates, rendering and persisting every file |
| `src/claude.rs` | isolated Claude sessions (`claude -p`, no tools, JSON schema) and the background job |
| `src/pipeline.rs` | new-set and grade pipelines (write, blind solve, repair, audit; tutor, audit) |
| `src/platform.rs` | Linux, Windows and macOS differences (CLI discovery, console windows, fonts, opening URIs, paths) |
| `prompts/*.md` | the fixed prompts, compiled in with `include_str!` |

## How Claude is used: isolated sessions and independent checks

Every Claude call is a **fresh `claude -p` process**, started in an empty temp folder (no `CLAUDE.md`, memory or project files), with `--tools ""`, `--no-session-persistence` and a `--json-schema` that its answer must satisfy. The system prompt is a fixed file from `prompts/` (compiled into the binary), and the task message contains all the saved context the step needs. No session is reused, so nothing drifts or decays between steps.

**New set:** the app plans the slots (type mix, difficulty) → *writer* session → app format check (official stems, word counts, A–D, letter balance, unused topics; at most 2 fix rounds) → *blind solver* session (sees no key) → questions it disputes go to a *repair* session and are re-solved (at most 2 cycles; any still disputed are marked ⚠) → *auditor* session checks every explanation for imprecise rules → the app writes `questions.md/.json`, `key.json`, `verify.json`.

**Grade:** the app scores the set and computes the `progress.json` update → *tutor* session writes the why, rule, trap, example and flashcards for each miss, given your existing notes and cards → app checks (complete, no duplicate cards) → *auditor* session checks every statement for precision → the app appends notes and flashcards, then writes `progress.json` and `results.md`.

| Prompt | Used by |
|---|---|
| `prompts/system.md` | writer, repair, tutor, auditor: role, real-SAT calibration, official stems, teaching standards |
| `prompts/solver_system.md` | blind solver |
| `prompts/write_set.md`, `repair.md`, `grade.md`, `audit.md` | task templates filled with your saved data |

Settings (environment variables): `SAT_QUIZ_CLAUDE` (path to `claude`), `SAT_QUIZ_EFFORT` (default `high`), `SAT_QUIZ_MODEL` (default: your Claude Code default).

**Headless:** `sat-quiz --job new-round|practice <type,type>|grade <round-NN|drill-NN> [BASE]` runs the same pipeline without the GUI. This is what Claude Code chat commands use.

## Files read and written

| File | Who writes it | When the app reads it |
|---|---|---|
| `questions.json`, `questions.md`, `key.json`, `verify.json` | app (content from Claude) | always / after submit |
| `draft.json`, `answers.json`, `answers.txt` | app | resume / review |
| `results.md`, `state/progress.json`, `study/notes/*.md`, `study/flashcards.*` | app (content from Claude, audited) | status, study links |
