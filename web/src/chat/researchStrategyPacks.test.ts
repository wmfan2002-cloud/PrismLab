import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import type { IndependentReviewSource } from '../reviews/IndependentReviewTypes';
import {
  OPTIONAL_RESEARCH_STRATEGY_PACKS,
  formatIndependentReviewPrompt,
  getResearchStrategyPack,
} from './researchStrategyPacks';

const sourcePath = (name: string) => existsSync(resolve(process.cwd(), 'src/chat', name))
  ? resolve(process.cwd(), 'src/chat', name)
  : resolve(process.cwd(), 'web/src/chat', name);

const frozenSource = {
  task_id: 'task-31',
  task_version: '9',
  revision: 4,
  submission_id: 'sub-8',
  run_id: 'run-77',
  instance_id: 'exec-alpha',
  coordinator_id: 'coord-beta',
  requirements: {
    goal: '验证稀疏注意力在长上下文上的准确率',
    work_scope: '只比较已记录在台账中的两组运行',
    deliverables: ['结果表', '误差分析'],
    acceptance_criteria: ['每个指标绑定运行与材料版本', '复现条件完整'],
  },
  summary: '完成两组运行，并保存了指标表与误差分析。',
  artifacts: ['results/table.csv', 'results/error-analysis.md'],
  checks: ['指标复核通过'],
  remaining_work: ['补记随机种子'],
  outcome: 'completed',
  materials: [{ material_id: 'mat-9', version: '12' }],
  material_details: [{
    material: { material_id: 'mat-9', version: '12' },
    title: '结果表',
    kind: 'csv',
    use_as: 'source_output',
  }],
  implementation_instances: ['exec-alpha'],
} satisfies IndependentReviewSource;

const reviewPack = () => {
  const pack = getResearchStrategyPack('dual-lens-peer-review');
  if (!pack) throw new Error('缺少双面审稿策略包');
  return pack;
};

describe('optional research strategy packs', () => {
  it('registers exactly the three optional packs and resolves them by id', () => {
    expect(OPTIONAL_RESEARCH_STRATEGY_PACKS.map(pack => pack.id)).toEqual([
      'literature-triage',
      'experiment-repro-audit',
      'dual-lens-peer-review',
    ]);
    expect(new Set(OPTIONAL_RESEARCH_STRATEGY_PACKS.map(pack => pack.id)).size).toBe(3);
    expect(Object.isFrozen(OPTIONAL_RESEARCH_STRATEGY_PACKS)).toBe(true);

    expect(getResearchStrategyPack('literature-triage')?.title).toBe('文献筛查与引用证据');
    expect(getResearchStrategyPack('experiment-repro-audit')?.title).toBe('实验复现与指标核对');
    expect(getResearchStrategyPack('dual-lens-peer-review')?.title).toBe('双面独立审稿（文本 + 图表）');
    expect(getResearchStrategyPack('missing-pack')).toBeNull();
    expect(getResearchStrategyPack(null)).toBeNull();
  });

  it('defines the two review lenses and the existing report contract', () => {
    const review = reviewPack().review;
    expect(review?.lenses.map(lens => lens.id)).toEqual(['textual', 'visual']);
    expect(review?.lenses[1].title).toContain('VLM');
    expect(review?.contract.recommendations.map(item => item.value)).toEqual([
      'accept',
      'needs_evidence',
      'rework',
    ]);
    expect(review?.contract.severities.map(item => item.value)).toEqual([
      'critical',
      'major',
      'minor',
      'info',
    ]);
    expect(review?.contract.findingFields.map(field => field.name)).toEqual([
      'severity',
      'issue',
      'evidence',
      'suggestion',
    ]);

    const visual = review?.lenses.find(lens => lens.id === 'visual');
    expect(visual?.whenUnavailable).toContain('未能核对图表面');
    expect(visual?.checks.join(' ')).toContain('不根据像素反推未标注的精确值');
  });

  it('keeps optional strategy content free of runtime and role assignments', () => {
    const text = readFileSync(sourcePath('researchStrategyPacks.ts'), 'utf8');
    for (const runtime of ['Claude', 'Codex', 'OpenCode', 'Kimi', 'Antigravity', 'Hermes', 'Gemini', 'OMP', 'Pi']) {
      expect(text).not.toMatch(new RegExp(`\\b${runtime}\\b`));
    }
    for (const pack of OPTIONAL_RESEARCH_STRATEGY_PACKS) {
      expect(pack.skills.length).toBeGreaterThanOrEqual(3);
      expect(pack.guardrails.length).toBeGreaterThanOrEqual(2);
      expect(pack.useWhen.trim()).not.toBe('');
    }
  });
});

