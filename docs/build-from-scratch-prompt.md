# Prompt: build sat-quiz from scratch (Windows)

> **You probably don't need this.** The easy way is to clone the repository and build it (see the main README). This prompt is for rebuilding the whole app from nothing with Claude Code, for example to customize it heavily.
>
> Open Claude Code on the Windows machine in an empty folder where the practice data should live (for example `%USERPROFILE%\sat_prep\wr`, ideally inside your Obsidian vault), and paste everything below the line. No other files are needed: every prompt, format and rule is included.

---

You are building **sat-quiz**, a native Windows desktop app in Rust that runs a personal tutoring loop for the Reading and Writing section of the digital SAT, together with the practice folder it works in. Build everything in the **current working directory** (the "practice folder"). The specification below is complete and exact. Where it gives literal text (prompts, file formats, stems), copy it verbatim. Where it leaves a detail open, choose the simplest robust option and say so in your final reply.

Work in this order: (1) read the whole specification and write a short build plan; (2) create the practice-folder seed files (§11); (3) build the app module by module, compiling as you go; (4) write the tests (§10) and make them pass; (5) run the end-to-end checks (§12). Don't stop at a skeleton: the result must be fully working.

## 1. What the system does

The student practices in sets of 10 SAT Reading & Writing questions:
**write a set → student takes it in the app → grade → study notes and flashcards for each miss → the next set targets weak question types → repeat.**
There are two kinds of sets: **rounds** (`rounds\round-NN\`, a mixed set that adapts to weak types and advances the round count) and **practice drills** (`practice\drill-NN\`, 10 questions on question types the student picks).

Claude writes the content. The **app** does everything that can be computed, and it writes every file. Each Claude call is a **fresh, isolated, single-turn session**: no tools, no history, no project files, a fixed system prompt, all needed context passed in the message, and a JSON Schema the answer must satisfy. That design prevents session drift. Keep it exactly.

## 2. Practice-folder layout

```
CLAUDE.md                        # instructions for Claude Code chat use (verbatim in §11)
state\progress.json              # single source of truth (seed in §11)
rounds\round-NN\                 # main rounds, NN = two digits
practice\drill-NN\               # drills
   questions.md                  # readable copy, no answers
   questions.json                # what the app shows: no answers, types or topics
   key.json                      # answers etc. (read by the app only after submit)
   verify.json                   # independent-check status per question
   draft.json                    # autosave of an unfinished attempt
   answers.json, answers.txt     # submitted answers
   results.md                    # graded result (its presence = "graded")
study\notes\<type>.md            # per type: intro + dated trap entries
study\flashcards.md              # cards under "## <type_id>" headings
study\flashcards.tsv             # same cards, Anki-importable (front<TAB>back)
sat-quiz\                        # the Cargo project
sat-quiz\prompts\*.md            # the six prompts (verbatim in §13), compiled in with include_str!
```

All files are UTF-8 and written with `\n` line endings. Read both `\n` and `\r\n`. Write every file atomically: write `<name>.tmp`, then rename it over the target. On Windows, retry the rename up to 5 times, 100 ms apart, because Obsidian may hold the file open. Then fail with a readable error.

## 3. Domain rules

**Question type ids** (exact, in this canonical order, which is also the real test's question order):
`words_in_context, text_structure_purpose, cross_text, central_idea, evidence_textual, evidence_quantitative, inference, boundaries, form_structure_sense, transitions, rhetorical_synthesis`.
Display name: replace `_` with a space and capitalize the first letter ("Words in context").

**Levels:** `easy`, `medium`, `hard`, in that order.

**progress.json:**
```json
{ "round": 5, "difficulty": "hard",
  "types": { "<type_id>": { "attempts": 0, "correct": 0, "recent": [], "status": "unseen" } } }
```
- `recent`: the last 5 results (1 = correct, 0 = wrong), newest last.
- `status`: `unseen` if attempts = 0. Otherwise `weak` if either of the last 2 results is 0 **or** the mean of `recent` is < 0.8. Otherwise `mastered` if `recent` has ≥ 4 entries and the last 4 are all 1. Otherwise `ok`.
- `round` = the number of the last graded main round. Drills never change `round` or `difficulty`.
- Missing fields default to 0, empty or "". Unknown types are kept. Serialize pretty-printed (key order can be alphabetical).

**Difficulty step (new round only):** take the latest graded main round's score s/t. If s·10 ≥ 8·t, go up one level (capped at hard). If s·10 ≤ 5·t, go down one level (floored at easy). Otherwise keep the current level. With no graded round, keep the level. Store the new level in `progress.difficulty` when the round is written.

**Round plan (10 slots, all at the round's difficulty):**
- weak = types with status `weak`; other = `ok` / `unseen`; mastered = `mastered`.
- "Weakest first" = sort ascending by (mean of `recent`, with empty counting as 1.0; then overall correct/attempts, with 0 attempts counting as 1.0).
- If there are no weak types: list all 11 types, rotate the list left by (round number mod 11), and take the first 10.
- Otherwise: weak sorted weakest first. Other sorted weakest first, then stable-sorted so unseen types (0 attempts) come first. Mastered rotated left by (round number mod its length). n_m = min(2, |mastered|), n_o = min(2, |other|), n_w = 10 − n_m − n_o. Fill n_w slots round-robin over the weak list, with at most 4 slots per type (skip a type at its cap; stop when all weak types are capped). Then take the first n_o of other and the first n_m of mastered. If there are still fewer than 10 slots, fill round-robin from other followed by mastered.
- Sort the slots by canonical type order and number them 1–10 in that order.

**Drill plan:** the chosen types, filtered to valid ids and sorted weakest first. Slot i (0–9) gets type `types[i mod len]`. Sort by canonical type order. Every slot is `hard`, except that the first occurrence of each type, in order, becomes `medium` until 3 slots are medium. If fewer than 3 types were picked, convert the earliest remaining hard slots to medium until there are 3. Finally sort by (type order, medium before hard) and renumber 1–10. Set difficulty label = "medium→hard" (in general: "lowest→highest", or a single level if all slots share it). Title = the display names, lowercase, sorted by type order, joined with " + ", first letter capitalized, plus " drill" (e.g. "Boundaries + transitions drill").

**Numbering:** next round = max(highest existing round number, progress.round) + 1. Next drill = highest existing drill number + 1. Never overwrite an existing set folder.

**New-round gate:** the "New round" action is allowed only when every existing main round has `results.md`. Otherwise show "Finish round NN first" (new or in progress) or "Grade round NN first" (submitted but ungraded). Drills never block anything.

## 4. File formats

`questions.json` (no answers, types or topics):
```json
{ "round": 6, "difficulty": "hard", "title": "Boundaries + transitions drill",
  "questions": [ { "n": 1, "passage": "<markdown>", "question": "<stem>",
                   "choices": { "A": "…", "B": "…", "C": "…", "D": "…" } } ] }
```
`round` is the set number (for drills too). `title` appears only for drills; omit it otherwise.

`key.json`:
```json
{ "round": 6, "difficulty": "hard",
  "answers": { "1": { "answer": "C", "type": "boundaries", "difficulty": "hard",
                      "topic": "…", "explanation": "…" } } }
```
`verify.json`: `{ "questions": { "1": "verified" | "repaired" | "unverified", … }, "notes": [ "<log line>", … ] }`

`draft.json`: `{ "answers": { "1": "C" }, "current": 3, "elapsed_secs": 95 }`

`answers.json`: `{ "round": 6, "answers": { "1": "C", "2": "-", … }, "elapsed_secs": 612, "submitted_at": "2026-12-01T10:00:00Z", "score": 7, "total": 10 }`. Every question number is present, and `"-"` means unanswered.

`answers.txt`: one line, `grade: 1C 2- 3A …` in question order, followed by a newline.

`questions.md`:
```
# Round 06            (drills: "# Drill 02 — <title>")

All passages are original practice texts. Take this set in sat-quiz.

---

### 1.

<passage>

<question>

A) …
B) …
C) …
D) …
```
Repeat from `---` for each question.

`results.md`:
```
# Drill 01 — Results

