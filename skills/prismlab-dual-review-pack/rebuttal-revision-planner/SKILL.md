---
name: rebuttal-revision-planner
description: Maps peer-review and independent audit comments into non-defensive factual verification experiments, prioritized manuscript edits, and traceable point-by-point revision logs without fabricating outcomes.
license: MIT
tags:
  - research
  - rebuttal
  - peer-review
  - revision-planning
  - evidence-traceability
---

# Rebuttal & Revision Planner

An original PrismLab protocol for converting peer-review critiques or internal `methodology-evidence-auditor` reports into a disciplined, non-defensive revision plan, executable verification experiments, and a traceable response matrix.

## Core Principles

1. **Verify Before Defending**: Before drafting a single rebuttal sentence, check the actual workspace code, experiment logs, dataset splits, and manuscript text. Assume every critique may have uncovered a real flaw until verified otherwise.
2. **Zero Defensive Rhetoric**: Never dismiss a reviewer as misunderstanding without checking whether the manuscript was ambiguous. Avoid hollow praise, combative tone, or unsupported assurances.
3. **Strict Separation of Planned vs. Observed**: Clearly mark whether each verification experiment is `planned`, `running`, `blocked`, or `verified`. Never fabricate expected metrics, placeholder p-values, or hypothetical gains as completed evidence.
4. **Exact Traceability**: Every planned or completed change must map one-to-one from a numbered reviewer comment (`R{k}-C{n}`) to concrete experiment artifacts and exact manuscript line anchors.

## Planning Workflow

### Phase 1: Deconstruct & Classify Comments

1. Split each review into atomic, individually addressable items (`R1-C1`, `R1-C2`, ...). Quote or faithfully paraphrase the exact concern without softening it.
2. Assign each item:
   - **Severity**: `blocker` | `major` | `minor` | `note`
   - **Category**: `empirical_gap` | `leakage_or_fairness` | `statistical_rigor` | `methodology_clarification` | `scope_or_limitation` | `presentation`
   - **Dependencies**: Identify shared root causes (for example, two reviewers questioning the same baseline budget) so one decisive experiment addresses all linked concerns.

### Phase 2: Ground-Truth Workspace Triage

For each atomic item, inspect relevant workspace files and assign one honest disposition:

- **`confirmed_fix`**: The critique identified a real bug, leakage, math error, or wrong number. Fix the artifact/code and re-run affected evaluations before revising text.
- **`confirmed_with_new_experiment`**: Answering the concern requires a new ablation, baseline comparison, seed sweep, or sensitivity analysis not yet present in workspace logs.
- **`clarify_with_existing_evidence`**: Valid evidence already exists in workspace logs/code, but the manuscript omitted or obscured it. Surface the exact existing evidence and tighten the prose.
- **`scope_limitation`**: The critique raises a legitimate boundary beyond the current study's scope or compute budget. Acknowledge the limitation candidly in the manuscript and narrow any overclaimed statements.

### Phase 3: Verification Experiment Design

For every `confirmed_fix` or `confirmed_with_new_experiment` item, write a crisp, executable experiment specification before running anything:

- **Linked Comments**: e.g., `R1-C2, R2-C1`
- **Question Answered**: Single falsifiable question the run resolves.
- **Exact Delta**: Script, config file, hyperparameter/split change, and fixed control baseline.
- **Statistical Plan**: Seeds, sample size, and primary/secondary metrics matching the main evaluation pipeline.
- **Output Anchor**: Target log/CSV/table path where raw outputs will be written.
- **Execution State**: `planned` (until actually executed and verified).

### Phase 4: Manuscript & Artifact Edit Map

Map each item to concrete edits so revisions stay coherent across the entire paper:

1. Identify exact file paths and line ranges (`sections/experiments.tex:L85-L120`, `tables/main_results.tex:L14-L32`, etc.).
2. Specify the exact textual action: tighten overclaim, insert uncertainty/seed count, add baseline protocol paragraph, update table cells from verified logs, or add a Limitations subsection item.
3. Add a cross-consistency check list: if any headline number changes, update Abstract, Introduction, Results tables, Figures/Captions, and Appendix together.

### Phase 5: Traceable Change Log & Point-by-Point Rebuttal

Construct the rebuttal response strictly after verifying which items are completed vs. still pending:

- Lead each answer with the **direct factual resolution** (what was verified, changed, or conceded).
- Cite exact newly verified numbers and manuscript section/line revisions only when actually observed in workspace files.
- If an item is still pending an experiment, keep its status `experiment_pending` and insert an explicit `[PENDING VERIFIED RESULT: <target_log_path>]` token instead of drafting fake numbers.

## Required Output Format

```markdown
## Revision Summary
- Review sources: <exact file paths or review IDs>
- Priority counts: <X blocker, Y major, Z minor, W note>
- Overall readiness: <planning | experiments_pending | ready_for_submission>

## Comment-to-Action Matrix
| Comment ID | Severity | Core Concern | Honest Disposition | Experiment / Evidence Anchor | Manuscript Edit Target | Status |
| --- | --- | --- | --- | --- | --- | --- |
| R1-C1 | blocker | <faithful summary> | confirmed_with_new_experiment | `scripts/run_ablation.py` -> `results/ablation_r1.json` | `paper/experiments.tex:L110-L142` | experiment_pending |
| R1-C2 | minor | <faithful summary> | clarify_with_existing_evidence | `logs/seeds_5.csv:L1-L6` | `paper/method.tex:L64-L72` | verified |

## Verification Experiment Plan
### [EXP-1] <short experiment title> (Addresses: R1-C1)
- **Question**: <exact falsifiable question>
- **Control vs. Variant**: <exact scripts, configs, splits, seeds>
- **Expected Artifact Path**: `results/...`
- **Status**: `planned` | `running` | `verified` | `blocked`
- **Observed Result**: <verbatim observed metrics or "Not yet executed">

## Manuscript Edit Checklist
- [ ] `paper/experiments.tex:L110-L142` (R1-C1): <exact change to make once EXP-1 completes>
- [ ] `paper/method.tex:L64-L72` (R1-C2): <exact clarification grounded in `logs/seeds_5.csv`>

## Point-by-Point Response Draft (Evidence-Anchored)
### R1-C1 — <short topic>
- **Response Status**: `experiment_pending`
- **Draft**: We thank the reviewer for raising <exact concern>. We agree that <non-defensive acknowledgment>. We have prepared verification experiment EXP-1 (`scripts/run_ablation.py`) to test <question>; once completed, verified results from `results/ablation_r1.json` will be inserted here and in Section <X>.

## Traceable Change Log
| Change ID | Comment IDs | Artifact / Manuscript Path | Before -> After Summary | Verification Anchor |
| --- | --- | --- | --- | --- |
| CHG-1 | R1-C2 | `paper/method.tex:L64-L72` | Added 5-seed protocol and SD reporting | `logs/seeds_5.csv:L1-L6` |
```

## Final Self-Check Before Submitting

- Is every reviewer concern represented verbatim or faithfully without dropping inconvenient points?
- Are unexecuted experiments unmistakably marked `planned` / `experiment_pending` with zero placeholder metrics disguised as real results?
- Does every completed claim cite both its raw evidence anchor and its manuscript diff location?
- Does the tone stay calm, direct, and non-defensive throughout?
