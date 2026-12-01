//! Read-only views of Claude Code's study state (`state/progress.json`,
//! `study/flashcards.md`) plus Obsidian links. The app never writes these.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Question types in CLAUDE.md order.
pub const TYPES: [&str; 11] = [
    "words_in_context",
    "text_structure_purpose",
    "cross_text",
    "central_idea",
    "evidence_textual",
    "evidence_quantitative",
    "inference",
    "boundaries",
    "form_structure_sense",
    "transitions",
    "rhetorical_synthesis",
];

pub fn pretty_type(t: &str) -> String {
    let s = t.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

// ---------------------------------------------------------------- progress

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Progress {
    #[serde(default)]
    pub round: u32,
    #[serde(default)]
    pub difficulty: String,
    #[serde(default)]
    pub types: BTreeMap<String, TypeStats>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TypeStats {
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub correct: u32,
    #[serde(default)]
    pub recent: Vec<u8>,
    #[serde(default)]
    pub status: String,
}

/// `state/progress.json`, or an all-unseen starting point if it doesn't exist
/// yet (a fresh clone). A malformed file is an error, never silently reset.
pub fn load_progress(base: &Path) -> Result<Progress, String> {
    let path = base.join("state/progress.json");
    if !path.exists() {
        return Ok(Progress {
            round: 0,
            difficulty: "medium".into(),
            types: TYPES
                .iter()
                .map(|t| {
                    let s = TypeStats {
                        status: "unseen".into(),
                        ..Default::default()
                    };
                    (t.to_string(), s)
                })
                .collect(),
        });
    }
    let text =
        fs::read_to_string(&path).map_err(|e| format!("Can't read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("Malformed {}: {e}", path.display()))
}

impl Progress {
    /// Rows in canonical type order, then any unknown types.
    pub fn rows(&self) -> Vec<(String, TypeStats)> {
        let mut out: Vec<(String, TypeStats)> = TYPES
            .iter()
            .map(|t| {
                (
                    t.to_string(),
                    self.types.get(*t).cloned().unwrap_or_default(),
                )
            })
            .collect();
        for (k, v) in &self.types {
            if !TYPES.contains(&k.as_str()) {
                out.push((k.clone(), v.clone()));
            }
        }
        out
    }

    pub fn status_of(&self, t: &str) -> &str {
        self.types
            .get(t)
            .map(|s| s.status.as_str())
            .unwrap_or("unseen")
    }

    /// Rough R&W section range from overall accuracy. Very approximate.
    pub fn estimate(&self) -> Option<(u32, u32)> {
        let (c, a) = self
            .types
            .values()
            .fold((0, 0), |(c, a), s| (c + s.correct, a + s.attempts));
        if a == 0 {
            return None;
        }
        let mid = 200.0 + 600.0 * (c as f64 / a as f64);
        let round10 = |x: f64| ((x / 10.0).round() * 10.0).clamp(200.0, 800.0) as u32;
        Some((round10(mid - 40.0), round10(mid + 40.0)))
    }
}

// ---------------------------------------------------------------- flashcards

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// Type id from the `## <type>` section, or "" if none.
    pub qtype: String,
    pub front: String,
    pub back: String,
}

/// Parse `study/flashcards.md`: `## <type_id>` sections with `Q: …` / `A: …`
/// lines (bullets and `**Q:**` bold markers are tolerated).
pub fn parse_flashcards(md: &str) -> Vec<Card> {
    let mut cards = Vec::new();
    let mut section = String::new();
    let mut cur: Option<Card> = None;
    let mut in_back = false;
    let flush = |cur: &mut Option<Card>, cards: &mut Vec<Card>| {
        if let Some(c) = cur.take()
            && !c.front.is_empty()
            && !c.back.is_empty()
        {
            cards.push(c);
        }
    };
    for raw in md.lines() {
        let line = raw.trim();
        if let Some(h) = line.strip_prefix("## ") {
            flush(&mut cur, &mut cards);
            in_back = false;
            section = h.trim().trim_matches('`').to_string();
            continue;
        }
        let norm = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .unwrap_or(line)
            .trim_start()
            .replacen("**Q:**", "Q:", 1)
            .replacen("**A:**", "A:", 1);
        if let Some(q) = norm.strip_prefix("Q:") {
            flush(&mut cur, &mut cards);
            cur = Some(Card {
                qtype: section.clone(),
                front: q.trim().to_string(),
                back: String::new(),
            });
            in_back = false;
        } else if let Some(a) = norm.strip_prefix("A:") {
            if let Some(c) = cur.as_mut() {
                c.back = a.trim().to_string();
                in_back = true;
            }
        } else if line.is_empty() || line.starts_with('#') || line == "---" {
            in_back = false;
        } else if let Some(c) = cur.as_mut() {
            let target = if in_back { &mut c.back } else { &mut c.front };
            if !target.is_empty() {
                target.push('\n');
            }
            target.push_str(line);
        }
    }
    flush(&mut cur, &mut cards);
    cards
}

/// Fallback: Anki TSV `front<TAB>back`, no types.
pub fn parse_tsv(tsv: &str) -> Vec<Card> {
    tsv.lines()
        .filter_map(|l| {
            let (f, b) = l.split_once('\t')?;
            let (f, b) = (f.trim(), b.trim());
            (!f.is_empty() && !b.is_empty()).then(|| Card {
                qtype: String::new(),
                front: f.to_string(),
                back: b.to_string(),
            })
        })
        .collect()
}

pub fn load_cards(base: &Path) -> Vec<Card> {
    let md = fs::read_to_string(base.join("study/flashcards.md")).unwrap_or_default();
    let cards = parse_flashcards(&md);
    if !cards.is_empty() {
        return cards;
    }
    parse_tsv(&fs::read_to_string(base.join("study/flashcards.tsv")).unwrap_or_default())
}

/// Pick up to `n` distinct cards, weighting weak types ×3.
pub fn pick_cards(cards: &[Card], progress: Option<&Progress>, n: usize) -> Vec<Card> {
    let mut rng = Rng::seeded();
    let mut pool: Vec<(f64, &Card)> = cards
        .iter()
        .map(|c| {
            let weak = progress.is_some_and(|p| p.status_of(&c.qtype) == "weak");
            (if weak { 3.0 } else { 1.0 }, c)
        })
        .collect();
    let mut out = Vec::new();
    while out.len() < n && !pool.is_empty() {
        let total: f64 = pool.iter().map(|(w, _)| w).sum();
        let mut x = rng.next_f64() * total;
        let mut idx = pool.len() - 1;
        for (i, (w, _)) in pool.iter().enumerate() {
            if x < *w {
                idx = i;
                break;
            }
            x -= w;
        }
        out.push(pool.swap_remove(idx).1.clone());
    }
    out
}

struct Rng(u64);
impl Rng {
    fn seeded() -> Self {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(42);
        Rng(t | 1)
    }
    fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

// ---------------------------------------------------------------- obsidian

pub fn obsidian_uri(path: &Path) -> String {
    let abs = crate::platform::clean(path.canonicalize().unwrap_or_else(|_| path.to_path_buf()));
    format!(
        "obsidian://open?path={}",
        pct_encode(&abs.to_string_lossy())
    )
}

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Open a file (or folder) inside the Obsidian vault.
pub fn open_in_obsidian(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("{} doesn't exist yet.", path.display()));
    }
    crate::platform::open_uri(&obsidian_uri(path))
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flashcards() {
        let md = "# Flashcards\n\n## boundaries\n\nQ: Nonessential clause opens with a comma — how must it close?\nA: With a comma.\n\n- **Q:** Two independent clauses joined by a comma alone?\n  **A:** Comma splice —\n  use a semicolon.\n\n## transitions\nQ: front\nA: back\n";
        let c = parse_flashcards(md);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].qtype, "boundaries");
        assert_eq!(c[0].back, "With a comma.");
        assert_eq!(c[1].back, "Comma splice —\nuse a semicolon.");
        assert_eq!(c[2].qtype, "transitions");
        assert!(parse_flashcards("# Flashcards\n").is_empty());
        assert_eq!(parse_tsv("a\tb\n\nbad line\n").len(), 1);
    }

    #[test]
    fn parses_claude_generated_cards() {
        let c = parse_flashcards(include_str!("testdata/flashcards_sample.md"));
        assert_eq!(c.len(), 6);
        assert!(c.iter().all(|c| TYPES.contains(&c.qtype.as_str())));
        assert!(c.iter().all(|c| !c.front.is_empty() && !c.back.is_empty()));
    }

    #[test]
    fn picks_distinct_cards() {
        let cards: Vec<Card> = (0..5)
            .map(|i| Card {
                qtype: "x".into(),
                front: i.to_string(),
                back: "b".into(),
            })
            .collect();
        let p = pick_cards(&cards, None, 10);
        assert_eq!(p.len(), 5);
        let mut f: Vec<_> = p.iter().map(|c| c.front.clone()).collect();
        f.sort();
        f.dedup();
        assert_eq!(f.len(), 5);
    }

    #[test]
    fn progress_and_uri() {
        let base = std::env::temp_dir().join(format!("sat-quiz-progress-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // No progress.json yet: a fresh clone starts with everything unseen.
        let fresh = load_progress(&base).expect("fresh progress");
        assert_eq!(
            (fresh.round, fresh.difficulty.as_str(), fresh.types.len()),
            (0, "medium", 11)
        );
        assert!(fresh.types.values().all(|s| s.status == "unseen"));
        assert!(fresh.estimate().is_none());
        fs::create_dir_all(base.join("state")).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata/progress.json"),
            base.join("state/progress.json"),
        )
        .unwrap();
        let p = load_progress(&base).expect("progress.json");
        fs::remove_dir_all(&base).unwrap();
        assert_eq!(p.rows().len(), 11);
        let (lo, hi) = p.estimate().unwrap();
        assert!(200 <= lo && lo < hi && hi <= 800);
        assert_eq!(
            obsidian_uri(Path::new("/no such/a b.md")),
            "obsidian://open?path=%2Fno%20such%2Fa%20b.md"
        );
        assert_eq!(pretty_type("words_in_context"), "Words in context");
    }
}