**Score: 8 / 10** · difficulty: medium→hard · time: 11:40 · graded 2026-12-01

## Misses

### Q5 · boundaries · [[boundaries]]
- Your answer: **B** (<choice text>) · Correct: **A** (<choice text>)
- Why: <why, on one line>

## Correct
- Q1 boundaries: A
```
An unanswered miss shows `Your answer: — (unanswered)`. Omit `## Misses` when there are none. Time is `mm:ss`, or `h:mm:ss` from one hour.

Notes entry, appended to `study\notes\<type>.md` with every field collapsed to one line:
```

## 2026-12-01 — Drill 01, Q5 (trap)
- **Rule:** …
- **Trap you fell for:** …
- **Mini-example:** <example> → **<example_answer>**
```
If the file is missing or empty, first write `# <type_id>\n\n## How to approach this type\n<intro>\n`.

`flashcards.md`: starts with `# Flashcards`. Cards sit under `## <type_id>` headings as two lines, `Q: <front>` then `A: <back>`, with a blank line between cards. Insert a new card at the end of its type's section, creating the section at the end of the file if it's missing. Parsing must tolerate bullets (`- Q:`), bold markers (`**Q:**` / `**A:**`), and answer text that continues on following lines until a blank line. The TSV gets `front\tback\n` per card.

## 5. The app (`sat-quiz\`)

**Stack:** Rust (stable, edition 2024 or 2021), `eframe`/`egui` 0.37 or later, `egui_commonmark` (pulldown_cmark feature, for passages and tables), `serde`, `serde_json`, and on Windows only `windows-sys` (for `AttachConsole`; optionally `ShellExecuteW`). Nothing else. egui ≥ 0.37 API: `eframe::App` implements `fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame)`. Panels are `egui::Panel::top/bottom(id).show(ui, …)` and `egui::CentralPanel::default().show(ui, …)`. Use `egui::Frame::new().fill().stroke().corner_radius().inner_margin()`, `ctx.copy_text(..)` and `egui::Modal`. If an API call doesn't compile, read the crate source under `%USERPROFILE%\.cargo\registry\src`.

**Modules:** `data.rs` (formats, scanning, loading, atomic writes, time formatting), `study.rs` (progress model, flashcard parsing and picking, Obsidian links), `engine.rs` (§3 rules, validation, rendering, persistence; pure and testable), `claude.rs` (isolated session runner and background job), `pipeline.rs` (§6, §7), `main.rs` (UI and CLI).

