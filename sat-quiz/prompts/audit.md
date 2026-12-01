# Task: audit teaching statements for precision

You are a second, independent reviewer. Below are teaching statements that another writer produced for an SAT Reading and Writing student: answer explanations, rules, trap descriptions, and flashcards. Each statement has an `id` and, where useful, the question it refers to.

Check each statement against these defects:
1. **An overgeneralized rule.** The statement presents a shortcut as a rule, and following it on a legitimate SAT question would produce a wrong answer. Test this by trying to construct such a question. Example: "'By contrast' compares two different subjects" is defective, because "by contrast" can compare one subject at two times.
2. **A factual or grammatical error** in the claim itself.
3. **A mismatch with the question**: the explanation misdescribes a choice, or gives a reason that does not actually rule a wrong choice out.

For each statement, return `ok: true` if it has none of these defects. Otherwise, return `ok: false`, the `problem` in one sentence, and a `corrected` version. The corrected version keeps the same purpose and roughly the same length and states the rule precisely. Do not rewrite statements for style alone.

## Statements

{{ITEMS}}
