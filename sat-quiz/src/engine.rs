//! Deterministic tutor logic: round planning, difficulty steps, validation of
//! Claude's output, progress updates, and rendering/persisting every file.
//! Claude only supplies content; every rule that can be computed is computed here.

use crate::data::{self, LETTERS, QuestionsFile, SetId};
use crate::study::{self, Progress, TYPES, TypeStats};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub const LEVELS: [&str; 3] = ["easy", "medium", "hard"];

// ---------------------------------------------------------------- plans

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slot {
    pub slot: u32,
    #[serde(rename = "type")]
    pub qtype: String,
    pub difficulty: String,
}

fn type_rank(t: &str) -> usize {
    TYPES.iter().position(|x| *x == t).unwrap_or(TYPES.len())
}

fn level_rank(d: &str) -> usize {
    LEVELS.iter().position(|x| *x == d).unwrap_or(1)
}

fn recent_acc(s: &TypeStats) -> f64 {
    if s.recent.is_empty() {
        return 1.0;
    }
    s.recent.iter().map(|&r| r as f64).sum::<f64>() / s.recent.len() as f64
}

/// Weakest first: lowest recent accuracy, then lowest overall accuracy.
fn by_weakness(p: &Progress, types: &mut [String]) {
    let key = |t: &String| {
        let s = p.types.get(t).cloned().unwrap_or_default();
        let overall = if s.attempts == 0 {
            1.0
        } else {
            s.correct as f64 / s.attempts as f64
        };
        (recent_acc(&s), overall)
    };
    types.sort_by(|a, b| {
        key(a)
            .partial_cmp(&key(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// Step the difficulty after the last graded round: 8+ up, 5 or less down.
pub fn next_difficulty(current: &str, last_score: Option<(usize, usize)>) -> String {
    let i = level_rank(current);
    let i = match last_score {
        Some((s, t)) if t > 0 && s * 10 >= 8 * t => (i + 1).min(LEVELS.len() - 1),
        Some((s, t)) if t > 0 && s * 10 <= 5 * t => i.saturating_sub(1),
        _ => i,
    };
    LEVELS[i].to_string()
}

fn slots_from(types: Vec<String>, difficulty: impl Fn(usize) -> String) -> Vec<Slot> {
    let mut types = types;
    types.sort_by_key(|t| type_rank(t));
    types
        .into_iter()
        .enumerate()
        .map(|(i, t)| Slot {
            slot: i as u32 + 1,
            qtype: t,
            difficulty: difficulty(i),
        })
        .collect()
}

/// The "new round" mix: ~6 weak (weakest first, max 4 per type), ~2 ok/unseen,
/// ~2 mastered for spaced review; a full mixed set if nothing is weak.
pub fn plan_round(p: &Progress, difficulty: &str, round_no: u32) -> Vec<Slot> {
    let status = |t: &str| p.status_of(t).to_string();
    let mut weak: Vec<String> = TYPES
        .iter()
        .filter(|t| status(t) == "weak")
        .map(|t| t.to_string())
        .collect();
    let mut other: Vec<String> = TYPES
        .iter()
        .filter(|t| matches!(status(t).as_str(), "ok" | "unseen" | ""))
        .map(|t| t.to_string())
        .collect();
    let mut mastered: Vec<String> = TYPES
        .iter()
        .filter(|t| status(t) == "mastered")
        .map(|t| t.to_string())
        .collect();
    let rot = |v: &mut Vec<String>| {
        if !v.is_empty() {
            let k = round_no as usize % v.len();
            v.rotate_left(k);
        }
    };
    let mut picked: Vec<String> = Vec::new();
    if weak.is_empty() {
        let mut all: Vec<String> = TYPES.iter().map(|t| t.to_string()).collect();
        rot(&mut all);
        picked.extend(all.into_iter().take(10));
    } else {
        by_weakness(p, &mut weak);
        // unseen first, then weakest
        by_weakness(p, &mut other);
        other.sort_by_key(|t| p.types.get(t).map_or(0, |s| s.attempts.min(1)));
        rot(&mut mastered);
        let n_m = mastered.len().min(2);
        let n_o = other.len().min(2);
        let mut n_w = 10 - n_m - n_o;
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        let mut i = 0;
        while n_w > 0 && weak.iter().any(|t| count.get(t).copied().unwrap_or(0) < 4) {
            let t = &weak[i % weak.len()];
            if count.get(t).copied().unwrap_or(0) < 4 {
                *count.entry(t.clone()).or_default() += 1;
                picked.push(t.clone());
                n_w -= 1;
            }
            i += 1;
        }
        picked.extend(other.iter().take(n_o).cloned());
        picked.extend(mastered.iter().take(n_m).cloned());
        // Fill any shortfall (few weak types) from other, then mastered.
        let fill: Vec<String> = other.iter().chain(mastered.iter()).cloned().collect();
        let mut j = 0;
        while picked.len() < 10 && !fill.is_empty() {
            picked.push(fill[j % fill.len()].clone());
            j += 1;
        }
    }
    let d = difficulty.to_string();
    slots_from(picked, |_| d.clone())
}

/// A drill: 10 slots spread evenly over `types` (weakest gets extras);
/// 3 at medium (first slot of the first types), the rest hard.
pub fn plan_drill(p: &Progress, types: &[String]) -> Vec<Slot> {
    let mut ts: Vec<String> = types
        .iter()
        .filter(|t| TYPES.contains(&t.as_str()))
        .cloned()
        .collect();
    if ts.is_empty() {
        return vec![];
    }
    by_weakness(p, &mut ts);
    let picked: Vec<String> = (0..10).map(|i| ts[i % ts.len()].clone()).collect();
    let mut slots = slots_from(picked, |_| "hard".to_string());
    // medium: first occurrence of each type, in order, until 3 are chosen; then fill.
    let mut seen = BTreeSet::new();
    let mut medium = 0;
    for s in slots.iter_mut() {
        if medium < 3 && seen.insert(s.qtype.clone()) {
            s.difficulty = "medium".into();
            medium += 1;
        }
    }
    for s in slots.iter_mut() {
        if medium < 3 && s.difficulty == "hard" {
            s.difficulty = "medium".into();
            medium += 1;
        }
    }
    // keep medium before hard within each type, like the real test
    slots.sort_by_key(|s| (type_rank(&s.qtype), level_rank(&s.difficulty)));
    for (i, s) in slots.iter_mut().enumerate() {
        s.slot = i as u32 + 1;
    }
    slots
}

// ---------------------------------------------------------------- written sets

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WrittenQuestion {
    pub slot: u32,
    #[serde(rename = "type")]
    pub qtype: String,
    pub difficulty: String,
    pub topic: String,
    pub passage: String,
    pub question: String,
    pub choices: BTreeMap<String, String>,
    pub answer: String,
    pub explanation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WrittenSet {
    pub questions: Vec<WrittenQuestion>,
}

/// Required stem phrase(s) per type (any one must appear).
fn stem_phrases(t: &str) -> &'static [&'static str] {
    match t {
        "words_in_context" => &["most logical and precise word or phrase"],
        "text_structure_purpose" => &[
            "function of the underlined",
            "overall structure of the text",
            "main purpose of the text",
        ],
        "cross_text" => &["based on the texts"],
        "central_idea" => &["main idea of the text"],
        "evidence_textual" => &[
            "most directly support",
            "most directly weaken",
            "most effectively illustrates",
        ],
        "evidence_quantitative" => &["data from the"],
        "inference" => &["most logically completes the text"],
        "boundaries" | "form_structure_sense" => {
            &["conforms to the conventions of standard english"]
        }
        "transitions" => &["most logical transition"],
        "rhetorical_synthesis" => &["relevant information from the notes"],
        _ => &[],
    }
}

fn prose_words(passage: &str) -> usize {
    passage
        .lines()
        .filter(|l| !l.trim_start().starts_with('|') && !l.trim_start().starts_with('#'))
        .flat_map(|l| l.split_whitespace())
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .count()
}

fn norm(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Every format rule the app can check. Empty = valid.
pub fn validate(plan: &[Slot], set: &WrittenSet, used_topics: &[String]) -> Vec<String> {
    let mut errs = Vec::new();
    if set.questions.len() != plan.len() {
        errs.push(format!(
            "Expected {} questions, got {}.",
            plan.len(),
            set.questions.len()
        ));
    }
    let used: BTreeSet<String> = used_topics.iter().map(|t| norm(t)).collect();
    let mut seen_slots = BTreeSet::new();
    let mut seen_topics = BTreeSet::new();
    let mut letters: BTreeMap<String, usize> = BTreeMap::new();
    for q in &set.questions {
        let id = format!("Slot {}", q.slot);
        let Some(s) = plan.iter().find(|s| s.slot == q.slot) else {
            errs.push(format!("{id}: not in the plan."));
            continue;
        };
        if !seen_slots.insert(q.slot) {
            errs.push(format!("{id}: appears twice."));
        }
        if q.qtype != s.qtype {
            errs.push(format!("{id}: type must be {}, got {}.", s.qtype, q.qtype));
        }
        if q.difficulty != s.difficulty {
            errs.push(format!(
                "{id}: difficulty must be {}, got {}.",
                s.difficulty, q.difficulty
            ));
        }
        let keys: Vec<&str> = q.choices.keys().map(String::as_str).collect();
        if keys != LETTERS {
            errs.push(format!("{id}: choices must be exactly A, B, C, D."));
        }
        let texts: BTreeSet<String> = q.choices.values().map(|v| norm(v)).collect();
        if texts.len() != q.choices.len() || q.choices.values().any(|v| v.trim().is_empty()) {
            errs.push(format!("{id}: choices must be non-empty and distinct."));
        }
        if !LETTERS.contains(&q.answer.as_str()) {
            errs.push(format!("{id}: answer must be one of A–D."));
        } else {
            *letters.entry(q.answer.clone()).or_default() += 1;
        }
        let stem = norm(&q.question);
        let phrases = stem_phrases(&q.qtype);
        if !phrases.is_empty() && !phrases.iter().any(|p| stem.contains(p)) {
            errs.push(format!(
                "{id}: stem must use the official {} wording (\"{}\").",
                q.qtype,
                phrases.join("\" / \"")
            ));
        }
        let words = prose_words(&q.passage);
        let max = match q.qtype.as_str() {
            "cross_text" => 220,
            "rhetorical_synthesis" => 170,
            _ => 150,
        };
        if words < 25 || words > max {
            errs.push(format!(
                "{id}: passage has {words} words; it must have 25–{max}."
            ));
        }
        let blank = q.passage.contains("______");
        let needs_blank = matches!(
            q.qtype.as_str(),
            "words_in_context"
                | "inference"
                | "boundaries"
                | "form_structure_sense"
                | "transitions"
        );
        if needs_blank && !blank {
            errs.push(format!(
                "{id}: passage needs a blank written as ______ (six underscores)."
            ));
        }
        if q.qtype == "cross_text"
            && !(q.passage.contains("Text 1") && q.passage.contains("Text 2"))
        {
            errs.push(format!(
                "{id}: cross_text passage needs 'Text 1' and 'Text 2' headings."
            ));
        }
        if q.qtype == "evidence_quantitative"
            && !q.passage.lines().any(|l| {
                l.trim_start().starts_with("|-") || l.contains("|---") || l.contains("| ---")
            })
        {
            errs.push(format!(
                "{id}: evidence_quantitative needs a markdown table in the passage."
            ));
        }
        if q.qtype == "rhetorical_synthesis"
            && q.passage
                .lines()
                .filter(|l| l.trim_start().starts_with("- "))
                .count()
                < 4
        {
            errs.push(format!(
                "{id}: rhetorical_synthesis needs at least 4 bulleted notes (\"- \")."
            ));
        }
        if q.qtype == "text_structure_purpose"
            && stem.contains("underlined")
            && !q.passage.contains("<u>")
        {
            errs.push(format!("{id}: mark the underlined sentence with <u>…</u>."));
        }
        let lower = format!("{} {}", q.passage, q.question).to_lowercase();
        if let Some(t) = TYPES.iter().find(|t| lower.contains(*t)) {
            errs.push(format!("{id}: leaks the type label '{t}'."));
        }
        let topic = norm(&q.topic);
        if topic.is_empty() {
            errs.push(format!("{id}: topic is empty."));
        } else if used.contains(&topic) {
            errs.push(format!(
                "{id}: topic '{}' was already used in an earlier set.",
                q.topic
            ));
        } else if !seen_topics.insert(topic) {
            errs.push(format!(
                "{id}: topic '{}' is used twice in this set.",
                q.topic
            ));
        }
        if q.explanation.trim().len() < 40 {
            errs.push(format!("{id}: explanation is too short; explain the answer and why each wrong choice is wrong."));
        }
    }
    let cap = plan.len().div_ceil(4) + 1; // 4 for 10 questions
    for (l, c) in &letters {
        if *c > cap {
            errs.push(format!(
                "Answer {l} is correct {c} times; no letter may be correct more than {cap} times."
            ));
        }
    }
    errs
}

/// Real-test order: by type domain, then easier first.
pub fn ordered(set: &WrittenSet) -> Vec<WrittenQuestion> {
    let mut qs = set.questions.clone();
    qs.sort_by_key(|q| (type_rank(&q.qtype), level_rank(&q.difficulty), q.slot));
    qs
}

// ---------------------------------------------------------------- set files

pub fn set_difficulty_label(plan: &[Slot]) -> String {
    let levels: BTreeSet<usize> = plan.iter().map(|s| level_rank(&s.difficulty)).collect();
    match (levels.first(), levels.last()) {
        (Some(a), Some(b)) if a != b => format!("{}→{}", LEVELS[*a], LEVELS[*b]),
        (Some(a), _) => LEVELS[*a].to_string(),
        _ => "medium".into(),
    }
}

pub fn drill_title(types: &[String]) -> String {
    let mut ts: Vec<&String> = types.iter().collect();
    ts.sort_by_key(|t| type_rank(t));
    let names: Vec<String> = ts
        .iter()
        .map(|t| study::pretty_type(t).to_lowercase())
        .collect();
    let mut s = names.join(" + ");
    if let Some(f) = s.get_mut(0..1) {
        f.make_ascii_uppercase();
    }
    format!("{s} drill")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Verification {
    /// Question number → "verified" | "repaired" | "unverified".
    pub questions: BTreeMap<String, String>,
    pub notes: Vec<String>,
}

/// Write questions.md, questions.json, key.json and verify.json into `dir`.
pub fn write_set(
    dir: &Path,
    id: SetId,
    title: Option<String>,
    difficulty: &str,
    qs: &[WrittenQuestion],
    verification: &Verification,
) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    let questions = QuestionsFile {
        round: id.number,
        difficulty: difficulty.to_string(),
        title: title.clone(),
        questions: qs
            .iter()
            .enumerate()
            .map(|(i, q)| data::Question {
                n: i as u32 + 1,
                passage: q.passage.clone(),
                question: q.question.clone(),
                choices: q.choices.clone(),
            })
            .collect(),
    };
    let key = serde_json::json!({
        "round": id.number,
        "difficulty": difficulty,
        "answers": qs.iter().enumerate().map(|(i, q)| {
            ((i + 1).to_string(), serde_json::json!({
                "answer": q.answer, "type": q.qtype, "difficulty": q.difficulty,
                "topic": q.topic, "explanation": q.explanation,
            }))
        }).collect::<serde_json::Map<_, _>>(),
    });
    let mut md = format!("# {}", id.label());
    if let Some(t) = &title {
        md.push_str(&format!(" — {t}"));
    }
    md.push_str("\n\nAll passages are original practice texts. Take this set in sat-quiz.\n");
    for q in &questions.questions {
        md.push_str(&format!(
            "\n---\n\n### {}.\n\n{}\n\n{}\n\n",
            q.n,
            q.passage.trim(),
            q.question.trim()
        ));
        for l in LETTERS {
            md.push_str(&format!("{l}) {}\n", q.choice(l)));
        }
    }
    data::write_atomic(&dir.join("questions.md"), &md)?;
    data::write_atomic(&dir.join("questions.json"), &data::to_json(&questions))?;
    data::write_atomic(&dir.join("key.json"), &data::to_json(&key))?;
    data::write_atomic(&dir.join("verify.json"), &data::to_json(verification))
}

/// Topics used by every existing set (from key.json), oldest first.
pub fn used_topics(base: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for r in data::scan_rounds(base).unwrap_or_default() {
        let Ok(text) = fs::read_to_string(r.dir.join("key.json")) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if let Some(a) = v["answers"].as_object() {
            out.extend(
                a.values()
                    .filter_map(|e| e["topic"].as_str())
                    .map(str::to_string),
            );
        }
    }
    out
}

pub fn next_number(base: &Path, drill: bool, progress_round: u32) -> u32 {
    let max = data::scan_rounds(base)
        .unwrap_or_default()
        .iter()
        .filter(|r| r.id.drill == drill)
        .map(|r| r.id.number)
        .max()
        .unwrap_or(0);
    if drill {
        max + 1
    } else {
        max.max(progress_round) + 1
    }
}

/// Score of the latest graded main round, for the difficulty step.
pub fn last_round_score(base: &Path) -> Option<(usize, usize)> {
    data::scan_rounds(base)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| !r.id.drill && r.graded)
        .max_by_key(|r| r.id.number)
        .and_then(|r| data::load_answers(&r.dir).ok())
        .map(|a| (a.score, a.total))
}

/// A notes file trimmed for a prompt: the intro plus the most recent entries.
pub fn notes_excerpt(base: &Path, t: &str, max_chars: usize) -> Option<String> {
    let text = fs::read_to_string(base.join("study/notes").join(format!("{t}.md"))).ok()?;
    if text.len() <= max_chars {
        return Some(text);
    }
    let head_end = text[..max_chars / 3].rfind('\n').unwrap_or(0);
    let mut tail_start = text.len() - (max_chars - head_end);
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    Some(format!(
        "{}\n\n[… older entries omitted …]\n\n{}",
        &text[..head_end],
        &text[tail_start..]
    ))
}

// ---------------------------------------------------------------- grading

#[derive(Debug, Clone)]
pub struct Outcome {
    pub n: u32,
    pub qtype: String,
    pub mine: String,
    pub correct: String,
    pub right: bool,
}

pub fn outcomes(
    q: &QuestionsFile,
    key: &data::KeyFile,
    answers: &BTreeMap<String, String>,
) -> Vec<Outcome> {
    q.questions
        .iter()
        .filter_map(|x| {
            let n = x.n.to_string();
            let k = key.answers.get(&n)?;
            let mine = answers
                .get(&n)
                .map(|s| s.trim().to_ascii_uppercase())
                .unwrap_or_else(|| "-".into());
            let correct = k.answer.trim().to_ascii_uppercase();
            Some(Outcome {
                n: x.n,
                qtype: k.qtype.clone(),
                right: mine == correct,
                mine,
                correct,
            })
        })
        .collect()
}

pub fn status_for(s: &TypeStats) -> String {
    let r = &s.recent;
    if s.attempts == 0 {
        return "unseen".into();
    }
    let last2_wrong = r.iter().rev().take(2).any(|&x| x == 0);
    if last2_wrong || recent_acc(s) < 0.8 {
        "weak".into()
    } else if r.len() >= 4 && r.iter().rev().take(4).all(|&x| x == 1) {
        "mastered".into()
    } else {
        "ok".into()
    }
}

/// Apply a graded set to progress (CLAUDE.md rules). Rounds advance `round`.
pub fn apply_outcomes(p: &mut Progress, outs: &[Outcome], round: Option<u32>) {
    for o in outs {
        let s = p.types.entry(o.qtype.clone()).or_default();
        s.attempts += 1;
        if o.right {
            s.correct += 1;
        }
        s.recent.push(u8::from(o.right));
        if s.recent.len() > 5 {
            let cut = s.recent.len() - 5;
            s.recent.drain(..cut);
        }
    }
    for t in TYPES {
        p.types.entry(t.to_string()).or_default();
    }
    for s in p.types.values_mut() {
        s.status = status_for(s);
    }
    if let Some(r) = round {
        p.round = p.round.max(r);
    }
}

pub fn write_progress(base: &Path, p: &Progress) -> Result<(), String> {
    let dir = base.join("state");
    fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    data::write_atomic(&base.join("state/progress.json"), &data::to_json(p))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissWhy {
    pub n: u32,
    pub why: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteEntry {
    pub n: u32,
    #[serde(rename = "type")]
    pub qtype: String,
    pub rule: String,
    pub trap: String,
    pub example: String,
    pub example_answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Intro {
    #[serde(rename = "type")]
    pub qtype: String,
    pub how_to_approach: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewCard {
    #[serde(rename = "type")]
    pub qtype: String,
    pub front: String,
    pub back: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tutoring {
    pub misses: Vec<MissWhy>,
    pub notes: Vec<NoteEntry>,
    pub intros: Vec<Intro>,
    pub flashcards: Vec<NewCard>,
}

pub fn validate_tutoring(
    t: &Tutoring,
    misses: &[&Outcome],
    new_types: &BTreeSet<String>,
    existing_fronts: &BTreeSet<String>,
) -> Vec<String> {
    let mut errs = Vec::new();
    for m in misses {
        if !t
            .misses
            .iter()
            .any(|w| w.n == m.n && w.why.trim().len() > 20)
        {
            errs.push(format!("Missing a 'why' for Q{}.", m.n));
        }
        if !t.notes.iter().any(|e| e.n == m.n && e.qtype == m.qtype) {
            errs.push(format!("Missing a notes entry for Q{} ({}).", m.n, m.qtype));
        }
        let cards = t.flashcards.iter().filter(|c| c.qtype == m.qtype).count();
        if cards == 0 {
            errs.push(format!("Missing flashcards for {}.", m.qtype));
        }
    }
    let per_type: BTreeMap<&str, usize> = misses.iter().fold(BTreeMap::new(), |mut m, o| {
        *m.entry(o.qtype.as_str()).or_default() += 1;
        m
    });
    for (t_, n) in &per_type {
        let c = t.flashcards.iter().filter(|c| c.qtype == *t_).count();
        if c > 2 * n {
            errs.push(format!(
                "Too many flashcards for {t_}: at most {} (1–2 per miss).",
                2 * n
            ));
        }
    }
    for ty in new_types {
        if !t
            .intros
            .iter()
            .any(|i| &i.qtype == ty && !i.how_to_approach.trim().is_empty())
        {
            errs.push(format!(
                "{ty} has no notes file yet; include its 'How to approach this type' intro."
            ));
        }
    }
    for c in &t.flashcards {
        if existing_fronts.contains(&norm(&c.front)) {
            errs.push(format!(
                "Flashcard duplicates an existing card: \"{}\".",
                c.front
            ));
        }
        if c.front.contains('\t') || c.back.contains('\t') {
            errs.push("Flashcards must not contain tab characters.".into());
        }
    }
    errs
}

pub fn existing_fronts(base: &Path) -> BTreeSet<String> {
    study::load_cards(base)
        .iter()
        .map(|c| norm(&c.front))
        .collect()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Append notes, flashcards (md + tsv). Called before progress/results.
pub fn write_study(base: &Path, id: SetId, date: &str, t: &Tutoring) -> Result<(), String> {
    let notes_dir = base.join("study/notes");
    fs::create_dir_all(&notes_dir)
        .map_err(|e| format!("Can't create {}: {e}", notes_dir.display()))?;
    for e in &t.notes {
        let path = notes_dir.join(format!("{}.md", e.qtype));
        let mut text = fs::read_to_string(&path).unwrap_or_default();
        if text.trim().is_empty() {
            let intro = t
                .intros
                .iter()
                .find(|i| i.qtype == e.qtype)
                .map(|i| i.how_to_approach.trim().to_string())
                .unwrap_or_default();
            text = format!("# {}\n\n## How to approach this type\n{}\n", e.qtype, intro);
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!(
            "\n## {date} — {}, Q{} (trap)\n- **Rule:** {}\n- **Trap you fell for:** {}\n- **Mini-example:** {} → **{}**\n",
            id.label(), e.n, one_line(&e.rule), one_line(&e.trap), one_line(&e.example), one_line(&e.example_answer)
        ));
        data::write_atomic(&path, &text)?;
    }
    let md_path = base.join("study/flashcards.md");
    let mut md = fs::read_to_string(&md_path).unwrap_or_else(|_| "# Flashcards\n".into());
    let tsv_path = base.join("study/flashcards.tsv");
    let mut tsv = fs::read_to_string(&tsv_path).unwrap_or_default();
    for c in &t.flashcards {
        md = insert_card(&md, &c.qtype, &one_line(&c.front), &one_line(&c.back));
        if !tsv.is_empty() && !tsv.ends_with('\n') {
            tsv.push('\n');
        }
        tsv.push_str(&format!("{}\t{}\n", one_line(&c.front), one_line(&c.back)));
    }
    data::write_atomic(&md_path, &md)?;
    data::write_atomic(&tsv_path, &tsv)
}

/// Insert a card at the end of the `## <type>` section (created if missing).
pub fn insert_card(md: &str, qtype: &str, front: &str, back: &str) -> String {
    let card = format!("Q: {front}\nA: {back}\n");
    let heading = format!("## {qtype}");
    let lines: Vec<&str> = md.lines().collect();
    if let Some(h) = lines.iter().position(|l| l.trim() == heading) {
        let end = lines[h + 1..]
            .iter()
            .position(|l| l.starts_with("## "))
            .map_or(lines.len(), |p| h + 1 + p);
        let mut before: Vec<&str> = lines[..end].to_vec();
        while before.last().is_some_and(|l| l.trim().is_empty()) {
            before.pop();
        }
        let mut out = before.join("\n");
        out.push_str("\n\n");
        out.push_str(&card);
        if end < lines.len() {
            out.push('\n');
            out.push_str(&lines[end..].join("\n"));
            out.push('\n');
        }
        out
    } else {
        let mut out = md.trim_end().to_string();
        out.push_str(&format!("\n\n{heading}\n{card}"));
        out
    }
}

pub fn results_md(
    id: SetId,
    difficulty: &str,
    a: &data::AnswersFile,
    outs: &[Outcome],
    whys: &[MissWhy],
    q: &QuestionsFile,
    date: &str,
) -> String {
    let mut s = format!(
        "# {} — Results\n\n**Score: {} / {}** · difficulty: {} · time: {} · graded {}\n",
        id.label(),
        a.score,
        a.total,
        difficulty,
        data::fmt_duration(a.elapsed_secs),
        date
    );
    let misses: Vec<&Outcome> = outs.iter().filter(|o| !o.right).collect();
    if !misses.is_empty() {
        s.push_str("\n## Misses\n");
        for o in &misses {
            let qq = q.questions.iter().find(|x| x.n == o.n);
            let txt = |l: &str| qq.map(|x| x.choice(l).to_string()).unwrap_or_default();
            let mine = if o.mine == "-" {
                "— (unanswered)".to_string()
            } else {
                format!("**{}** ({})", o.mine, txt(&o.mine))
            };
            let why = whys
                .iter()
                .find(|w| w.n == o.n)
                .map(|w| one_line(&w.why))
                .unwrap_or_default();
            s.push_str(&format!(
                "\n### Q{} · {} · [[{}]]\n- Your answer: {} · Correct: **{}** ({})\n- Why: {}\n",
                o.n,
                o.qtype,
                o.qtype,
                mine,
                o.correct,
                txt(&o.correct),
                why
            ));
        }
    }
    s.push_str("\n## Correct\n");
    for o in outs.iter().filter(|o| o.right) {
        s.push_str(&format!("- Q{} {}: {}\n", o.n, o.qtype, o.correct));
    }
    s
}

pub fn today() -> String {
    data::now_rfc3339()[..10].to_string()
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(entries: &[(&str, &[u8])]) -> Progress {
        let mut p = Progress {
            round: 2,
            difficulty: "hard".into(),
            types: BTreeMap::new(),
        };
        for t in TYPES {
            let r: Vec<u8> = entries
                .iter()
                .find(|(x, _)| *x == t)
                .map_or(vec![1, 1], |(_, r)| r.to_vec());
            let s = TypeStats {
                attempts: r.len() as u32,
                correct: r.iter().map(|&x| x as u32).sum(),
                recent: r,
                status: String::new(),
            };
            p.types.insert(t.to_string(), s);
        }
        for s in p.types.values_mut() {
            s.status = status_for(s);
        }
        p
    }

    #[test]
    fn status_rules_match_existing_progress() {
        let s = |r: &[u8]| {
            status_for(&TypeStats {
                attempts: r.len() as u32,
                correct: 0,
                recent: r.to_vec(),
                status: String::new(),
            })
        };
        assert_eq!(s(&[0, 1, 1, 1, 1]), "mastered");
        assert_eq!(s(&[0, 1, 1, 0, 1]), "weak");
        assert_eq!(s(&[1, 0, 1]), "weak");
        assert_eq!(s(&[1, 1, 1]), "ok");
        assert_eq!(s(&[1, 1, 1, 1]), "mastered");
        assert_eq!(s(&[]), "unseen");
    }

    #[test]
    fn difficulty_steps() {
        assert_eq!(next_difficulty("medium", Some((8, 10))), "hard");
        assert_eq!(next_difficulty("hard", Some((9, 10))), "hard");
        assert_eq!(next_difficulty("hard", Some((5, 10))), "medium");
        assert_eq!(next_difficulty("medium", Some((7, 10))), "medium");
        assert_eq!(next_difficulty("medium", None), "medium");
    }

    #[test]
    fn round_plan_targets_weak_types() {
        let p = progress(&[
            ("words_in_context", &[0, 1, 1, 0, 1]),
            ("boundaries", &[1, 0, 1, 1, 0]),
            ("evidence_quantitative", &[1, 0, 1]),
            ("transitions", &[1, 1, 1, 1]),
            ("evidence_textual", &[0, 1, 1, 1, 1]),
        ]);
        let plan = plan_round(&p, "hard", 3);
        assert_eq!(plan.len(), 10);
        let weak = plan
            .iter()
            .filter(|s| {
                ["words_in_context", "boundaries", "evidence_quantitative"]
                    .contains(&s.qtype.as_str())
            })
            .count();
        assert_eq!(weak, 6);
        assert!(
            plan.iter()
                .any(|s| s.qtype == "transitions" || s.qtype == "evidence_textual")
        );
        let ranks: Vec<usize> = plan.iter().map(|s| type_rank(&s.qtype)).collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "test order");
        assert!(plan.iter().all(|s| s.difficulty == "hard"));
        let none_weak = progress(&[]);
        let mixed = plan_round(&none_weak, "medium", 1);
        assert_eq!(
            mixed
                .iter()
                .map(|s| &s.qtype)
                .collect::<BTreeSet<_>>()
                .len(),
            10
        );
    }

    #[test]
    fn drill_plan_ramps() {
        let p = progress(&[]);
        let plan = plan_drill(&p, &["transitions".into(), "boundaries".into()]);
        assert_eq!(plan.len(), 10);
        assert_eq!(plan.iter().filter(|s| s.difficulty == "medium").count(), 3);
        assert_eq!(plan.iter().filter(|s| s.qtype == "boundaries").count(), 5);
        assert_eq!(plan[0].qtype, "boundaries");
        assert_eq!(plan[0].difficulty, "medium");
        assert_eq!(set_difficulty_label(&plan), "medium→hard");
        assert_eq!(
            drill_title(&["transitions".into(), "boundaries".into()]),
            "Boundaries + transitions drill"
        );
    }

    fn good_q(slot: u32, t: &str, answer: &str) -> WrittenQuestion {
        let stem = match t {
            "transitions" => "Which choice completes the text with the most logical transition?",
            _ => {
                "Which choice completes the text so that it conforms to the conventions of Standard English?"
            }
        };
        WrittenQuestion {
            slot,
            qtype: t.into(),
            difficulty: "hard".into(),
            topic: format!("topic {slot}"),
            passage: format!(
                "{} ______ and then the passage continues for a while longer.",
                "word ".repeat(30)
            ),
            question: stem.into(),
            choices: LETTERS
                .iter()
                .map(|l| (l.to_string(), format!("choice {l}")))
                .collect(),
            answer: answer.into(),
            explanation:
                "A long enough explanation that says why the answer is right and why others fail."
                    .into(),
        }
    }

    #[test]
    fn validation_catches_problems() {
        let plan: Vec<Slot> = (1..=10)
            .map(|i| Slot {
                slot: i,
                qtype: "boundaries".into(),
                difficulty: "hard".into(),
            })
            .collect();
        let letters = ["A", "B", "C", "D", "A", "B", "C", "D", "A", "B"];
        let mut set = WrittenSet {
            questions: (1..=10)
                .map(|i| good_q(i, "boundaries", letters[i as usize - 1]))
                .collect(),
        };
        assert!(
            validate(&plan, &set, &[]).is_empty(),
            "{:?}",
            validate(&plan, &set, &[])
        );
        set.questions[0].answer = "B".into();
        set.questions[2].answer = "B".into();
        set.questions[3].answer = "B".into();
        set.questions[4].passage = "too short ______".into();
        set.questions[5].question = "Which is right?".into();
        set.questions[6]
            .choices
            .insert("D".into(), "choice A".into());
        let errs = validate(&plan, &set, &["Topic 8".into()]);
        let all = errs.join("\n");
        assert!(all.contains("Answer B is correct"), "{all}");
        assert!(all.contains("Slot 5: passage has"), "{all}");
        assert!(all.contains("Slot 6: stem"), "{all}");
        assert!(
            all.contains("Slot 7: choices must be non-empty and distinct"),
            "{all}"
        );
        assert!(all.contains("Slot 8: topic"), "{all}");
    }

    #[test]
    fn progress_update_and_cards() {
        let mut p = progress(&[("transitions", &[1, 1, 1, 1])]);
        let outs = vec![
            Outcome {
                n: 1,
                qtype: "transitions".into(),
                mine: "B".into(),
                correct: "A".into(),
                right: false,
            },
            Outcome {
                n: 2,
                qtype: "boundaries".into(),
                mine: "C".into(),
                correct: "C".into(),
                right: true,
            },
        ];
        apply_outcomes(&mut p, &outs, Some(5));
        let t = &p.types["transitions"];
        assert_eq!((t.attempts, t.correct, t.status.as_str()), (5, 4, "weak"));
        assert_eq!(t.recent, vec![1, 1, 1, 1, 0]);
        assert_eq!(p.round, 5);

        let md = "# Flashcards\n\n## boundaries\nQ: a\nA: b\n\n## transitions\nQ: c\nA: d\n";
        let out = insert_card(md, "boundaries", "new", "card");
        let cards = study::parse_flashcards(&out);
        assert_eq!(cards.len(), 3);
        assert_eq!(cards[1].front, "new");
        assert_eq!(cards[1].qtype, "boundaries");
        let out = insert_card(&out, "inference", "x", "y");
        assert_eq!(
            study::parse_flashcards(&out).last().unwrap().qtype,
            "inference"
        );
    }
}
