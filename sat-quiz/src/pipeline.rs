//! Multi-session pipelines. Each Claude call is a fresh, isolated session
//! (see `claude.rs`) that receives the stable prompt plus all saved context.
//!
//! New set:  plan (app) → write → validate (app, ≤2 fixes) → blind solve
//!           → repair flagged → re-solve (≤2 repair cycles) → audit
//!           explanations → write files (app).
//! Grade:    score + progress (app) → tutor misses → validate (app)
//!           → audit teaching text → write notes, cards, progress, results (app).

use crate::claude::{Control, JobKind};
use crate::data::{self, LETTERS, SetId};
use crate::engine::{self, Slot, Tutoring, Verification, WrittenQuestion, WrittenSet};
use crate::study::{self, Progress, TYPES};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const SYSTEM: &str = include_str!("../prompts/system.md");
const SOLVER_SYSTEM: &str = include_str!("../prompts/solver_system.md");
const WRITE_SET: &str = include_str!("../prompts/write_set.md");
const REPAIR: &str = include_str!("../prompts/repair.md");
const GRADE: &str = include_str!("../prompts/grade.md");
const AUDIT: &str = include_str!("../prompts/audit.md");

pub fn run(kind: &JobKind, base: &Path, ctl: &Control) -> Result<String, String> {
    match kind {
        JobKind::NewRound => new_set(base, ctl, None),
        JobKind::Practice(types) => new_set(base, ctl, Some(types)),
        JobKind::Grade(id) => grade(base, ctl, *id),
    }
}

fn fill(template: &str, vars: &[(&str, String)]) -> String {
    let mut s = template.to_string();
    for (k, v) in vars {
        s = s.replace(&format!("{{{{{k}}}}}"), v);
    }
    s
}

// ---------------------------------------------------------------- schemas