describe('formatIndependentReviewPrompt', () => {
  it('accepts the frozen Independent Review source directly and includes every supplied fact', () => {
    const prompt = formatIndependentReviewPrompt(reviewPack(), frozenSource);
    expect(prompt).not.toBeNull();
    const text = prompt!;

    expect(text).toContain('策略包：dual-lens-peer-review · 双面独立审稿（文本 + 图表）');
    expect(text).toContain('你是未参与本次提交实现的独立审查者');
    expect(text).toContain('你不接受或返修源任务');
    expect(text).toContain('原团队、预算、审批与控制模式保持不变');

    expect(text).toContain('源任务：task-31 · 要求 r4');
    expect(text).toContain('源提交：sub-8');
    expect(text).toContain('源运行：run-77');
    expect(text).toContain('源提交结果：completed（源提交完成）');
    expect(text).toContain('源实现实例：exec-alpha');
    expect(text).toContain('目标：验证稀疏注意力在长上下文上的准确率');
    expect(text).toContain('工作范围：只比较已记录在台账中的两组运行');
    expect(text).toContain('- 结果表');
    expect(text).toContain('- 每个指标绑定运行与材料版本');
    expect(text).toContain('完成两组运行，并保存了指标表与误差分析。');
    expect(text).toContain('- results/table.csv');
    expect(text).toContain('- 指标复核通过');
    expect(text).toContain('- 补记随机种子');
    expect(text).toContain('- 《结果表》 · 材料 v12 · 源输出 · csv');

    expect(text).toContain('## 文字面 · LLM');
    expect(text).toContain('## 图表面 · VLM');
    expect(text).toContain('推荐结论 recommendation：accept（建议接受）；needs_evidence（建议补充证据）；rework（建议返修）');
    expect(text).toContain('发现严重性 severity：critical（阻断性缺陷，核心结论或证据不成立）');
    expect(text).toContain('- evidence：至少 1 条可核对证据');
    expect(text).toContain('无法核对的项写入缺口说明，不计作通过或失败。');
  });

  it('marks missing context explicitly instead of filling it with guesses', () => {
    const prompt = formatIndependentReviewPrompt(reviewPack(), { task_id: 'task-only' });
    expect(prompt).not.toBeNull();
    const text = prompt!;

    expect(text).toContain('源任务：task-only · 要求 未提供');
    expect(text).toContain('源提交：未提供');
    expect(text).toContain('源运行：未提供');
    expect(text).toContain('源实现实例：未提供');
    expect(text).toContain('目标：未提供');
    expect(text).toContain('交付物：\n- 未登记');
    expect(text).toContain('固定材料\n- 未登记');
    expect(text).toContain('标记「未提供」或「未登记」的上下文没有可用依据');

    // No invented evidence, metric, citation, or pass/fail verdict enters the prompt.
    expect(text).not.toMatch(/\d+\.\d+%/);
    expect(text).not.toContain('通过审查');
    expect(text).not.toContain('未发现问题');
  });

  it('falls back to recorded material references when display details are absent', () => {
    const prompt = formatIndependentReviewPrompt(reviewPack(), {
      task_id: 'task-2',
      materials: [{ material_id: 'mat-2', version: 'v7' }],
    });

    expect(prompt).toContain('- material_id mat-2 · 材料 v7');
    expect(prompt).not.toContain('《');
  });

  it('is deterministic and does not mutate the supplied source', () => {
    const context = { ...frozenSource, implementation_instances: ['exec-alpha', 'exec-alpha'] };
    const before = JSON.stringify(context);
    const first = formatIndependentReviewPrompt(reviewPack(), context);
    const second = formatIndependentReviewPrompt(reviewPack(), context);

    expect(first).toBe(second);
    expect(JSON.stringify(context)).toBe(before);
    expect(first).toContain('源实现实例：exec-alpha');
  });

  it('returns null for packs that do not define a review contract', () => {
    expect(formatIndependentReviewPrompt(getResearchStrategyPack('literature-triage')!, frozenSource)).toBeNull();
    expect(formatIndependentReviewPrompt(getResearchStrategyPack('experiment-repro-audit')!, frozenSource)).toBeNull();
  });
});
