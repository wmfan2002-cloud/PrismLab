import type { MaterialRef } from '../materials/types';

/**
 * Optional research strategy templates. Nothing in this module runs on its own or belongs to the collaboration
 * kernel: a pack only adds instructions when a user selects it for a task, and the task keeps its existing team,
 * budget, approvals and control mode. `dual-lens-peer-review` formats a prompt for the existing Independent Review
 * stage; it never accepts, reworks or dispatches work itself.
 */

export type ResearchStrategyPackId =
  | 'literature-triage'
  | 'experiment-repro-audit'
  | 'dual-lens-peer-review';

export type ResearchSkillDefinition = {
  id: string;
  title: string;
  /** What this skill contributes when the pack is applied to a task. */
  purpose: string;
  /** Context the skill needs; absent inputs are recorded as gaps, never guessed. */
  inputs: readonly string[];
};

export type ReviewLens = {
  id: 'textual' | 'visual';
  title: string;
  focus: string;
  checks: readonly string[];
  /** What the reviewer records when this lens cannot be exercised for this submission. */
  whenUnavailable: string;
};

export type IndependentReviewRecommendation = 'accept' | 'needs_evidence' | 'rework';
export type IndependentReviewSeverity = 'critical' | 'major' | 'minor' | 'info';

export type ResearchStrategyPack = {
  id: ResearchStrategyPackId;
  title: string;
  summary: string;
  /** The situation that makes this pack useful. It is a suggestion, not a mandatory workflow step. */
  useWhen: string;
  skills: readonly ResearchSkillDefinition[];
  guardrails: readonly string[];
  /** Present only for packs that can drive the existing Independent Review stage. */
  review?: {
    lenses: readonly ReviewLens[];
    contract: {
      recommendations: readonly { value: IndependentReviewRecommendation; meaning: string }[];
      severities: readonly { value: IndependentReviewSeverity; meaning: string }[];
      findingFields: readonly { name: string; meaning: string }[];
    };
  };
};

const LITERATURE_TRIAGE: ResearchStrategyPack = {
  id: 'literature-triage',
  title: '文献筛查与引用证据',
  summary: '把检索范围、纳入与排除标准、逐条引用和证据缺口整理成可复核的调研产物。',
  useWhen: '需要建立相关工作对比、证据表或引用链，且结论必须能回到实际读过的来源时。',
  skills: [
    {
      id: 'scope-and-sources',
      title: '确定检索范围',
      purpose: '写清研究问题、检索词、来源范围与时间窗，并记录实际使用的数据库、仓库和检索日期。',
      inputs: ['研究问题', '现有材料与引用要求'],
    },
    {
      id: 'citation-evidence-table',
      title: '引用证据表',
      purpose: '让每条主张对应来源标识、版本、页码或章节与原文摘录；只读到摘要时单独标注证据层级。',
      inputs: ['待支撑的主张', '可访问的来源'],
    },
    {
      id: 'conflict-and-gap-check',
      title: '冲突与缺口核对',
      purpose: '并列记录相互矛盾的结论、无法获取的全文和尚未回答的问题，不合并成单一结论。',
      inputs: ['已整理的来源', '已知限制'],
    },
  ],
  guardrails: [
    '引用必须能回到实际读取的来源、版本与位置；作者、年份、DOI 和引文不得凭记忆补写。',
    '只读到摘要、二手转述或搜索片段时明确标注，不能当作全文证据。',
    '检索不到或无法访问的来源记为缺口，不用相似文献替代。',
  ],
};

const EXPERIMENT_REPRO_AUDIT: ResearchStrategyPack = {
  id: 'experiment-repro-audit',
  title: '实验复现与指标核对',
  summary: '把每个记录指标绑定到确切运行、任务修订与材料版本，并对照单位、统计口径和复现条件。',
  useWhen: '需要比较多次运行或材料版本的指标，核对复现条件，或为实验台账补充证据链时。',
  skills: [
    {
      id: 'provenance-chain',
      title: '来源链绑定',
      purpose: '把一个指标绑定到准确的 Run、Task 修订、材料版本与环境摘要；缺失字段保持为空并标注。',
      inputs: ['实验运行记录', '材料版本', '环境说明'],
    },
    {
      id: 'metric-delta-review',
      title: '指标差异核对',
      purpose: '在单位与统计口径一致时比较记录值，保留原始值、差值与指标高优方向声明，不重新计算未记录的结果。',
      inputs: ['各版本指标原文', '单位与统计口径', 'higherIsBetter 声明'],
    },
    {
      id: 'repro-gap-report',
      title: '复现缺口报告',
      purpose: '列出复现所需但尚未记录的条件，例如随机种子、依赖版本、硬件和运行参数。',
      inputs: ['运行环境', '实验协议'],
    },
  ],
  guardrails: [
    '只使用已记录的值与来源；缺测、失败或未记录项如实保留，不插值、不重算。',
    '比较前核对单位与统计口径；不一致时并列展示，不合并成单一排名。',
    '指标优劣方向以记录中明确声明的 higherIsBetter 为准，未声明时不推断。',
  ],
};