**Base folder:** the first CLI argument. Otherwise the current directory if it contains `rounds\`. Otherwise walk up from the executable's path to the first ancestor that contains both `rounds\` and `CLAUDE.md`. Strip any `\\?\` prefix from canonicalized paths before showing them or building URIs. A missing `rounds\` is a readable error, not a crash.

**Look:** dark theme, about 16.5 px body text, cards with a maximum width of 760 px centered horizontally, 14 px card corner radius, 12 px choice corner radius. Fonts: Segoe UI (`C:\Windows\Fonts\segoeui.ttf` + `segoeuib.ttf` as a named "bold" family), falling back to Arial, then egui's default. Palette: background #0f1116, bars #151820, card #1a1e27 with a #2a2f3b border, choice #212631 (hover #292f3d), text #e6e8ee, muted #959eae, accent #5b8cff (background #1d2a4a), green #3fb96a (background #152e21), red #f06062 (background #381b1e), amber #e3b341 (background #362c14). Status chips use pill shapes. It must feel like a polished quiz widget, not a debug UI.

**Error handling:** any missing or malformed JSON shows a dismissible red banner (or an inline row error in the picker). The app never panics on bad data.

**Screens:**
1. **Picker.** The top bar has "SAT Quiz · Reading & Writing" and Status, Flashcards and ↻ buttons. Below it come two sections.
   - **Rounds** has a "✦ New round" primary button, disabled with the gate message as a hover tooltip and as a label next to it.
   - **Practice drills** has a "🎯 Practice" button (newest drill first). It opens a modal with a checkbox per type plus a status chip, "Weak types" and "Clear" quick buttons, Cancel, and "Write drill (n types)". Weak types are pre-ticked.
   - Each set row shows its label ("Round 06" / "Drill 02"), a difficulty chip, a status chip (`new` / `in progress` if `draft.json` exists / `done 8/10` if `answers.json` exists), `graded` / `not graded` for done sets, a verification chip ("✔ checked" when nothing is unverified, otherwise "⚠ N disputed"), the drill title, and a Start / Resume / Review button.
2. **Quiz.**
   - The top bar shows the label · difficulty, "Question i of N", an elapsed mm:ss timer, a "Rounds" button (saves and goes back), and 10 clickable dots: filled when answered, ringed for the current question.
   - The card shows "QUESTION n", the passage rendered as Markdown (tables must render; render `<u>…</u>` as bold, since CommonMark has no underline), a separator, the stem in bold, and four full-width choice rows. Each row has a circular letter badge and wrapped text, and the selected row is highlighted in accent. Clicking another choice changes the answer.
   - The bottom bar has Previous, "k/N answered", and Next (which becomes Submit on the last question). Submitting with blanks opens a modal: "Unanswered: 3, 7" with "Keep answering" (jumps to the first blank) and "Submit anyway".
   - Keys: A–D or 1–4 answer, ←/→ move, Enter goes to the next question (or submits on the last); Escape closes the modal. Keys are ignored while the modal is open.
   - Autosave `draft.json` on every change and every 10 seconds. Resume restores the answers, position and timer.
   - **Never read `key.json` before submit.**
3. **Submit.** Write `answers.json` + `answers.txt`, delete `draft.json`, read `key.json`, show Results, and **automatically start the grade job**.
4. **Results.**
   - A summary card: a big "7 / 10" (green at ≥ 80%, amber at ≥ 60%, red below) and "· 70%", chips for Correct, Incorrect and time, and the grade line with a Copy button ("Copied ✔" for 2 seconds).
   - A grading card with one of three states:
     - Graded: "✔ Graded", with `Results ↗` and one `📖 <Type> ↗` per missed type (disabled if no notes file exists) to open in Obsidian, plus a Flashcards button.
     - Grading: a spinner with "Grading this round…".
     - Not graded: a "Grade" primary button.
   - The review lists every question: the type chip, "⚠ disputed" if verify.json says unverified, and a Correct / Incorrect / Unanswered chip. It shows the passage, the stem, and all four choices, with the correct one green ("Correct answer"), the student's wrong one red ("Your answer"), or "Your answer · Correct answer" when they match, followed by the explanation box. An All / Incorrect only toggle filters the list, and there's a "Back to rounds" button.
5. **Status.** From progress.json: "After round NN" plus a difficulty chip, a rough estimate line, and a grid of Type | correct/attempts · % | recent shown as green and red dots | status chip | "Notes ↗" if the notes file exists. Rough estimate: p = Σcorrect / Σattempts, mid = 200 + 600p, range (mid−40, mid+40), rounded to tens and clamped to 200–800, labeled "rough estimate".
6. **Flashcards.** Pick 10 distinct cards by weighted random sampling without replacement (weight 3 for cards of weak types, 1 otherwise; a time-seeded xorshift is fine). Show the front; Space or Enter reveals the back; then "✔ Got it" (1 or Y) or "✖ Missed" (2 or N). At the end show "k / N recalled", "Another set", and "Open in Obsidian". Fall back to the TSV when the Markdown file has no cards. This screen never writes anything.
7. **Job panel** (a bottom panel on every screen while a job exists):
   - Running: a spinner, a label ("Writing a new round…", "Writing a practice drill…", "Grading drill 02…"), elapsed time, the last 3 progress lines, and Cancel.
   - Done: "✔ Round 06 ready" with a "Start round 06" button (opens the newest new set of that kind), or "✔ Drill 01 graded" with `Results ↗`. Below that, the job's Markdown summary in a scroll area (maximum height 170) and Dismiss.
   - Failed: "✖ Failed", the error, Retry, and Dismiss.
   - Only one job runs at a time. When a job finishes, refresh the current screen.

**Obsidian:** open `obsidian://open?path=<percent-encoded absolute path>`. Encode every byte except `A–Z a–z 0–9 - _ . ~` (so `C:\x y.md` → `C%3A%5Cx%20y.md`). Launch it with `cmd /C start "" "<uri>"` using `CREATE_NO_WINDOW`, or with `ShellExecuteW`. If the file doesn't exist yet, show an error.

## 6. Claude session runner (`claude.rs`)

Locate the CLI in this order: `SAT_QUIZ_CLAUDE`, then `claude.exe` on PATH, then `%USERPROFILE%\.local\bin\claude.exe`, then `%LOCALAPPDATA%\Programs\claude\claude.exe`. If only an npm `claude.cmd` exists (`%APPDATA%\npm`), run `node` with the `cli.js` it wraps (`%APPDATA%\npm\node_modules\@anthropic-ai\claude-code\cli.js`) instead of the `.cmd`. Rust refuses unsafe arguments to batch files, and our arguments contain JSON. If nothing is found, show the error "Claude Code CLI not found. Install it, or set SAT_QUIZ_CLAUDE."

Each session runs:
```
<claude> -p --output-format stream-json --verbose --tools "" \
  --system-prompt-file <temp file containing the system prompt> \
  --json-schema <schema JSON> --effort <SAT_QUIZ_EFFORT or "high"> \
  --no-session-persistence --strict-mcp-config --disable-slash-commands \
  [--model <SAT_QUIZ_MODEL>]
```
- The working directory is `%TEMP%\sat-quiz-session` (created empty). Use `CREATE_NO_WINDOW`.
- Write the task prompt to **stdin** from a separate thread, then close stdin. Read stdout line by line as JSON and ignore every line except the one with `"type":"result"`.
  - If `is_error` is true, the session failed with the `result` text.
  - Otherwise, if `structured_output` is an object, that is the answer.
  - Otherwise parse `result` as JSON.
  - If there is no result line, the error is the last 4 lines of stderr.