fn question_schema() -> Value {
    let s = json!({"type": "string"});
    json!({
        "type": "object",
        "properties": {
            "slot": {"type": "integer"},
            "type": {"type": "string", "enum": TYPES},
            "difficulty": {"type": "string", "enum": engine::LEVELS},
            "topic": s, "passage": s, "question": s,
            "choices": {
                "type": "object",
                "properties": {"A": s, "B": s, "C": s, "D": s},
                "required": LETTERS, "additionalProperties": false
            },
            "answer": {"type": "string", "enum": LETTERS},
            "explanation": s
        },
        "required": ["slot", "type", "difficulty", "topic", "passage", "question", "choices", "answer", "explanation"],
        "additionalProperties": false
    })
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

fn arr(items: Value) -> Value {
    json!({"type": "array", "items": items})
}

// ---------------------------------------------------------------- context blocks

fn progress_block(p: &Progress) -> String {
    p.rows()
        .iter()
        .map(|(t, s)| {
            format!(
                "- {t}: {}/{} correct, recent {:?}, {}",
                s.correct,
                s.attempts,
                s.recent,
                if s.status.is_empty() {
                    "unseen"
                } else {
                    &s.status
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn notes_block(base: &Path, types: &BTreeSet<String>, budget: usize) -> String {
    let per = budget / types.len().max(1);
    types
        .iter()
        .map(|t| match engine::notes_excerpt(base, t, per) {
            Some(n) => format!("### {t}\n\n{}", n.trim()),
            None => format!("### {t}\n\n(no notes yet)"),
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn list_block(items: &[String]) -> String {
    if items.is_empty() {
        "(none)".into()
    } else {
        items
            .iter()
            .map(|t| format!("- {t}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn render_question(n: u32, q: &WrittenQuestion) -> String {
    let mut s = format!(
        "### Question {n}\n\n{}\n\n**{}**\n\n",
        q.passage.trim(),
        q.question.trim()
    );
    for l in LETTERS {
        s.push_str(&format!(
            "{l}) {}\n",
            q.choices.get(l).map_or("", String::as_str)
        ));
    }
    s
}

// ---------------------------------------------------------------- new set

struct SetCtx<'a> {
    label: String,
    title: Option<String>,
    plan: Vec<Slot>,
    progress: &'a Progress,
    notes: String,
    topics: Vec<String>,
}

fn write_draft(ctl: &Control, c: &SetCtx, feedback: &str) -> Result<WrittenSet, String> {
    let plan = c
        .plan
        .iter()
        .map(|s| format!("| {} | {} | {} |", s.slot, s.qtype, s.difficulty))
        .collect::<Vec<_>>()
        .join("\n");
    let prompt = fill(
        WRITE_SET,
        &[
            ("COUNT", c.plan.len().to_string()),
            ("LABEL", c.label.clone()),
            (
                "TITLE_SUFFIX",
                c.title
                    .as_ref()
                    .map(|t| format!(" ({t})"))
                    .unwrap_or_default(),
            ),
            (
                "PLAN",
                format!("| slot | type | difficulty |\n|---|---|---|\n{plan}"),
            ),
            ("PROGRESS", progress_block(c.progress)),
            ("NOTES", c.notes.clone()),
            ("TOPICS", list_block(&c.topics)),
            ("LETTER_CAP", (c.plan.len().div_ceil(4) + 1).to_string()),
            ("FEEDBACK", feedback.to_string()),
        ],
    );
    let schema = obj(json!({"questions": arr(question_schema())}), &["questions"]);
    let v = ctl.session(SYSTEM, &prompt, &schema)?;
    serde_json::from_value(v).map_err(|e| format!("Claude returned a malformed set: {e}"))
}

fn write_valid(ctl: &Control, c: &SetCtx) -> Result<WrittenSet, String> {
    ctl.report("Writing questions (fresh session)…");
    let mut set = write_draft(ctl, c, "")?;
    for attempt in 1..=2 {
        let errs = engine::validate(&c.plan, &set, &c.topics);
        if errs.is_empty() {
            return Ok(set);
        }
        ctl.report(format!(
            "Format check failed ({} issues); revising, attempt {attempt}…",
            errs.len()
        ));
        let fb = format!(
            "## Fix these problems in your previous draft\n\nThe app's format checker rejected it. Return the full corrected set, changing only what the problems require.\n\n{}\n\nPrevious draft:\n\n```json\n{}\n```",
            list_block(&errs),
            serde_json::to_string_pretty(&set).unwrap_or_default()
        );
        set = write_draft(ctl, c, &fb)?;
    }
    let errs = engine::validate(&c.plan, &set, &c.topics);
    if errs.is_empty() {
        Ok(set)
    } else {
        Err(format!(
            "The set still failed the format check:\n{}",
            list_block(&errs)
        ))
    }
}

#[derive(Deserialize)]
struct Review {
    n: u32,
    answer: String,
    also_defensible: Vec<String>,
    reasoning: String,
}

fn solve_blind(ctl: &Control, qs: &[&WrittenQuestion]) -> Result<Vec<Review>, String> {
    let body = qs
        .iter()
        .map(|q| render_question(q.slot, q))
        .collect::<Vec<_>>()
        .join("\n---\n\n");
    let prompt = format!(
        "# Task: review {} questions\n\nSolve each question below without an answer key and report any defect. Return one review per question, using its question number as `n`.\n\n{body}",
        qs.len()
    );
    let letters = json!({"type": "string", "enum": LETTERS});
    let review = obj(
        json!({"n": {"type": "integer"}, "answer": letters, "also_defensible": arr(letters), "reasoning": {"type": "string"}}),
        &["n", "answer", "also_defensible", "reasoning"],
    );
    let v = ctl.session(
        SOLVER_SYSTEM,
        &prompt,
        &obj(json!({"reviews": arr(review)}), &["reviews"]),
    )?;
    let reviews: Vec<Review> = serde_json::from_value(v["reviews"].clone())
        .map_err(|e| format!("Malformed review: {e}"))?;
    Ok(reviews)
}

#[derive(Deserialize)]
struct Repair {
    slot: u32,
    verdict: String,
    analysis: String,
    question: WrittenQuestion,
}

fn repair(
    ctl: &Control,
    flagged: &[(&WrittenQuestion, &Review)],
    topics: &[String],
) -> Result<Vec<Repair>, String> {
    let items = flagged
        .iter()
        .map(|(q, r)| {
            format!(
                "### Slot {}\n\nQuestion as written (JSON, including the key):\n\n```json\n{}\n```\n\nReviewer's answer: {}. Also defensible: {}. Reviewer's reasoning: {}",
                q.slot,
                serde_json::to_string_pretty(q).unwrap_or_default(),
                r.answer,
                if r.also_defensible.is_empty() { "none".into() } else { r.also_defensible.join(", ") },
                r.reasoning
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let prompt = fill(REPAIR, &[("ITEMS", items), ("TOPICS", list_block(topics))]);
    let rep = obj(
        json!({"slot": {"type": "integer"}, "verdict": {"type": "string", "enum": ["keep", "rewrite"]}, "analysis": {"type": "string"}, "question": question_schema()}),
        &["slot", "verdict", "analysis", "question"],
    );
    let v = ctl.session(
        SYSTEM,
        &prompt,
        &obj(json!({"repairs": arr(rep)}), &["repairs"]),
    )?;
    serde_json::from_value(v["repairs"].clone()).map_err(|e| format!("Malformed repair: {e}"))
}

#[derive(Deserialize)]
struct Finding {
    id: String,
    ok: bool,
    problem: String,
    corrected: String,
}

fn audit(ctl: &Control, items: &[(String, String)]) -> Result<Vec<Finding>, String> {
    if items.is_empty() {
        return Ok(vec![]);
    }
    let body = items
        .iter()
        .map(|(id, text)| format!("### id: {id}\n\n{text}"))
        .collect::<Vec<_>>()
        .join("\n\n---\n\n");
    let prompt = fill(AUDIT, &[("ITEMS", body)]);
    let f = obj(
        json!({"id": {"type": "string"}, "ok": {"type": "boolean"}, "problem": {"type": "string"}, "corrected": {"type": "string"}}),
        &["id", "ok", "problem", "corrected"],
    );
    let v = ctl.session(
        SYSTEM,
        &prompt,
        &obj(json!({"findings": arr(f)}), &["findings"]),
    )?;
    let found: Vec<Finding> = serde_json::from_value(v["findings"].clone())
        .map_err(|e| format!("Malformed audit: {e}"))?;
    Ok(found
        .into_iter()
        .filter(|f| !f.ok && !f.corrected.trim().is_empty())
        .collect())
}

fn new_set(base: &Path, ctl: &Control, drill: Option<&Vec<String>>) -> Result<String, String> {
    ctl.report("Planning from your saved progress…");
    let mut progress = study::load_progress(base)?;
    let topics = engine::used_topics(base);
    let (id, plan, title) = match drill {
        Some(types) => {
            let plan = engine::plan_drill(&progress, types);
            if plan.is_empty() {
                return Err("Pick at least one question type.".into());
            }
            let id = SetId {
                drill: true,
                number: engine::next_number(base, true, 0),
            };
            (id, plan, Some(engine::drill_title(types)))
        }
        None => {
            let d = engine::next_difficulty(&progress.difficulty, engine::last_round_score(base));
            let id = SetId {
                drill: false,
                number: engine::next_number(base, false, progress.round),
            };
            progress.difficulty = d.clone();
            (id, engine::plan_round(&progress, &d, id.number), None)
        }
    };
    let types: BTreeSet<String> = plan.iter().map(|s| s.qtype.clone()).collect();
    let c = SetCtx {
        label: id.label(),
        title: title.clone(),
        notes: notes_block(base, &types, 24_000),
        plan,
        progress: &progress,
        topics,
    };

    let mut set = write_valid(ctl, &c)?;

    // --- independent blind check, up to two repair cycles
    let mut status: BTreeMap<u32, &str> = BTreeMap::new();
    let mut to_check: BTreeSet<u32> = set.questions.iter().map(|q| q.slot).collect();
    let mut repaired: BTreeSet<u32> = BTreeSet::new();
    let mut notes: Vec<String> = Vec::new();
    for cycle in 0..3 {
        ctl.report(format!(
            "Independent check{}: a separate session solves {} question(s) without the key…",
            if cycle > 0 { " (re-check)" } else { "" },
            to_check.len()
        ));
        let qs: Vec<&WrittenQuestion> = set
            .questions
            .iter()
            .filter(|q| to_check.contains(&q.slot))
            .collect();
        let reviews = solve_blind(ctl, &qs)?;
        let mut flagged: Vec<(WrittenQuestion, Review)> = Vec::new();
        for q in &qs {
            match reviews.iter().find(|r| r.n == q.slot) {
                Some(r)
                    if r.answer == q.answer && r.also_defensible.iter().all(|l| *l == q.answer) =>
                {
                    status.insert(
                        q.slot,
                        if repaired.contains(&q.slot) {
                            "repaired"
                        } else {
                            "verified"
                        },
                    );
                }
                Some(r) => flagged.push((
                    (*q).clone(),
                    Review {
                        n: r.n,
                        answer: r.answer.clone(),
                        also_defensible: r.also_defensible.clone(),
                        reasoning: r.reasoning.clone(),
                    },
                )),
                None => flagged.push((
                    (*q).clone(),
                    Review {
                        n: q.slot,
                        answer: "?".into(),
                        also_defensible: vec![],
                        reasoning: "The reviewer skipped this question.".into(),
                    },
                )),
            }
        }
        if flagged.is_empty() {
            break;
        }
        if cycle == 2 {
            for (q, r) in &flagged {
                status.insert(q.slot, "unverified");
                notes.push(format!(
                    "Slot {} stayed disputed after two repairs (reviewer chose {}: {}).",
                    q.slot, r.answer, r.reasoning
                ));
            }
            break;
        }
        ctl.report(format!(
            "{} question(s) flagged; repairing in a fresh session…",
            flagged.len()
        ));
        let pairs: Vec<(&WrittenQuestion, &Review)> = flagged.iter().map(|(q, r)| (q, r)).collect();
        let fixes = repair(ctl, &pairs, &c.topics)?;
        to_check.clear();
        for (q, r) in &flagged {
            let Some(f) = fixes.iter().find(|f| f.slot == q.slot) else {
                to_check.insert(q.slot);
                continue;
            };
            let mut nq = f.question.clone();
            nq.slot = q.slot;
            nq.qtype = q.qtype.clone();
            nq.difficulty = q.difficulty.clone();
            if let Some(slot) = set.questions.iter_mut().find(|x| x.slot == q.slot) {
                *slot = nq;
            }
            repaired.insert(q.slot);
            notes.push(format!(
                "Slot {}: reviewer chose {} → {} ({}).",
                q.slot,
                r.answer,
                f.verdict,
                f.analysis.trim()
            ));
            to_check.insert(q.slot);
        }
        let errs = engine::validate(&c.plan, &set, &c.topics);
        if !errs.is_empty() {
            return Err(format!(
                "A repaired question broke the format check:\n{}",
                list_block(&errs)
            ));
        }
    }

    // --- audit explanations
    ctl.report("Auditing every explanation for imprecise rules (fresh session)…");
    let items: Vec<(String, String)> = set
        .questions
        .iter()
        .map(|q| {
            (
                format!("q{}", q.slot),
                format!(
                    "{}\nKey: {}\n\nExplanation to audit:\n{}",
                    render_question(q.slot, q),
                    q.answer,
                    q.explanation
                ),
            )
        })
        .collect();
    let findings = audit(ctl, &items)?;
    for f in &findings {
        if let Some(slot) = f.id.strip_prefix('q').and_then(|s| s.parse::<u32>().ok())
            && let Some(q) = set.questions.iter_mut().find(|q| q.slot == slot)
        {
            q.explanation = f.corrected.trim().to_string();
            notes.push(format!(
                "Slot {slot} explanation corrected: {}",
                f.problem.trim()
            ));
        }
    }

    // --- save (all files at once, only now)
    ctl.check()?;
    ctl.report("Saving files…");
    let ordered = engine::ordered(&set);
    let mut v = Verification {
        questions: BTreeMap::new(),
        notes,
    };
    for (i, q) in ordered.iter().enumerate() {
        v.questions.insert(
            (i + 1).to_string(),
            status
                .get(&q.slot)
                .copied()
                .unwrap_or("unverified")
                .to_string(),
        );
    }
    let label = engine::set_difficulty_label(&c.plan);
    let dir = base.join(id.rel_dir());
    if dir.join("questions.json").exists() {
        return Err(format!(
            "{} already exists; not overwriting it.",
            id.rel_dir()
        ));
    }
    engine::write_set(&dir, id, title, &label, &ordered, &v)?;
    if !id.drill {
        engine::write_progress(base, &progress)?;
    }

    let count = |s: &str| v.questions.values().filter(|x| *x == s).count();
    let mut out = format!(
        "**{} ready** · {} · {} questions\n\n- Independent blind check: {} verified, {} repaired",
        id.label(),
        label,
        ordered.len(),
        count("verified"),
        count("repaired")
    );
    if count("unverified") > 0 {
        out.push_str(&format!(
            ", **{} still disputed** (marked ⚠ in review)",
            count("unverified")
        ));
    }
    out.push_str(&format!(
        "\n- Explanation audit: {} corrected",
        findings.len()
    ));
    Ok(out)
}

// ---------------------------------------------------------------- grading

fn grade(base: &Path, ctl: &Control, id: SetId) -> Result<String, String> {
    let dir = base.join(id.rel_dir());
    if dir.join("results.md").exists() {
        return Err(format!("{} is already graded.", id.label()));
    }
    ctl.report("Scoring and loading your saved notes…");
    let q = data::load_questions(&dir)?;
    let key = data::load_key(&dir, &q)?;
    let a = data::load_answers(&dir)?;
    let mut progress = study::load_progress(base)?;
    let outs = engine::outcomes(&q, &key, &a.answers);
    let misses: Vec<&engine::Outcome> = outs.iter().filter(|o| !o.right).collect();
    let date = engine::today();
    let mut audited = 0;
    let mut whys = Vec::new();

    if !misses.is_empty() {
        let types: BTreeSet<String> = misses.iter().map(|m| m.qtype.clone()).collect();
        let new_types: BTreeSet<String> = types
            .iter()
            .filter(|t| !base.join("study/notes").join(format!("{t}.md")).exists())
            .cloned()
            .collect();
        let fronts = engine::existing_fronts(base);
        let cards: Vec<String> = study::load_cards(base)
            .into_iter()
            .filter(|c| types.contains(&c.qtype))
            .map(|c| format!("{} — {}", c.front, c.back))
            .collect();
        let miss_text = misses
            .iter()
            .map(|m| {
                let x = q.questions.iter().find(|x| x.n == m.n);
                let k = key.answers.get(&m.n.to_string());
                let mut s = format!("### Q{} · {}\n\n", m.n, m.qtype);
                if let Some(x) = x {
                    s.push_str(&format!(
                        "{}\n\n**{}**\n\n",
                        x.passage.trim(),
                        x.question.trim()
                    ));
                    for l in LETTERS {
                        s.push_str(&format!("{l}) {}\n", x.choice(l)));
                    }
                }
                s.push_str(&format!(
                    "\nStudent's answer: {}\nCorrect answer: {}\nKey explanation: {}\n",
                    if m.mine == "-" {
                        "(unanswered)".to_string()
                    } else {
                        m.mine.clone()
                    },
                    m.correct,
                    k.map_or("", |k| k.explanation.as_str())
                ));
                s
            })
            .collect::<Vec<_>>()
            .join("\n---\n\n");
        let prompt = fill(
            GRADE,
            &[
                ("LABEL", id.label()),
                (
                    "SCORE",
                    format!("{}/{}", outs.len() - misses.len(), outs.len()),
                ),
                ("MISSES", miss_text),
                ("NOTES", notes_block(base, &types, 20_000)),
                ("CARDS", list_block(&cards)),
                (
                    "NEW_TYPES",
                    if new_types.is_empty() {
                        "none".into()
                    } else {
                        new_types.iter().cloned().collect::<Vec<_>>().join(", ")
                    },
                ),
            ],
        );
        let s = json!({"type": "string"});
        let ty = json!({"type": "string", "enum": TYPES});
        let schema = obj(
            json!({
                "misses": arr(obj(json!({"n": {"type": "integer"}, "why": s}), &["n", "why"])),
                "notes": arr(obj(json!({"n": {"type": "integer"}, "type": ty, "rule": s, "trap": s, "example": s, "example_answer": s}), &["n", "type", "rule", "trap", "example", "example_answer"])),
                "intros": arr(obj(json!({"type": ty, "how_to_approach": s}), &["type", "how_to_approach"])),
                "flashcards": arr(obj(json!({"type": ty, "front": s, "back": s}), &["type", "front", "back"])),
            }),
            &["misses", "notes", "intros", "flashcards"],
        );
        ctl.report(format!(
            "Writing explanations, notes and flashcards for {} miss(es) (fresh session)…",
            misses.len()
        ));
        let mut tut: Tutoring = serde_json::from_value(ctl.session(SYSTEM, &prompt, &schema)?)
            .map_err(|e| format!("Malformed tutoring output: {e}"))?;
        let errs = engine::validate_tutoring(&tut, &misses, &new_types, &fronts);
        if !errs.is_empty() {
            ctl.report("Tutoring output incomplete; asking again…");
            let retry = format!(
                "{prompt}\n\n## Fix these problems in your previous answer\n\n{}\n\nPrevious answer:\n\n```json\n{}\n```",
                list_block(&errs),
                serde_json::to_string_pretty(&tut).unwrap_or_default()
            );
            tut = serde_json::from_value(ctl.session(SYSTEM, &retry, &schema)?)
                .map_err(|e| format!("Malformed tutoring output: {e}"))?;
            let errs = engine::validate_tutoring(&tut, &misses, &new_types, &fronts);
            if !errs.is_empty() {
                return Err(format!(
                    "Tutoring output failed checks:\n{}",
                    list_block(&errs)
                ));
            }
        }

        ctl.report("Auditing rules, traps and flashcards for precision (fresh session)…");
        let mut items: Vec<(String, String)> = Vec::new();
        for w in &tut.misses {
            items.push((
                format!("why:{}", w.n),
                format!("Explanation to the student for Q{}:\n{}", w.n, w.why),
            ));
        }
        for e in &tut.notes {
            items.push((
                format!("rule:{}", e.n),
                format!("Rule ({}):\n{}", e.qtype, e.rule),
            ));
            items.push((
                format!("trap:{}", e.n),
                format!("Trap description ({}):\n{}", e.qtype, e.trap),
            ));
            items.push((
                format!("example:{}", e.n),
                format!("Mini-example ({}); keep the format '<question> ANSWER: <answer>':\n{} ANSWER: {}", e.qtype, e.example, e.example_answer),
            ));
        }
        for (i, c) in tut.flashcards.iter().enumerate() {
            items.push((
                format!("card:{i}"),
                format!(
                    "Flashcard ({}); keep the format 'Q: …' newline 'A: …':\nQ: {}\nA: {}",
                    c.qtype, c.front, c.back
                ),
            ));
        }
        let findings = audit(ctl, &items)?;
        audited = apply_findings(&mut tut, &findings);
        // Re-check after corrections (e.g. a corrected card must still be new).
        let errs = engine::validate_tutoring(&tut, &misses, &new_types, &fronts);
        if !errs.is_empty() {
            return Err(format!(
                "Audited output failed checks:\n{}",
                list_block(&errs)
            ));
        }
        ctl.check()?;
        ctl.report("Saving notes and flashcards…");
        engine::write_study(base, id, &date, &tut)?;
        whys = tut.misses;
    }

    ctl.check()?;
    ctl.report("Updating progress and writing results…");
    engine::apply_outcomes(&mut progress, &outs, (!id.drill).then_some(id.number));
    engine::write_progress(base, &progress)?;
    let md = engine::results_md(id, &q.difficulty, &a, &outs, &whys, &q, &date);
    data::write_atomic(&dir.join("results.md"), &md)?;

    let mut out = format!("**{}: {}/{}**\n", id.label(), a.score, a.total);
    for m in &misses {
        out.push_str(&format!(
            "- Q{} {}: chose {}, needed {}\n",
            m.n, m.qtype, m.mine, m.correct
        ));
    }
    let weak: Vec<String> = TYPES
        .iter()
        .filter(|t| progress.status_of(t) == "weak")
        .map(|t| t.to_string())
        .collect();
    out.push_str(&format!(
        "\nWeak types now: {}\n",
        if weak.is_empty() {
            "none".into()
        } else {
            weak.join(", ")
        }
    ));
    if !misses.is_empty() {
        out.push_str(&format!(
            "\nPrecision audit corrected {audited} statement(s) before saving."
        ));
    }
    Ok(out)
}

fn apply_findings(t: &mut Tutoring, findings: &[Finding]) -> usize {
    let mut n = 0;
    for f in findings {
        let c = f.corrected.trim();
        let (kind, rest) = f.id.split_once(':').unwrap_or(("", ""));
        let Ok(num) = rest.parse::<u32>() else {
            continue;
        };
        let applied = match kind {
            "why" => t
                .misses
                .iter_mut()
                .find(|w| w.n == num)
                .map(|w| w.why = c.into())
                .is_some(),
            "rule" => t
                .notes
                .iter_mut()
                .find(|e| e.n == num)
                .map(|e| e.rule = c.into())
                .is_some(),
            "trap" => t
                .notes
                .iter_mut()
                .find(|e| e.n == num)
                .map(|e| e.trap = c.into())
                .is_some(),
            "example" => match (
                t.notes.iter_mut().find(|e| e.n == num),
                c.rsplit_once("ANSWER:"),
            ) {
                (Some(e), Some((ex, ans))) => {
                    e.example = ex.trim().into();
                    e.example_answer = ans.trim().into();
                    true
                }
                _ => false,
            },
            "card" => {
                let parsed = c
                    .strip_prefix("Q:")
                    .and_then(|r| r.split_once("\nA:"))
                    .map(|(q, a)| (q.trim().to_string(), a.trim().to_string()));
                match (t.flashcards.get_mut(num as usize), parsed) {
                    (Some(card), Some((q, a))) if !q.is_empty() && !a.is_empty() => {
                        card.front = q;
                        card.back = a;
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if applied {
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{MissWhy, NewCard, NoteEntry};

    #[test]
    fn prompts_fill_every_placeholder() {
        fn vars<'a>(names: &[&'a str]) -> Vec<(&'a str, String)> {
            names.iter().map(|n| (*n, "x".to_string())).collect()
        }
        for (t, names) in [
            (
                WRITE_SET,
                vec![
                    "COUNT",
                    "LABEL",
                    "TITLE_SUFFIX",
                    "PLAN",
                    "PROGRESS",
                    "NOTES",
                    "TOPICS",
                    "LETTER_CAP",
                    "FEEDBACK",
                ],
            ),
            (REPAIR, vec!["ITEMS", "TOPICS"]),
            (
                GRADE,
                vec!["LABEL", "SCORE", "MISSES", "NOTES", "CARDS", "NEW_TYPES"],
            ),
            (AUDIT, vec!["ITEMS"]),
        ] {
            let out = fill(t, &vars(&names));
            assert!(!out.contains("{{"), "unfilled placeholder in:\n{out}");
        }
        assert!(
            SYSTEM.contains("by contrast"),
            "system prompt keeps the precision example"
        );
    }

    #[test]
    fn applies_audit_corrections() {
        let mut t = Tutoring {
            misses: vec![MissWhy {
                n: 3,
                why: "old".into(),
            }],
            notes: vec![NoteEntry {
                n: 3,
                qtype: "transitions".into(),
                rule: "old".into(),
                trap: "t".into(),
                example: "e".into(),
                example_answer: "A".into(),
            }],
            intros: vec![],
            flashcards: vec![NewCard {
                qtype: "transitions".into(),
                front: "f".into(),
                back: "b".into(),
            }],
        };
        let f = |id: &str, c: &str| Finding {
            id: id.into(),
            ok: false,
            problem: "p".into(),
            corrected: c.into(),
        };
        let n = apply_findings(
            &mut t,
            &[
                f("rule:3", "new rule"),
                f("example:3", "Q? ANSWER: B because"),
                f("card:0", "Q: nf\nA: nb"),
                f("card:5", "Q: x\nA: y"),
                f("why:9", "z"),
            ],
        );
        assert_eq!(n, 3);
        assert_eq!(t.notes[0].rule, "new rule");
        assert_eq!(
            (
                t.notes[0].example.as_str(),
                t.notes[0].example_answer.as_str()
            ),
            ("Q?", "B because")
        );
        assert_eq!(
            (
                t.flashcards[0].front.as_str(),
                t.flashcards[0].back.as_str()
            ),
            ("nf", "nb")
        );
        assert_eq!(t.misses[0].why, "old");
    }
}