const DUAL_LENS_PEER_REVIEW: ResearchStrategyPack = {
  id: 'dual-lens-peer-review',
  title: '双面独立审稿（文本 + 图表）',
  summary: '为现有独立审查阶段提供文字面与图表面两条视角，输出带证据、严重性和建议的意见。',
  useWhen: '源任务已提交，且用户已为这次提交指定未参与实现的独立审查者时。',
  skills: [
    {
      id: 'independent-textual-review',
      title: '文字面审查',
      purpose: '核对目标、完成标准、主张、方法、结果与引文是否相互支持。',
      inputs: ['冻结的源提交', '完整要求与完成标准', '固定材料版本'],
    },
    {
      id: 'figure-visual-review',
      title: '图表面审查',
      purpose: '核对图件的坐标轴、单位、图例、图注及其与正文和表格的一致性。',
      inputs: ['图件或其确切材料版本', '图注与正文', '支持图像输入的运行时'],
    },
    {
      id: 'evidence-finding-report',
      title: '证据化发现报告',
      purpose: '按严重性列出问题，每条给出可核对证据与可执行建议。',
      inputs: ['上述审查记录', '源提交与材料引用'],
    },
  ],
  guardrails: [
    '只针对冻结的源提交与材料版本审查；可变工作区文件不能替代固定证据。',
    '每条发现必须给出证据与严重性；缺少上下文时标注缺口，不臆测图件、指标或引文。',
    '审查者提出的建议不改变源任务的验收决定、团队、预算、审批与控制模式。',
  ],
  review: {
    lenses: [
      {
        id: 'textual',
        title: '文字面 · LLM',
        focus: '目标、方法、结果、主张与引文之间是否相互支持。',
        checks: [
          '目标与完成标准：提交是否逐条覆盖，未覆盖项是否有明确说明。',
          '主张与证据：正文结论能否回到提交中的检查、产物或材料版本。',
          '方法与结果：设置、数据、统计口径与结论一致；不把相关性写成因果。',
          '引文：引用可核对到已提供的来源或明确材料版本；不补写缺失的 DOI、页码或引文。',
          '复现信息：种子、依赖、环境与运行身份是否足以复现关键结果。',
        ],
        whenUnavailable: '文字材料不完整时，记录缺哪一份材料版本，不根据标题或摘要推测正文内容。',
      },
      {
        id: 'visual',
        title: '图表面 · VLM',
        focus: '图件与表格实际呈现的内容，以及它们与正文、单位和数据的一致性。',
        checks: [
          '坐标轴、单位、图例与刻度是否完整，并与正文表述一致。',
          '图中数值与趋势是否与表格或正文一致；不根据像素反推未标注的精确值。',
          '图注与图形对象是否对应；多面板编号、颜色与标注是否可追踪。',
          '可读性：字号、对比度、色盲友好程度与缩略图下的辨识度。',
          '只描述画面中可见的内容；不对数据篡改、实验真实性或不可见原图下结论。',
        ],
        whenUnavailable: '当前模型或运行时不能读取图件，或提交未提供图件时，记录“未能核对图表面”及缺少的材料版本，不用文字描述代替图像证据。',
      },
    ],
    contract: {
      recommendations: [
        { value: 'accept', meaning: '建议接受' },
        { value: 'needs_evidence', meaning: '建议补充证据' },
        { value: 'rework', meaning: '建议返修' },
      ],
      severities: [
        { value: 'critical', meaning: '阻断性缺陷，核心结论或证据不成立' },
        { value: 'major', meaning: '影响主要结论或可复现性' },
        { value: 'minor', meaning: '局部表述、标注或格式问题' },
        { value: 'info', meaning: '说明性观察，不影响结论' },
      ],
      findingFields: [
        { name: 'severity', meaning: '取上述严重性等级之一。' },
        { name: 'issue', meaning: '一句话说明具体问题。' },
        { name: 'evidence', meaning: '至少 1 条可核对证据，指向本提示中已提供的提交字段、检查记录或材料版本。' },
        { name: 'suggestion', meaning: '可执行的修订建议，不代替源任务决定是否采纳。' },
      ],
    },
  },
};

