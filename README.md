# sat-quiz: an SAT Reading & Writing tutor powered by Claude Code

A desktop app for practicing the **Reading and Writing section of the digital SAT**. It writes fresh 10-question sets aimed at the question types you miss, gives them to you as a clean quiz, grades them, and turns every miss into study notes and flashcards that you can read in Obsidian.

Claude writes the content. Each set passes several checks before you see it: the app checks the format, a **separate Claude session solves every question blind** and flags any it disagrees with or finds ambiguous, flagged questions are repaired and re-checked, and an auditor session checks every explanation for rules that are stated too broadly.

- **Rounds**: mixed sets that adapt to you: 6 questions on weak types, 2 on others, and 2 for spaced review of mastered types. Difficulty steps up or down with your score.
- **Practice drills**: 10 questions on the types you pick, ramping from medium to hard.
- **Quiz**: one question per card, rendered passages (including tables), keyboard shortcuts, a timer, and autosave so you can resume later.
- **Review**: score, time, and every question with the correct answer, your answer and the explanation.
- **Study**: notes for each miss (the rule, the trap you fell for, and a new example), flashcards (also exported for Anki), a progress table, and a rough score estimate.
- **Linux** (Wayland and X11) and **Windows 10/11**.

## Requirements

| | Linux | Windows |
|---|---|---|
| Rust | [rustup](https://rustup.rs) | [rustup](https://rustup.rs) with the default **MSVC** toolchain |
| C/C++ build tools | usually already present | [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/), workload "Desktop development with C++" |
| Claude Code | [Claude Code](https://docs.anthropic.com/en/docs/claude-code), logged in (run `claude` once) | the same; the native installer (`claude.exe`) is recommended |
| Git | yes | [Git for Windows](https://git-scm.com/download/win) |
| Obsidian (optional) | for reading notes | for reading notes |

The exact Rust version is pinned in `sat-quiz/rust-toolchain.toml`, and rustup installs it automatically on the first build.

Generating and grading sets uses your own Claude Code account. A new set takes about 4 minutes (5–6 Claude calls), and grading takes about 1–2 minutes.

## Install and run on Linux

```sh
git clone https://github.com/HayyanAzzam/sat-rw-tutor.git
cd sat-rw-tutor
cargo build --release --manifest-path sat-quiz/Cargo.toml
./sat-quiz/target/release/sat-quiz
```

To start it from anywhere, link it onto your PATH. The app finds its practice folder from the binary's location.

```sh
ln -sf "$PWD/sat-quiz/target/release/sat-quiz" ~/.local/bin/sat-quiz
sat-quiz
```

On a minimal Debian or Ubuntu system, the GUI may need `libxkbcommon-dev libwayland-dev libgl1-mesa-dev` (`sudo apt install …`).

## Install and run on Windows

First install the C++ build tools (one time, about 6 GB). Without them the build fails with ``linker `link.exe` not found``:

```powershell
winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

Then close the window, open a **new, normal (non-Administrator) PowerShell**, and run the following. An Administrator window starts in `C:\Windows\system32`, which is the wrong place for this folder.

```powershell
cd ~
git clone https://github.com/HayyanAzzam/sat-rw-tutor.git
cd sat-rw-tutor
cargo build --release --manifest-path sat-quiz\Cargo.toml
.\sat-quiz\target\release\sat-quiz.exe
```

- **Start-menu or desktop shortcut:** right-click `sat-quiz\target\release\sat-quiz.exe` → *Send to → Desktop (create shortcut)*. The app finds its practice folder from the exe's location, so the shortcut works from anywhere.
- **Claude Code not found?** Run `claude` once in a new PowerShell window to log in, then restart the app. The native installer, winget and npm installs are all detected. Otherwise set the path explicitly: `setx SAT_QUIZ_CLAUDE "C:\path\to\claude.exe"`, then restart the app.
- Windows support is new and has been compile-checked, but it hasn't been tested much on real machines. If something breaks, please open an issue.

## Using it

1. **Start the app.** On the first run your progress begins empty: every type is "unseen".
2. Press **✦ New round** (or **🎯 Practice** and pick types). A panel at the bottom shows each step: writing, the independent check, repairs, the audit. Then press **Start**.
3. **Take the quiz.** Keys: `A`–`D` or `1`–`4` to answer, `←`/`→` to move, `Enter` for the next question. You can close the app at any point; your answers are saved.
4. **Submit.** You see your score and a full review straight away, and grading starts automatically.
5. **Study.** When grading finishes, `📖 <type> ↗` buttons open your notes for each missed type in Obsidian. **Flashcards** quizzes you on your cards, and **Status** shows accuracy per type.
6. Press **New round** again. The next set targets what you just missed.

**Obsidian:** open this folder as a vault (or keep it inside an existing vault) so the `↗` links work. Notes are in `study/notes/`, results in `rounds/*/results.md`, and they link to each other with `[[wikilinks]]`.

**From Claude Code chat:** open Claude Code in this folder and say `new round`, `practice boundaries, transitions`, `grade`, `status` or `flashcards`. `CLAUDE.md` maps these to the same verified pipeline (`sat-quiz --job …`).

## How it works

Every Claude call is a **fresh, isolated session**: `claude -p` started in an empty temp folder with no tools, no history, no project files and no memory. It gets a fixed system prompt from `sat-quiz/prompts/` (compiled into the app), receives all the saved context it needs (your progress, your notes on past traps, every topic already used), and must answer in JSON that matches a schema. Nothing carries over between calls, so quality can't drift over a long session.

```
New set:  plan (app) → write → format check (app) → blind solve (separate session)
          → repair disputed questions → re-check → audit explanations → save (app)
Grade:    score + progress update (app) → write the why / rule / trap / example / flashcards
          → completeness check (app) → precision audit (separate session) → save (app)
```

The app, not Claude, does everything that can be computed: choosing types, difficulty, ordering, validation, scoring, progress statistics, and writing every file. Questions that still disagree with the blind solver after two repairs are marked **⚠ disputed** in the review.

To change how questions and explanations are written, edit `sat-quiz/prompts/system.md` and rebuild. More detail is in [`sat-quiz/README.md`](sat-quiz/README.md).

## Configuration

| Environment variable | Default | Meaning |
|---|---|---|
| `SAT_QUIZ_CLAUDE` | auto-detected | path to the `claude` executable |
| `SAT_QUIZ_EFFORT` | `high` | Claude effort level for every session |
| `SAT_QUIZ_MODEL` | your Claude Code default | model for every session |

Headless use (no GUI) runs the same pipeline: `sat-quiz --job new-round`, `--job practice boundaries,transitions` or `--job grade round-03`, optionally followed by the practice folder's path.

## Your data stays local

Everything you generate (`state/`, `rounds/`, `practice/`, `study/`) is in `.gitignore`, so your progress, answers, notes and flashcards are never committed. Claude sessions send the content they need (questions, your misses, your notes) to Anthropic through your Claude Code account, as with any Claude Code use.

## Folder layout

```
CLAUDE.md                 rules for Claude Code chat commands in this folder
sat-quiz/                 the app (Rust, eframe/egui)
  prompts/                the six fixed prompts (system, solver, writer, repair, tutor, audit)
  src/                    app source; src/testdata/ holds test fixtures
docs/                     build-from-scratch-prompt.md: rebuild the whole app with Claude Code
state/  rounds/  practice/  study/     your data (created as you practice, gitignored)
```

## Development

```sh
cd sat-quiz
cargo test                                   # 20 tests; no Claude calls or network needed
cargo clippy --all-targets -- -D warnings
cargo clippy --target x86_64-pc-windows-msvc --all-targets -- -D warnings   # Windows check from Linux
```