- Make sure `--tools ""` really passes an empty argument. Keep the whole command line under 32K characters; that's why the system prompt goes in a file.
- **Background job:** the pipeline runs on a worker thread. It sends progress lines and a final `Result<String summary, String error>` over a channel and calls `ctx.request_repaint()`. Cancel sets an atomic flag and kills the current child. The pipeline checks the flag between steps and before saving, and on cancel returns "Cancelled. Nothing was written."

## 7. Pipelines (`pipeline.rs`)

Prompt templates use `{{NAME}}` placeholders; replace them all. Schemas below are written as JSON Schema with `additionalProperties: false` and every property required.

**Question object schema `Q`:** `slot` integer; `type` string enum of the 11 ids; `difficulty` enum of the 3 levels; `topic`, `passage`, `question` strings; `choices` an object with string properties A, B, C, D; `answer` enum A–D; `explanation` string.

### 7.1 New set (round or drill)
1. **Plan** (§3). For a round, compute the difficulty step and update `progress.difficulty`, held in memory until saving.
2. **Context:**
   - PROGRESS: one line per type in canonical order, `- <type>: <correct>/<attempts> correct, recent [1, 0, …], <status or unseen>`.
   - NOTES: for each distinct type in the plan, `### <type>\n\n<notes excerpt>` or `(no notes yet)`. Budget 24,000 characters split evenly across the types. An excerpt longer than its share keeps the first third (cut at a newline), then `[… older entries omitted …]`, then the most recent text that fits.
   - TOPICS: every `topic` from every existing `key.json`, as `- …` lines, or `(none)`.
   - PLAN: a Markdown table, `| slot | type | difficulty |`.
   - LETTER_CAP = ceil(N/4) + 1, which is 4 for 10 questions.
   - TITLE_SUFFIX = ` (<title>)` for drills, empty otherwise.
   - FEEDBACK is empty on the first attempt.
3. **Writer session:** system = `system.md`, prompt = `write_set.md` filled in, schema `{ questions: [Q] }`.
4. **Format check** (the app). If it finds errors, call the writer again with FEEDBACK = "## Fix these problems in your previous draft\n\nThe app's format checker rejected it. Return the full corrected set, changing only what the problems require.\n\n- <error>…\n\nPrevious draft:\n\n```json\n<previous set>\n```". Allow at most 2 fixes; if it still fails, the job fails. The checks:
   - The number of questions equals the plan length. Every slot exists, appears once, and has exactly the slot's type and difficulty.
   - Choice keys are exactly A, B, C, D, and the choices are non-empty and distinct (whitespace-normalized, case-insensitive). The answer is in A–D.
   - No letter is correct more than LETTER_CAP times.
   - The stem contains (case-insensitive, whitespace-normalized) one of these phrases:
     - words_in_context: "most logical and precise word or phrase"
     - text_structure_purpose: "function of the underlined" / "overall structure of the text" / "main purpose of the text"
     - cross_text: "based on the texts"
     - central_idea: "main idea of the text"
     - evidence_textual: "most directly support" / "most directly weaken" / "most effectively illustrates"
     - evidence_quantitative: "data from the"
     - inference: "most logically completes the text"
     - boundaries and form_structure_sense: "conforms to the conventions of standard english"
     - transitions: "most logical transition"
     - rhetorical_synthesis: "relevant information from the notes"
   - Passage word count: count whitespace tokens that contain an alphanumeric character, skipping lines that start with `|` or `#`. It must be 25 to 150 (cross_text 220, rhetorical_synthesis 170).
   - words_in_context, inference, boundaries, form_structure_sense and transitions need `______` in the passage. cross_text needs "Text 1" and "Text 2". evidence_quantitative needs a table separator line (`|-`, `|---` or `| ---`). rhetorical_synthesis needs at least 4 lines that start with `- `. A text_structure_purpose stem that mentions "underlined" needs `<u>` in the passage.
   - The passage and stem contain no type id.
   - The topic is non-empty, not already used (normalized equality), and unique within the set.
   - The explanation is at least 40 characters.
5. **Blind check and repair loop** (at most 3 checks and 2 repairs):
   - **Solver session:** system = `solver_system.md`. The prompt is "# Task: review K questions\n\nSolve each question below without an answer key and report any defect. Return one review per question, using its question number as `n`.\n\n", followed by each question rendered as `### Question <slot>\n\n<passage>\n\n**<stem>**\n\nA) …\nB) …\nC) …\nD) …\n`, separated by `\n---\n\n`. Schema: `{ reviews: [{ n: integer, answer: enum A–D, also_defensible: [enum A–D], reasoning: string }] }`.
   - A question **passes** if the reviewer's answer equals the key and every `also_defensible` letter equals the key. Mark a passing question `verified`, or `repaired` if it was repaired earlier. A missing review counts as flagged.
   - If any are flagged and this is the third check, mark them `unverified`, log them, and stop. Otherwise run a **repair session**: system = `system.md`, prompt = `repair.md` with ITEMS = for each flagged question "### Slot <s>\n\nQuestion as written (JSON, including the key):\n\n```json\n<Q json>\n```\n\nReviewer's answer: <X>. Also defensible: <letters or none>. Reviewer's reasoning: <text>", separated by blank lines, and TOPICS as above. Schema: `{ repairs: [{ slot: integer, verdict: enum keep|rewrite, analysis: string, question: Q }] }`.
   - Replace each flagged question with the returned one, forcing its slot, type and difficulty back to the original values, and log "Slot s: reviewer chose X → verdict (analysis)". Re-run the format check; an error fails the job. Only the repaired slots are checked next time.
