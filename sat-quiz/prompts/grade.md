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
