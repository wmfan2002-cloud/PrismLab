<!-- SPDX-License-Identifier: MIT -->

# PrismLab Dual-Review Academic Skill Pack

Original, MIT-licensed academic research review skills authored specifically for PrismLab's optional independent review stage (`AGENTS.md` §2.5). Every skill in this pack is written from scratch with zero third-party non-MIT text.

## Purpose & Role Separation

In PrismLab's multi-agent collaboration model, an optional independent reviewer evaluates an exact submitted revision (`task_id`, `revision`, `submission_id`) without having participated in producing that implementation. This pack provides the two complementary sides of rigorous scholarly review:

| Skill | Directory | Role in Workflow | Primary Output |
| --- | --- | --- | --- |
| **Methodology & Evidence Auditor** | `methodology-evidence-auditor/SKILL.md` | Independent reviewer inspecting claims against workspace code, data splits, experiment logs, statistical reporting, and reproducible artifacts | Structured audit findings anchored to exact file paths/lines + `accept` / `needs_evidence` / `rework` recommendation |
| **Rebuttal & Revision Planner** | `rebuttal-revision-planner/SKILL.md` | Author/executor planning factual responses to peer-review or internal audit critiques | Non-defensive triage matrix, executable verification experiment plans, targeted manuscript edits, and traceable change log |

The coordinator (or user) always retains final authority over accepting a submission or dispatching rework. Historical review findings remain bound to their inspected submission revision and are never silently applied to a newer submission or revised task requirements.

## Severity Tiers

Both skills use four standardized severity tiers so audit findings translate directly into prioritized revision plans and PrismLab's `IndependentReviewFinding` schema:

| Tier | PrismLab Review Field | Meaning | Expected Action |
| --- | --- | --- | --- |
| `blocker` | `critical` | Invalidates a headline claim, reveals data leakage or unfair baseline comparison, contradicts raw logs, or breaks core reproducibility | Requires `rework` or retraction/rewriting of the unsupported claim before acceptance |
| `major` | `major` | Material methodological gap, missing uncertainty/ablation, unclear metric definition, or unverified assumption affecting interpretation | Requires `needs_evidence` verification run or substantive revision |
| `minor` | `minor` | Localized presentation discrepancy, rounding mismatch, missing hyperparameter note, or clarity issue that does not alter conclusions | Fix in manuscript/artifact revision pass |
| `note` | `info` | Non-blocking suggestion, future-work scope remark, or verified strength | Optional follow-up; log transparently |

## Core Evidence & Zero-Fabrication Contract

1. **Exact Evidence Anchoring**: Every claim audit, critique, or rebuttal response must cite concrete workspace locations (`relative/path:Lstart-Lend`), experiment ledger entries, config keys, or exact observed command outputs.
2. **Zero Fabrication**: Never invent experimental results, sample sizes, variance/confidence intervals, p-values, citations, or unseen files. Unrun experiments must be labeled `planned` or `pending`, never reported as completed outcomes.
3. **Honest Gaps Over Defensive Spin**: When evidence is absent or contradictory, mark it explicitly as `missing_evidence` or `contradicted` rather than hedging with vague prose.
4. **Strict Audit Isolation**: During an audit run, the reviewer inspects read-only evidence and reports structured recommendations; it does not silently rewrite the implementation or alter raw logs.

## License

`SPDX-License-Identifier: MIT`

Copyright (c) 2026 PrismLab Contributors.

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