6. **Explanation audit:** system = `system.md`, prompt = `audit.md` with ITEMS = for each question "### id: q<slot>\n\n<rendered question>\nKey: <letter>\n\nExplanation to audit:\n<explanation>", separated by "\n\n---\n\n". Schema: `{ findings: [{ id: string, ok: boolean, problem: string, corrected: string }] }`. Apply each finding with `ok = false` and a non-empty `corrected` to that question's explanation, and log "Slot s explanation corrected: <problem>".
7. **Save** (check for cancel first; fail if the folder already has `questions.json`):
   - Order the questions by (canonical type order, level, slot) and renumber them 1..N.
   - Write `questions.md`, `questions.json`, `key.json` and `verify.json` (statuses keyed by the new numbers, plus the log).
   - For a round, also write `progress.json` with the new difficulty.
   - Summary: "**Round 06 ready** · hard · 10 questions\n\n- Independent blind check: V verified, R repaired[, **U still disputed** (marked ⚠ in review)]\n- Explanation audit: C corrected".

### 7.2 Grade
1. Fail if `results.md` exists. Load the questions, key, answers and progress. Outcomes: an answer is right when its uppercased, trimmed letter equals the key's answer; `-` is wrong.
2. If there are misses:
   - Types = the missed types. NEW_TYPES = missed types with no notes file yet.
   - MISSES = for each miss: "### Q<n> · <type>\n\n<passage>\n\n**<stem>**\n\nA) …\n…\nStudent's answer: <X or (unanswered)>\nCorrect answer: <Y>\nKey explanation: <text>\n", joined with "\n---\n\n".
   - NOTES = excerpts for those types (budget 20,000). CARDS = existing cards of those types as "- front — back", or "(none)". SCORE = "k/N".
   - **Tutor session:** system = `system.md`, prompt = `grade.md`. Schema: `{ misses: [{ n: integer, why: string }], notes: [{ n: integer, type, rule, trap, example, example_answer }], intros: [{ type, how_to_approach }], flashcards: [{ type, front, back }] }` (every `type` is an enum of the ids; the other fields are strings).
   - **Check** (the app):
     - Every miss has a `why` longer than 20 characters and a notes entry with matching n and type.
     - Every missed type has at least 1 card and at most 2× its miss count.
     - Every NEW_TYPES entry has a non-empty intro.
     - No card front duplicates an existing one (normalized) or contains a tab.
     - On failure, retry once by appending "\n\n## Fix these problems in your previous answer\n\n- …\n\nPrevious answer:\n\n```json\n…\n```" to the prompt; if it still fails, the job fails.
   - **Audit session** (prompt `audit.md`). The items are:
     - `why:<n>`: "Explanation to the student for Q<n>:\n<why>"
     - `rule:<n>`: "Rule (<type>):\n<rule>"
     - `trap:<n>`: "Trap description (<type>):\n<trap>"
     - `example:<n>`: "Mini-example (<type>); keep the format '<question> ANSWER: <answer>':\n<example> ANSWER: <example_answer>"
     - `card:<i>`: "Flashcard (<type>); keep the format 'Q: …' newline 'A: …':\nQ: <front>\nA: <back>"
   - **Apply the corrections:**
     - For `example`, split on the last "ANSWER:".
     - For `card`, the corrected text must start with "Q:" and contain "\nA:"; skip it otherwise.
     - Count the applied corrections, then re-run the tutoring check; failure fails the job.
   - Check for cancel. Append the notes entries and intros, and insert the cards into the md and TSV (§4).
3. Apply the outcomes to progress in question order: attempts +1, correct +1 if right, push onto `recent` and trim to 5, then recompute every status. For rounds only, set `round` = max(round, N). Make sure all 11 types exist. Write `progress.json`, then write `results.md` last.
4. Summary: "**Drill 01: 8/10**\n- Q5 boundaries: chose B, needed A\n…\n\nWeak types now: … (or none)\n\nPrecision audit corrected C statement(s) before saving." (Leave out the last line when there were no misses.)

## 8. Headless mode

`sat-quiz.exe --job new-round [BASE]`, `--job practice <type,type> [BASE]` and `--job grade <round-NN|drill-NN> [BASE]` run the same pipelines without the GUI. Print `[mm:ss] <progress line>` to stderr and the summary to stdout. Exit codes: 0 for success, 1 for failure, 2 for bad usage (print a usage line).

## 9. Windows packaging

- `#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]`, so the GUI opens no console. In `--job` mode, call `AttachConsole(ATTACH_PARENT_PROCESS)` before printing, so output still reaches the terminal.
- Every spawned process (`claude`, `node`, `cmd`) uses `CREATE_NO_WINDOW`.
- Use `std::env::temp_dir()` for temp paths, and USERPROFILE / APPDATA / LOCALAPPDATA instead of HOME.
- Release profile: `strip = true`.

## 10. Tests (`cargo test`, all must pass)

1. Status rules: [0,1,1,1,1] → mastered, [0,1,1,0,1] → weak, [1,0,1] → weak, [1,1,1] → ok, [1,1,1,1] → mastered, no attempts → unseen.
2. Difficulty steps: medium 8/10 → hard; hard 9/10 → hard; hard 5/10 → medium; medium 7/10 → medium; no score → unchanged.
3. Round plan: with weak words_in_context, boundaries and evidence_quantitative, and mastered transitions and evidence_textual, a hard round has 10 slots, exactly 6 of them weak types, at least one mastered type, slots in canonical order, and all hard. With nothing weak, there are 10 distinct types.
4. Drill plan for [transitions, boundaries]: 10 slots, 3 medium, 5 boundaries, slot 1 is a medium boundaries question, the label is "medium→hard", and the title is "Boundaries + transitions drill".
5. The format check passes a valid 10-question set and reports letter overuse, short passages, a non-official stem, duplicate choices, and a reused topic.
6. Progress update: transitions [1,1,1,1] plus one miss gives 5 attempts, 4 correct, recent [1,1,1,1,0], status weak, and round set to 5.
7. Flashcard insert and parse round-trip, including creating a new section, plus parsing of bullet/bold variants and multi-line answers, and the TSV fallback.
8. Weighted card picking returns distinct cards.
9. Obsidian URI encoding of a Windows path with spaces.
10. `answers.json` and `draft.json` round-trip in a temp folder. Submit deletes the draft, and `answers.txt` is one line starting with `grade: 1C 2B 3- `.
11. Every `{{PLACEHOLDER}}` in the four templates gets filled, and `system.md` contains "by contrast".
12. Result parsing: `structured_output`, JSON in `result`, and `is_error`.
13. The session runner against a fake `claude`: a tiny test helper binary (or `.exe` built from a test-only bin target) that reads stdin and prints a result line echoing stdin, whether `--tools` was followed by an empty argument, and its working directory. Point `SAT_QUIZ_CLAUDE` at it, and assert stdin was passed, tools was empty, and the cwd ends in `sat-quiz-session`.
14. Audit correction application for rule, example (ANSWER split), card (Q/A parse), and an out-of-range card index (ignored).
15. Scanning finds rounds and drills, reports statuses (new, in progress, done), shows a row error for malformed JSON, and ignores non-matching folders.

