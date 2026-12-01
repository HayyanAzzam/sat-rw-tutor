# SAT Reading & Writing Tutor

A repeating practice loop for the digital SAT Reading & Writing section:
**10 questions → grade → study material + flashcards for misses → next round targets weak types → repeat.**
There are also targeted **practice drills** on chosen question types.

All state lives in files. The chat is only for short commands and short replies.

## How it works

The **sat-quiz app** (`sat-quiz/`) is the engine. It writes rounds, drills and grades, using **isolated Claude sessions**. Each call is a fresh `claude -p` with no tools, no history, no CLAUDE.md and no memory. It gets a fixed professional prompt from `sat-quiz/prompts/` plus all the saved context it needs, and it must answer in schema-checked JSON. The app itself does everything that can be computed: planning the type mix, difficulty steps, format validation, ordering, scoring, `progress.json` updates, and writing all files.

Quality gates on every new set:
1. **Format check** (app): official stems, 25–150 words, A–D choices, no letter correct more than 4 times, unused topics, no label leaks. Failures go back to the writer, at most twice.
2. **Blind solve** (separate session, no key): any disagreement, or a second defensible answer, gets repaired and re-checked (at most two repair cycles). Questions still disputed are marked ⚠ in the app.
3. **Precision audit** (separate session): every explanation is checked for overgeneralized rules. Grading runs the same audit on the notes, traps, examples and flashcards before they're saved.

The canonical writing rules are `sat-quiz/prompts/system.md`: real-SAT calibration, official stems, and teaching standards. Edit that file to change how content is written, then rebuild with `cargo build --release` in `sat-quiz/`.

## Files

```
state/progress.json            # single source of truth (schema below); written by the app
rounds/round-NN/               # main rounds
practice/drill-NN/             # targeted drills (same files; "title" in questions.json)
  questions.md                 # readable copy (no answers)
  questions.json               # what the app shows (no answers, types or topics)
  key.json                     # answers, type, difficulty, topic, explanation (user must not open)
  verify.json                  # independent-check status per question
  draft.json                   # autosave of an unfinished attempt
  answers.json / answers.txt   # submitted answers ("grade: 1A 2C ..." line in .txt)
  results.md                   # graded result, misses link to notes with [[type]]
study/notes/<type>.md          # per type: "How to approach" + dated trap entries
study/flashcards.md            # cards under "## <type_id>", as "Q: …" / "A: …" lines
study/flashcards.tsv           # same cards, Anki-importable (front<TAB>back)
```

## Question types (exact ids)

`words_in_context`, `text_structure_purpose`, `cross_text`, `central_idea`, `evidence_textual` (includes "which quotation illustrates"), `evidence_quantitative`, `inference`, `boundaries` (punctuation between/within clauses), `form_structure_sense` (agreement, tense, pronouns, possessives), `transitions`, `rhetorical_synthesis`

## progress.json schema

```json
{
  "round": 0,
  "difficulty": "medium",
  "types": {
    "<type_id>": { "attempts": 0, "correct": 0, "recent": [], "status": "unseen" }
  }
}
```
- `recent`: last 5 results for that type, `1` = correct, `0` = wrong, newest last.
- `status`: `weak` if any of the last 2 results is wrong OR accuracy in `recent` < 80%; `mastered` once the last 4 are all correct; otherwise `ok`. `unseen` if no attempts.
- `round` = last graded main round. Drills update the type stats but not `round` or `difficulty`.
- New round: 6 weak slots (weakest first, at most 4 per type), 2 ok/unseen, 2 mastered (spaced review). If no type is weak, a full mixed set. Difficulty steps up after 8+/10 and down after 5 or less (easy, medium, hard).

## Chat commands

These run the same verified pipeline as the app's buttons. Run the command from this folder (on Windows the binary is `sat-quiz\target\release\sat-quiz.exe`). It takes a few minutes: progress prints to stderr, and a summary prints to stdout. Reply with the summary only, and never print questions, keys, notes or flashcards in chat.

- **"new round"** → `sat-quiz/target/release/sat-quiz --job new-round .`
  Only if every existing round is graded. Otherwise say which round to finish or grade first.
- **"practice <type>[, <type>…]"** → `sat-quiz/target/release/sat-quiz --job practice <type,type> .`
  Use the exact type ids. Bare "practice" means all current `weak` types.
- **"grade"** → `sat-quiz/target/release/sat-quiz --job grade round-NN .` (or `drill-NN`)
  Use the latest set that has `answers.json` but no `results.md`. If the user types `grade: 1A 2C …` instead, first write that set's `answers.json` in the app's format (`{"round":N,"answers":{"1":"A",…},"elapsed_secs":0,"submitted_at":"<RFC3339>","score":<computed from key.json>,"total":10}`, with `"-"` for blanks), then run the grade job.
- **"status"** → read `progress.json` and reply with a compact table (type | accuracy | status) and one line with a rough R&W estimate, clearly labeled as rough.
- **"flashcards"** → read `study/flashcards.md` and quiz 10 cards one at a time, weighted toward weak types. Judge each answer in one line, and give a one-line summary at the end. Do not modify any state.

## Editing study material by hand

If the user disputes an explanation, note or flashcard, check it against the teaching standards in `sat-quiz/prompts/system.md`. The most important one: rules must be precisely true, not shortcuts that fit one question. Correct every copy, meaning `study/notes/<type>.md`, both flashcard files, and the set's `key.json` explanation if needed. Then tell the user what changed.