/** The optional registry. Callers choose a pack explicitly; no kernel path reads it by default. */
export const OPTIONAL_RESEARCH_STRATEGY_PACKS: readonly ResearchStrategyPack[] = Object.freeze([
  LITERATURE_TRIAGE,
  EXPERIMENT_REPRO_AUDIT,
  DUAL_LENS_PEER_REVIEW,
]);

export function getResearchStrategyPack(id: string | null | undefined): ResearchStrategyPack | null {
  return OPTIONAL_RESEARCH_STRATEGY_PACKS.find(pack => pack.id === id) ?? null;
}

/**
 * Structural subset of the Independent Review stage's frozen source. `IndependentReviewSource` satisfies it, so a
 * caller can pass `request.source` without a mapping layer.
 */
export type IndependentReviewPromptContext = {
  task_id?: string | null;
  revision?: number | string | null;
  submission_id?: string | null;
  run_id?: string | null;
  instance_id?: string | null;
  requirements?: {
    goal?: string | null;
    work_scope?: string | null;
    deliverables?: readonly string[] | null;
    acceptance_criteria?: readonly string[] | null;
  } | null;
  summary?: string | null;
  artifacts?: readonly string[] | null;
  checks?: readonly string[] | null;
  remaining_work?: readonly string[] | null;
  outcome?: string | null;
  materials?: readonly MaterialRef[] | null;
  material_details?: readonly {
    material?: MaterialRef | null;
    title?: string | null;
    kind?: string | null;
    use_as?: string | null;
  }[] | null;
  implementation_instances?: readonly string[] | null;
};

const MISSING_VALUE = '未提供';
const MISSING_LIST = '未登记';

function clean(value: unknown): string | null {
  if (typeof value === 'string') {
    const trimmed = value.trim();
    return trimmed ? trimmed : null;
  }
  if (typeof value === 'number' && Number.isFinite(value)) return String(value);
  return null;
}

function cleanList(values: readonly (string | null | undefined)[] | null | undefined): string[] {
  return (values ?? []).map(clean).filter((value): value is string => value !== null);
}

function field(label: string, value: unknown): string {
  return `${label}：${clean(value) ?? MISSING_VALUE}`;
}

function listBlock(label: string, values: readonly (string | null | undefined)[] | null | undefined): string[] {
  const items = cleanList(values);
  return [`${label}：`, ...(items.length ? items.map(item => `- ${item}`) : [`- ${MISSING_LIST}`])];
}

function paragraph(label: string, value: unknown): string[] {
  const text = clean(value);
  return text ? [`${label}：`, text] : [`${label}：${MISSING_VALUE}`];
}

function revisionLabel(revision: number | string | null | undefined): string {
  const value = clean(revision);
  return value === null ? MISSING_VALUE : `r${value}`;
}

function versionLabel(version: string): string {
  return /^v/i.test(version) ? version : `v${version}`;
}

function outcomeLabel(outcome: string | null | undefined): string {
  switch (clean(outcome)) {
    case 'completed': return 'completed（源提交完成）';
    case 'blocked': return 'blocked（源提交受阻）';
    case 'no_change': return 'no_change（源提交无需改动）';
    default: return clean(outcome) ?? MISSING_VALUE;
  }
}

function useAsLabel(useAs: string | null | undefined): string | null {
  switch (clean(useAs)) {
    case 'source_input': return '源输入';
    case 'source_output': return '源输出';
    default: return clean(useAs);
  }
}

function materialKey(reference: MaterialRef): string {
  return `${reference.material_id}\u0000${reference.version}`;
}

type MaterialDetail = NonNullable<IndependentReviewPromptContext['material_details']>[number];