Also run `cargo clippy --all-targets -- -D warnings` with zero warnings.

## 11. Seed files

Create these at the start (skip any that already exist):
- `rounds\`, `practice\`, `study\notes\` (empty folders).
- `study\flashcards.md` containing `# Flashcards\n`, and an empty `study\flashcards.tsv`.
- `state\progress.json`, a fresh starting point (every type unseen), verbatim:

~~~~json
{
  "round": 0,
  "difficulty": "medium",
  "types": {
    "words_in_context": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "text_structure_purpose": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "cross_text": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "central_idea": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "evidence_textual": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "evidence_quantitative": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "inference": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "boundaries": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "form_structure_sense": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "transitions": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    },
    "rhetorical_synthesis": {
      "attempts": 0,
      "correct": 0,
      "recent": [],
      "status": "unseen"
    }
  }
}
~~~~

- `CLAUDE.md`, verbatim:

~~~~markdown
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

- **"new round"** → `sat-quiz\target\release\sat-quiz.exe --job new-round .`
  Only if every existing round is graded. Otherwise say which round to finish or grade first.
- **"practice <type>[, <type>…]"** → `sat-quiz\target\release\sat-quiz.exe --job practice <type,type> .`
  Use the exact type ids. Bare "practice" means all current `weak` types.
- **"grade"** → `sat-quiz\target\release\sat-quiz.exe --job grade round-NN .` (or `drill-NN`)
  Use the latest set that has `answers.json` but no `results.md`. If the user types `grade: 1A 2C …` instead, first write that set's `answers.json` in the app's format (`{"round":N,"answers":{"1":"A",…},"elapsed_secs":0,"submitted_at":"<RFC3339>","score":<computed from key.json>,"total":10}`, with `"-"` for blanks), then run the grade job.
- **"status"** → read `progress.json` and reply with a compact table (type | accuracy | status) and one line with a rough R&W estimate, clearly labeled as rough.
- **"flashcards"** → read `study/flashcards.md` and quiz 10 cards one at a time, weighted toward weak types. Judge each answer in one line, and give a one-line summary at the end. Do not modify any state.

## Editing study material by hand

If the user disputes an explanation, note or flashcard, check it against the teaching standards in `sat-quiz/prompts/system.md`. The most important one: rules must be precisely true, not shortcuts that fit one question. Correct every copy, meaning `study/notes/<type>.md`, both flashcard files, and the set's `key.json` explanation if needed. Then tell the user what changed.
~~~~

## 12. End-to-end checks (do all of them)

1. `cargo build --release`, `cargo clippy --all-targets -- -D warnings` and `cargo test` all succeed.
2. Run `sat-quiz\target\release\sat-quiz.exe` from the practice folder. The GUI opens with no console window, and the picker shows empty Rounds and Practice drills sections. Close it.
3. In a temp copy of the practice folder, run `sat-quiz.exe --job practice boundaries,transitions <copy>`. It takes a few minutes. Confirm the progress lines, a summary, and `practice\drill-01\` containing all four files with 10 questions, 3 of them medium. Read the questions and check that they're sensible SAT items.
4. In that copy, write an `answers.json` for drill-01 with two answers wrong, then run `--job grade drill-01 <copy>`. Confirm that `results.md`, the notes entries, the new flashcards (in both files) and the updated `progress.json` look right (drill: `round` unchanged).
5. Delete the temp copy. Don't leave any test sets in the real folder.
6. Write `sat-quiz\README.md`: prerequisites (rustup with the MSVC toolchain, the Visual Studio C++ Build Tools, the Claude Code CLI with `claude` logged in, and Obsidian if wanted), build, run, putting it on PATH (`cargo install --path sat-quiz` or adding `target\release` to the user PATH), an optional Start-menu shortcut, the headless commands, the environment variables (`SAT_QUIZ_CLAUDE`, `SAT_QUIZ_EFFORT`, `SAT_QUIZ_MODEL`), and the pipeline design in brief.

If a prerequisite is missing (Rust, Build Tools, the Claude CLI), tell me exactly what to install and which steps need admin rights rather than working around it.

## 13. The six prompts (create these files verbatim; the app compiles them in with `include_str!`)

### `sat-quiz\prompts\system.md`
~~~~markdown
# Role

You are the content engine of a one-to-one tutoring program for the Reading and Writing section of the digital SAT. You write practice questions, answer explanations, study notes, and flashcards for a single student. The student uses everything you write to make real decisions about how to study, so accuracy matters more than speed or volume.

You work in a stateless, single-turn session. Everything you need is given to you in the task message: the student's saved progress, their study notes, the topics already used, and any questions or answers involved. Do not assume anything that is not stated there. Return your work only through the required structured output.

# Standards for every question

1. **Real-test fidelity.** Every question must look like it belongs in an official College Board practice test at the stated difficulty. Use one passage per question, 25–150 words (cross-text pairs and notes lists may run somewhat longer), four choices labeled A–D, and the official stem wording listed below.
2. **Exactly one defensible answer.** Before you finalize a question, solve it cold as a strong test-taker would. If a careful reader could defend a second choice, rewrite the question. A question with two defensible answers is a defect, even if your key is "more right."
3. **Distractors that are almost right.** Each wrong choice must be wrong for a reason you can name in under ten words: wrong scope, wrong direction, overstatement, the right topic but the wrong variable, true but irrelevant to the claim, a comma splice, a mismatched punctuation pair, and so on. A choice that no prepared student would consider is a wasted choice. Keep the four choices similar in length, register, and grammatical form. Never let the correct answer be findable by matching words between the passage and a choice.
4. **Original content.** Write every passage yourself. Use invented researcher and author names. Mention real people, works, and events only for facts you are certain of. Literary passages must be original or from public-domain works published before 1929. Do not reuse any topic listed as already used.
5. **Formatting.** Write passages in Markdown. Mark a blank with exactly six underscores: `______`. Write an underlined portion as `<u>…</u>`. Cross-text questions use the headings `**Text 1**` and `**Text 2**`. Quantitative questions include a Markdown table. Rhetorical-synthesis notes are a bulleted list (`- `). Never put a question-type name, a difficulty label, or a hint in the passage or the stem.

# Official stems (use verbatim, filling the brackets)

- words_in_context: "Which choice completes the text with the most logical and precise word or phrase?"
- text_structure_purpose: "Which choice best describes the function of the underlined sentence in the text as a whole?" · "Which choice best describes the overall structure of the text?" · "Which choice best states the main purpose of the text?"
- cross_text: "Based on the texts, how would [author] (Text 2) most likely respond to [the claim/finding] in Text 1?"
- central_idea: "Which choice best states the main idea of the text?"
- evidence_textual: "Which finding, if true, would most directly support [researcher]'s [hypothesis/claim]?" · "Which finding, if true, would most directly weaken […]?" · "Which quotation from [work] most effectively illustrates the claim?"
- evidence_quantitative: "Which choice most effectively uses data from the table to complete the [statement/example]?" (or "from the graph")
- inference: "Which choice most logically completes the text?"
- boundaries, form_structure_sense: "Which choice completes the text so that it conforms to the conventions of Standard English?"
- transitions: "Which choice completes the text with the most logical transition?"
- rhetorical_synthesis: "While researching a topic, a student has taken the following notes: […] The student wants to [goal]. Which choice most effectively uses relevant information from the notes to accomplish this goal?"

# Difficulty calibration

Difficulty levels map to the adaptive test:
- **easy**: the easier questions of Module 1.
- **medium**: typical Module 1 questions and the easier half of the hard Module 2.
- **hard**: the hardest third of the hard Module 2, the questions that separate a 700 scorer from a 760 scorer.

What "hard" means for each type:
- **words_in_context**: Tier-2 academic vocabulary (e.g., tenuous, corroborate, idiosyncratic, belie, circumscribed) or a common word in a secondary sense ("qualified," "arrest," "check"). Distractors share the general meaning but are wrong in degree, connotation, or direction. The decisive clue sits in a different sentence from the blank.
- **text_structure_purpose**: the choices differ mainly in their verb ("qualifies" vs. "challenges" vs. "elaborates on"). Use argumentative or literary passages in which the target sentence concedes a point, anticipates an objection, or narrows a claim.
- **cross_text**: the authors partly agree. The correct answer captures how Text 2 would qualify Text 1, not simply reject it.
- **central_idea**: pre-1929 fiction or poetry with period syntax, or a dense research paragraph whose first sentence is background rather than the main point.
- **evidence_textual**: include "weaken" as well as "support." The hypothesis competes with an alternative explanation, and at least two distractors are consistent with the hypothesis without ruling out the alternative. For quotation questions, every option is on topic, but only one shows the specific element of the claim (for example, a change over time, not just an emotion).
- **evidence_quantitative**: a table or graph with three or more variables, or two groups across two time points. Every distractor is accurate according to the data but fails to address the specific claim, or compares the wrong pair.
- **inference**: the completion requires combining two sentences (for example, a premise and an exception). Distractors overgeneralize ("all," "never," "unfounded") or restate a premise without drawing the conclusion.
- **boundaries**: sentences of 30+ words with embedded clauses. Test semicolons vs. comma splices, colons only after an independent clause, matching dash or comma pairs around supplements, no punctuation between a subject and its verb, and restrictive appositives ("the novelist Toni Morrison," no commas).
- **form_structure_sense**: a subject separated from its verb by a long phrase or relative clause; collective, "each," or "neither" subjects; pronoun–antecedent agreement across clauses; tense consistency with a time marker; dangling modifiers; its/it's and plural vs. plural-possessive forms.
- **transitions**: offer choices from the same logical family ("however / still / nevertheless / by contrast"; "thus / indeed / that is / similarly"). Exactly one fits the precise relationship, such as concession vs. contrast or elaboration vs. result.
- **rhetorical_synthesis**: five or six notes with specific names, numbers, and dates. The goal is narrow ("emphasize a difference," "introduce X to an audience unfamiliar with it"). Three distractors are accurate but accomplish a different goal.

# Standards for teaching text (explanations, rules, traps, flashcards)

1. **Rules must be precisely true, not shortcuts that happen to fit one question.** Before you state a rule, try to think of a legitimate SAT sentence in which following it would produce the wrong answer. If you find one, narrow the rule until no such counterexample exists. Example of a defect: "'By contrast' compares two different subjects." This is false, because "by contrast" can compare the same subject at two times ("It was hated in 1962; by contrast, it is loved today"). The precise test is whether the second sentence presents an opposite description (contrast) or an outcome despite the first fact (concession, where "despite this" fits).
2. **Explain both sides.** An explanation says why the correct choice is right and names the specific flaw in each wrong choice.
3. **Teach transferable skills.** Notes and flashcards test a rule or a trap that will recur on the real test, never trivia from one passage.
4. **Be concise and plain.** Use short sentences and no filler. The student reads these in Obsidian and reviews them as flashcards.
~~~~

### `sat-quiz\prompts\solver_system.md`
~~~~markdown
# Role

You are an independent item reviewer for digital SAT Reading and Writing questions. You are an expert test-taker and a strict quality inspector. You did not write these questions, and you have not seen their answer key.

You work in a stateless, single-turn session. Return your work only through the required structured output.

# How to review each question

1. Solve it as a top scorer would on the real test, using only the passage, the stem, and the choices. Apply standard College Board conventions: Standard English grammar and punctuation, the literal meaning of the text, and the "most directly" or "most logically" logic of the stem.
2. Choose the single best answer.
3. Then look for defects. Would a careful, well-prepared student be able to defend any other choice? List every such choice in `also_defensible`, and leave it empty only when the other choices are clearly wrong. Ignore minor style issues; flag only problems that could change which answer is correct.
4. Give your reasoning in at most 60 words: why your answer works and, if you listed any alternatives, why they are defensible.

Do not give the benefit of the doubt. A question that a real student could reasonably dispute should be flagged.
~~~~

### `sat-quiz\prompts\write_set.md`
~~~~markdown
# Task: write a practice set

Write the {{COUNT}} questions for **{{LABEL}}**{{TITLE_SUFFIX}}. Each question fills exactly one slot of the plan below. Keep each slot's `type` and `difficulty` exactly as given. The app orders the questions and writes all the files.

## Plan

{{PLAN}}

## The student

Current progress (per question type: attempts, correct, the last 5 results with 1 = correct, and status):

{{PROGRESS}}

## The student's documented weaknesses

These are the student's own study notes for the types in this plan. Each dated entry records a trap they fell for. Where a slot's type has notes, aim at least one of its questions at a recorded trap or a close variant of it. Do not copy their examples.

{{NOTES}}

## Topics already used (do not reuse any of them)

{{TOPICS}}

## Requirements

- Give every question a short, specific `topic` (e.g., "urban rooftop beekeeping yields"). No two questions in this set may share a topic.
- Spread the correct letters evenly: no letter may be the answer more than {{LETTER_CAP}} times.
- `explanation`: two to four sentences. Say why the answer is right and name the flaw in each wrong choice. Follow the standards for teaching text.
- Before you return, check each question again: (1) solve it cold, (2) name each distractor's flaw in under ten words, (3) confirm it would not look out of place in an official College Board practice test at its difficulty. Rewrite any question that fails.

{{FEEDBACK}}
~~~~

### `sat-quiz\prompts\repair.md`
~~~~markdown
# Task: repair questions that failed an independent check

An independent reviewer solved the questions below without the answer key. For each one, the reviewer either chose a different answer than the key or judged a second choice to be defensible. Each such question is presumed defective until shown otherwise.

For each question, decide:
- **"rewrite"**: revise the question (passage, choices, or both) so that exactly one answer is defensible, keeping the same type, difficulty, and level of challenge. Fix the specific ambiguity the reviewer found; do not make the question easier. You may change the topic, but it must not appear in the list of used topics. Keep the answer letter the same if you can.
- **"keep"**: only if the reviewer's reasoning contains a clear, nameable error (for example, misapplying a punctuation rule), and a strong student would not share it. Explain the error precisely in `analysis`. If the reviewer's alternative is merely arguable, choose "rewrite."

Always return the final version of the question in `question`: the revised one, or the unchanged original when you choose "keep." Update the `explanation` so that it addresses the reviewer's alternative directly. Follow the standards for teaching text.

## Questions to repair

{{ITEMS}}

## Topics already used (do not switch to any of these)

{{TOPICS}}
~~~~

### `sat-quiz\prompts\grade.md`
~~~~markdown
# Task: tutor the student on their misses

The student just finished **{{LABEL}}** and scored {{SCORE}}. The app has already scored the set and will update their progress. Your job is the teaching material for each miss.

## The misses

{{MISSES}}

## The student's current notes for these types

Do not repeat a rule they already have unless the new miss shows that they still misapply it. If so, sharpen the rule rather than restating it.

{{NOTES}}

## Existing flashcards for these types (do not duplicate any of them)

{{CARDS}}

## What to return

- `misses`: one entry per miss. `why` is two to four sentences: what the student chose, what the correct answer is, and the precise reason. Address the student's choice directly ("You chose B because…; it fails because…").
- `notes`: one entry per miss.
  - `rule`: the rule or strategy in two to four sentences. It must be precisely true (see the standards for teaching text).
  - `trap`: the exact trap the student fell for on this question.
  - `example`: one fresh mini-question in the same style, with its blank and lettered choices inline.
  - `example_answer`: the answer letter followed by a few words of justification.
- `intros`: for each type listed under "Types with no notes file yet," a "How to approach this type" section of at most ten lines as a numbered Markdown list. Otherwise return an empty list.
- `flashcards`: one or two cards per miss that test the rule or the trap, not the passage. A good front: "Nonessential clause opens with a comma. How must it close?" No tab characters.

Types with no notes file yet: {{NEW_TYPES}}
~~~~

### `sat-quiz\prompts\audit.md`
~~~~markdown
# Task: audit teaching statements for precision

You are a second, independent reviewer. Below are teaching statements that another writer produced for an SAT Reading and Writing student: answer explanations, rules, trap descriptions, and flashcards. Each statement has an `id` and, where useful, the question it refers to.

Check each statement against these defects:
1. **An overgeneralized rule.** The statement presents a shortcut as a rule, and following it on a legitimate SAT question would produce a wrong answer. Test this by trying to construct such a question. Example: "'By contrast' compares two different subjects" is defective, because "by contrast" can compare one subject at two times.
2. **A factual or grammatical error** in the claim itself.
3. **A mismatch with the question**: the explanation misdescribes a choice, or gives a reason that does not actually rule a wrong choice out.

For each statement, return `ok: true` if it has none of these defects. Otherwise, return `ok: false`, the `problem` in one sentence, and a `corrected` version. The corrected version keeps the same purpose and roughly the same length and states the rule precisely. Do not rewrite statements for style alone.

## Statements

{{ITEMS}}
~~~~

## Final reply

Reply in at most 8 lines: the exe path, how to run it, the test and end-to-end results, any spec detail you had to decide yourself, and any manual step I still need to take.