function materialLines(context: IndependentReviewPromptContext): string[] {
  const details = (context.material_details ?? []).filter((detail): detail is MaterialDetail => !!detail);
  const byKey = new Map<string, MaterialDetail>();
  for (const detail of details) {
    if (detail.material) byKey.set(materialKey(detail.material), detail);
  }
  const refs: MaterialRef[] = context.materials?.length
    ? [...context.materials]
    : details.flatMap(detail => detail.material ? [detail.material] : []);
  if (!refs.length) return [`- ${MISSING_LIST}`];

  return refs.map(reference => {
    const detail = byKey.get(materialKey(reference));
    const title = clean(detail?.title);
    const kind = clean(detail?.kind);
    const use = useAsLabel(detail?.use_as);
    return `- ${[
      title ? `《${title}》` : `material_id ${reference.material_id}`,
      `材料 ${versionLabel(reference.version)}`,
      use,
      kind,
    ].filter(Boolean).join(' · ')}`;
  });
}

function unique(values: readonly string[]): string[] {
  return [...new Set(values)];
}

/**
 * Builds the prompt for the existing Independent Review stage. It is pure: the output depends only on the pack and
 * context, missing fields become explicit placeholders, and no claim is added beyond the supplied source.
 * Returns null for packs without a review contract instead of inventing one.
 */
export function formatIndependentReviewPrompt(
  pack: ResearchStrategyPack,
  context: IndependentReviewPromptContext,
): string | null {
  const review = pack.review;
  if (!review) return null;

  const lines: string[] = [];
  lines.push(`策略包：${pack.id} · ${pack.title}`, pack.summary, '');

  lines.push('角色与边界');
  lines.push('- 你是未参与本次提交实现的独立审查者，只审查下方冻结的源提交与固定材料版本。');
  lines.push('- 这份意见是建议性的：你不接受或返修源任务，也不派发后续任务；原团队、预算、审批与控制模式保持不变。');
  lines.push('- 标记「未提供」或「未登记」的上下文没有可用依据；不要补全、猜测或引用其他来源。');
  lines.push('');

  lines.push('审查源');
  lines.push(`源任务：${clean(context.task_id) ?? MISSING_VALUE} · 要求 ${revisionLabel(context.revision)}`);
  lines.push(field('源提交', context.submission_id));
  lines.push(field('源运行', context.run_id));
  lines.push(field('源提交结果', outcomeLabel(context.outcome)));
  const implementations = unique([
    ...cleanList(context.implementation_instances),
    ...(clean(context.instance_id) ? [clean(context.instance_id)!] : []),
  ]);
  lines.push(field('源实现实例', implementations.length ? implementations.join(' · ') : null));
  lines.push('');

  lines.push('目标与完成标准');
  lines.push(field('目标', context.requirements?.goal));
  lines.push(field('工作范围', context.requirements?.work_scope));
  lines.push(...listBlock('交付物', context.requirements?.deliverables));
  lines.push(...listBlock('完成标准', context.requirements?.acceptance_criteria));
  lines.push('');

  lines.push('源提交');
  lines.push(...paragraph('摘要', context.summary));
  lines.push(...listBlock('产物引用', context.artifacts));
  lines.push(...listBlock('检查记录', context.checks));
  lines.push(...listBlock('未完成项', context.remaining_work));
  lines.push('');

  lines.push('固定材料');
  lines.push(...materialLines(context));
  lines.push('');

  lines.push('审查视角');
  for (const lens of review.lenses) {
    lines.push(`## ${lens.title}`);
    lines.push(`焦点：${lens.focus}`);
    lines.push('检查：');
    for (const check of lens.checks) lines.push(`- ${check}`);
    lines.push(`不可用时：${lens.whenUnavailable}`);
    lines.push('');
  }

  lines.push('报告格式');
  lines.push(`推荐结论 recommendation：${review.contract.recommendations.map(item => `${item.value}（${item.meaning}）`).join('；')}`);
  lines.push(`发现严重性 severity：${review.contract.severities.map(item => `${item.value}（${item.meaning}）`).join('；')}`);
  lines.push('每条发现包含：');
  for (const finding of review.contract.findingFields) lines.push(`- ${finding.name}：${finding.meaning}`);
  lines.push('');
  lines.push('只报告下方上下文能够支持的问题；无法核对的项写入缺口说明，不计作通过或失败。');

  return lines.join('\n');
}
