import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  ApiClient,
  type CuratedSkillRecord,
  type CuratedSkillRevisionContent,
  type ResearchCuratedSkillItem,
  type ResearchCuratedSkillsResponse,
} from '../api';
import { error, json } from '../test/fixtures';
import CuratedResearchCatalog from './CuratedResearchCatalog';
import ResourceLibrary from './ResourceLibrary';

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const VALID_SHA = 'a'.repeat(64);
const ALT_SHA = 'b'.repeat(64);

const SAMPLE_CATALOG_ITEMS: ResearchCuratedSkillItem[] = [
  {
    id: 'ccfa-skills',
    name: 'CCFA-Skills',
    category: 'paper_writing',
    spdx_license: 'MIT',
    source_repo: 'https://github.com/example/CCFA-Skills',
    source_path: 'skills/ccfa/SKILL.md',
    summary: 'CCF-A 顶会论文结构梳理与实验叙述技能包。',
    tags: ['latex', 'writing', 'conference'],
    excluded_subpaths: ['ECOOP/2027 (LPPL-1.3c)'],
    verified_audit_date: '2026-11-28',
  },
  {
    id: 'prismlab-dual-review-pack',
    name: 'Dual Review Pack',
    category: 'peer_review',
    spdx_license: 'MIT',
    source_repo: 'prismlab/builtin',
    source_path: 'resources/research/prismlab-dual-review-pack/SKILL.md',
    summary: '方法论与证据链双盲自建审稿核查包。',
    tags: ['review', 'claims', 'methodology'],
    excluded_subpaths: [],
    verified_audit_date: '2026-11-28',
  },
  {
    id: 'lit-synthesis-mit',
    name: 'Literature Synthesis',
    category: 'literature',
    spdx_license: 'MIT',
    source_repo: 'https://github.com/example/research-skills',
    source_path: 'literature/SKILL.md',
    summary: '跨篇文献主题聚类与引用追踪模板。',
    tags: ['literature', 'citations'],
    excluded_subpaths: [],
    verified_audit_date: '2026-11-28',
  },
  {
    id: 'ablation-planner-mit',
    name: 'Ablation Experiment Designer',
    category: 'experiment_design',
    spdx_license: 'MIT',
    source_repo: 'https://github.com/example/research-skills',
    source_path: 'experiment/SKILL.md',
    summary: '对照组、随机种子与超参正交实验矩阵规划。',
    tags: ['ablation', 'seeds'],
    excluded_subpaths: [],
    verified_audit_date: '2026-11-28',
  },
  {
    id: 'figure-audit-mit',
    name: 'Scientific Figure & Table Check',
    category: 'data_and_figures',
    spdx_license: 'MIT',
    source_repo: 'https://github.com/example/research-skills',
    source_path: 'figures/SKILL.md',
    summary: '误差棒、统计显著性与图表数值一致性校核。',
    tags: ['plots', 'stats'],
    excluded_subpaths: [],
    verified_audit_date: '2026-11-28',
  },
  {
    id: 'repro-env-lock-mit',
    name: 'Reproducibility Env Lock',
    category: 'reproducibility',
    spdx_license: 'MIT',
    source_repo: 'https://github.com/example/research-skills',
    source_path: 'repro/env/SKILL.md',
    summary: '记录依赖锁版本、数据校验码与确定性运行脚本。',
    tags: ['repro', 'checksum'],
    excluded_subpaths: [],
    verified_audit_date: '2026-11-28',
  },
  {
    id: 'claim-evidence-trace-mit',
    name: 'Claim-to-Evidence Tracer',
    category: 'peer_review',
    spdx_license: 'MIT',
    source_repo: 'https://github.com/example/research-skills',
    source_path: 'review/tracer/SKILL.md',
    summary: '逐句核对论文结论与实验日志、消融表格的对应关系。',
    tags: ['audit', 'evidence'],
    excluded_subpaths: [],
    verified_audit_date: '2026-11-28',
  },
  {
    id: 'dataset-card-mit',
    name: 'Dataset Card & Split Spec',
    category: 'data_and_figures',
    spdx_license: 'MIT',
    source_repo: 'https://github.com/example/research-skills',
    source_path: 'data/card/SKILL.md',
    summary: '标准化数据集来源、切分边界与泄漏检查清单。',
    tags: ['dataset', 'splits'],
    excluded_subpaths: [],
    verified_audit_date: '2026-11-28',
  },
  {
    id: 'artifact-eval-mit',
    name: 'Artifact Evaluation Checklist',
    category: 'reproducibility',
    spdx_license: 'MIT',
    source_repo: 'https://github.com/example/research-skills',
    source_path: 'repro/artifact/SKILL.md',
    summary: '顶会 Artifact Evaluation 一键复现验证脚本规范。',
    tags: ['artifact', 'ae'],
    excluded_subpaths: [],
    verified_audit_date: '2026-11-28',
  },
];

function createCuratedBackend() {
  const initialActive: CuratedSkillRecord = {
    format_version: 1,
    generation: 2,
    skill_id: 'literature-review-pack',
    current_revision: 2,
    status: { status: 'active' },
    revisions: [
      {
        revision: 1,
        sha256: ALT_SHA,
        created_at_ms: 1_795_400_000_000,
        actor: 'researcher',
        summary: '初版文献梳理技能',
        content_bytes: 128,
        spdx_license: 'MIT',
        origin_run_id: null,
      },
      {
        revision: 2,
        sha256: VALID_SHA,
        created_at_ms: 1_795_478_400_000,
        actor: 'researcher',
        summary: '补充双盲引文核查条款',
        content_bytes: 256,
        spdx_license: 'MIT',
        origin_run_id: 'run-42',
      },
    ],
    status_history: [
      { event: 'registered', at_ms: 1_795_400_000_000, actor: 'researcher' },
      { event: 'revised', at_ms: 1_795_478_400_000, actor: 'researcher', revision: 2 },
    ],
  };

  const state = {
    catalog: SAMPLE_CATALOG_ITEMS,
    skills: [initialActive] as CuratedSkillRecord[],
    catalogQueries: [] as Array<{ category: string | null; q: string | null }>,
    curatorRequests: [] as Array<{ method: string; path: string; body?: unknown }>,
  };

  const transport = vi.fn<typeof fetch>(async (input, init) => {
    const url = new URL(String(input), 'http://localhost');
    const method = init?.method ?? 'GET';
    const parsedBody = init?.body ? JSON.parse(String(init.body)) : undefined;

    if (url.pathname === '/api/v1/research/curated-skills' && method === 'GET') {
      const category = url.searchParams.get('category');
      const q = url.searchParams.get('q');
      state.catalogQueries.push({ category, q });
      const needle = (q ?? '').trim().toLowerCase();
      const filtered = state.catalog.filter(item => {
        if (category && item.category !== category) return false;
        if (!needle) return true;
        return (
          item.name.toLowerCase().includes(needle)
          || item.summary.toLowerCase().includes(needle)
          || item.tags.some(tag => tag.toLowerCase().includes(needle))
        );
      });
      const payload: ResearchCuratedSkillsResponse = {
        audit_policy: 'spdx_permissive_only',
        count: filtered.length,
        items: filtered,
      };
      return json(payload);
    }

    if (url.pathname.endsWith('/skills/curated') && method === 'GET') {
      const includeArchived = url.searchParams.get('include_archived') === 'true';
      state.curatorRequests.push({ method, path: `${url.pathname}${url.search}` });
      return json(
        state.skills.filter(item => includeArchived || item.status.status === 'active'),
      );
    }

    if (/\/skills\/curated\/[^/]+\/revisions\/\d+$/.test(url.pathname) && method === 'GET') {
      const segments = url.pathname.split('/');
      const rev = Number(segments.at(-1));
      const skillId = decodeURIComponent(segments.at(-3) ?? '');
      state.curatorRequests.push({ method, path: url.pathname });
      const content: CuratedSkillRevisionContent = {
        skill_id: skillId,
        revision: rev,
        sha256: VALID_SHA,
        content: '# Literature Review Pack\nVerify every primary source and exclude unverified citations.\n',
      };
      return json(content);
    }

    if (/\/skills\/curated\/[^/]+\/archive$/.test(url.pathname) && method === 'POST') {
      const skillId = decodeURIComponent(url.pathname.split('/').at(-2) ?? '');
      state.curatorRequests.push({ method, path: url.pathname, body: parsedBody });
      state.skills = state.skills.map(item =>
        item.skill_id === skillId
          ? {
              ...item,
              generation: item.generation + 1,
              status: {
                status: 'archived',
                archived_at_ms: 1_795_500_000_000,
                reason: String(parsedBody?.reason ?? ''),
                archived_by: String(parsedBody?.actor ?? 'researcher'),
              },
              status_history: [
                ...item.status_history,
                {
                  event: 'archived',
                  archived_at_ms: 1_795_500_000_000,
                  reason: String(parsedBody?.reason ?? ''),
                  archived_by: String(parsedBody?.actor ?? 'researcher'),
                },
              ],
            }
          : item,
      );
      return json(state.skills.find(item => item.skill_id === skillId));
    }

    if (/\/skills\/curated\/[^/]+\/restore$/.test(url.pathname) && method === 'POST') {
      const skillId = decodeURIComponent(url.pathname.split('/').at(-2) ?? '');
      state.curatorRequests.push({ method, path: url.pathname, body: parsedBody });
      state.skills = state.skills.map(item =>
        item.skill_id === skillId
          ? {
              ...item,
              generation: item.generation + 1,
              status: { status: 'active' },
              status_history: [
                ...item.status_history,
                {
                  event: 'restored',
                  restored_at_ms: 1_795_510_000_000,
                  restored_by: String(parsedBody?.actor ?? 'researcher'),
                },
              ],
            }
          : item,
      );
      return json(state.skills.find(item => item.skill_id === skillId));
    }

    if (url.pathname === '/api/v1/agent-config/resources' && method === 'GET') {
      return json({ items: [] });
    }
    if (url.pathname === '/api/v1/agent-config/resources/builtin' && method === 'GET') {
      return json({ skills: [], mcp: [], routing: { mcp_allowed: [], skills_off: [], native_mcp_on_demand: true } });
    }
    if (url.pathname === '/api/v1/agent-config/resources/routing' && method === 'GET') {
      return json({ mcp_allowed: [], skills_off: [], native_mcp_on_demand: true });
    }
    if (url.pathname === '/api/v1/agent-config/resources/local' && method === 'GET') {
      return json({ items: [], notices: [], checked_sources: [] });
    }

    return error('not_found', 404);
  });

  const api = new ApiClient('wave2-token', transport);
  return { api, state, transport };
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1000);
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(800);
  Object.defineProperty(HTMLElement.prototype, 'scrollTo', { configurable: true, writable: true, value: vi.fn() });
  Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', { configurable: true, writable: true, value: vi.fn() });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('CuratedResearchCatalog (Wave 2 Slice E: C5-3 & C5-2)', () => {
  it('renders 9 SPDX-audited MIT research skills, dual-review pack badge, excluded_subpaths notice, and filters by category and keyword', async () => {
    const user = userEvent.setup();
    const { api, state } = createCuratedBackend();

    const { container } = render(<CuratedResearchCatalog api={api} connected />);

    const catalogList = await screen.findByRole('list', { name: '精选科研技能列表' });
    expect(catalogList.querySelectorAll(':scope > li')).toHaveLength(9);
    expect(screen.getByText('9 项')).toBeVisible();
    expect(screen.getByText('SPDX 宽松许可审计')).toBeVisible();
    expect(screen.getByText('自建双审包')).toBeVisible();
    expect(screen.getAllByText('SPDX: MIT')).toHaveLength(9);

    const ccfaCard = screen.getByText('CCFA-Skills').closest('li')!;
    const excludedNote = within(ccfaCard).getByRole('note', { name: '已排除的非兼容子路径' });
    expect(excludedNote).toHaveTextContent('ECOOP/2027 (LPPL-1.3c)');

    // Category capsule filtering hits backend with category param.
    const filterGroup = screen.getByRole('group', { name: '科研技能分类筛选' });
    await user.click(within(filterGroup).getByRole('button', { name: '同行评审' }));
    await waitFor(() => expect(within(screen.getByRole('list', { name: '精选科研技能列表' })).getAllByRole('listitem')).toHaveLength(2));
    expect(screen.getByText('Dual Review Pack')).toBeVisible();
    expect(screen.getByText('Claim-to-Evidence Tracer')).toBeVisible();

    // Keyword filtering combines cleanly with category.
    await user.type(screen.getByLabelText('搜索科研精选技能'), 'methodology');
    await waitFor(() => expect(within(screen.getByRole('list', { name: '精选科研技能列表' })).getAllByRole('listitem')).toHaveLength(1));
    expect(state.catalogQueries.at(-1)).toEqual({ category: 'peer_review', q: 'methodology' });

    await user.click(within(filterGroup).getByRole('button', { name: '全部' }));
    await user.click(screen.getByRole('button', { name: '清空科研精选搜索' }));
    await waitFor(() => expect(screen.getByRole('list', { name: '精选科研技能列表' }).querySelectorAll(':scope > li')).toHaveLength(9));

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('degrades gracefully when researchCuratedSkills / listCuratedSkills are missing on older ApiClient mocks', () => {
    const legacyApi = {} as ApiClient;
    render(<CuratedResearchCatalog api={legacyApi} projectId="proj-legacy" connected />);

    expect(screen.getByRole('status')).toHaveTextContent(/尚未提供科研精选目录接口/);
    expect(screen.queryByRole('region', { name: '项目级 Skill Curator' })).not.toBeInTheDocument();
  });

  it('supports project Skill Curator archive (preserving revisions, zero hard delete), revision preview with SHA-256 check, show-archived toggle, and restore', async () => {
    const user = userEvent.setup();
    const { api, state } = createCuratedBackend();

    const { container } = render(<CuratedResearchCatalog api={api} projectId="proj-1" connected />);

    const curatorSection = await screen.findByRole('region', { name: '项目级 Skill Curator' });
    const list = within(curatorSection).getByRole('list', { name: '项目托管技能列表' });
    expect(within(list).getByText('literature-review-pack')).toBeVisible();
    expect(within(list).getByText('活跃中')).toBeVisible();
    expect(within(list).getByText('v2 · 共 2 个修订')).toBeVisible();
    expect(within(list).getByText(`SHA-256 完整 (${VALID_SHA.slice(0, 12)}…)`)).toBeVisible();

    // Never offer hard-delete actions in Skill Curator.
    expect(within(curatorSection).queryByRole('button', { name: /删除|移除|销毁/ })).not.toBeInTheDocument();

    // Preview revision content + SHA-256 verification.
    await user.click(within(curatorSection).getByRole('button', { name: '查看修订' }));
    const revDialog = await screen.findByRole('dialog');
    expect(await within(revDialog).findByText(`SHA-256 校验一致：${VALID_SHA}`)).toBeVisible();
    expect(within(revDialog).getByText(/Verify every primary source/)).toBeVisible();
    await user.click(within(revDialog).getByRole('button', { name: '关闭' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());

    // Archive flow requires a reason and clearly states revisions are retained.
    await user.click(within(curatorSection).getByRole('button', { name: '归档' }));
    const archiveDialog = await screen.findByRole('dialog');
    expect(within(archiveDialog).getByRole('status')).toHaveTextContent('归档保留全部历史修订');

    await user.click(within(archiveDialog).getByRole('button', { name: '确认归档' }));
    expect(within(archiveDialog).getByRole('alert')).toHaveTextContent('请填写归档理由');

    await user.type(within(archiveDialog).getByLabelText('归档理由'), '已被双盲审稿版替代');
    await user.click(within(archiveDialog).getByRole('button', { name: '确认归档' }));

    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(state.curatorRequests.some(req => req.path.endsWith('/skills/curated/literature-review-pack/archive'))).toBe(true);
    expect(within(curatorSection).getByText('当前项目没有活跃的托管 Skill')).toBeVisible();

    // Enable 显示已归档 to view archived skill and restore it.
    await user.click(within(curatorSection).getByRole('checkbox', { name: '显示已归档' }));
    expect(await within(curatorSection).findByText('已归档')).toBeVisible();
    expect(within(curatorSection).getByText(/已被双盲审稿版替代/)).toBeVisible();

    await user.click(within(curatorSection).getByRole('button', { name: '从归档恢复' }));
    await waitFor(() => expect(within(curatorSection).getByText('活跃中')).toBeVisible());
    expect(state.curatorRequests.some(req => req.path.endsWith('/skills/curated/literature-review-pack/restore'))).toBe(true);

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('mounts cleanly under ResourceLibrary skill origin tab without firing curated fetches until activated', async () => {
    const user = userEvent.setup();
    const { api, state } = createCuratedBackend();

    render(<ResourceLibrary api={api} projectId="proj-1" connected />);

    // Default Builtin tab renders without eagerly calling curated endpoints.
    expect(state.catalogQueries).toHaveLength(0);
    expect(state.curatorRequests).toHaveLength(0);

    await user.click(screen.getByRole('button', { name: '科研精选目录' }));
    expect(await screen.findByText('SPDX 科研技能精选目录')).toBeVisible();
    expect(await screen.findByText('CCFA-Skills')).toBeVisible();
    expect(await screen.findByText('literature-review-pack')).toBeVisible();

    // Shared ResourceLibrary search input filters the curated catalog without duplicate search inputs.
    expect(screen.queryByLabelText('搜索科研精选技能')).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('搜索资源'), { target: { value: 'Ablation' } });
    await waitFor(() => expect(state.catalogQueries.at(-1)).toEqual({ category: null, q: 'Ablation' }));
    expect(screen.getByText('Ablation Experiment Designer')).toBeVisible();
  });

  it('clears archive modal, revision preview, and curator notice when projectId changes', async () => {
    const user = userEvent.setup();
    const makeSkill = (skillId: string): CuratedSkillRecord => ({
      format_version: 1,
      generation: 1,
      skill_id: skillId,
      current_revision: 1,
      status: { status: 'active' },
      revisions: [
        {
          revision: 1,
          sha256: VALID_SHA,
          created_at_ms: 1_795_478_400_000,
          actor: 'researcher',
          summary: `skill ${skillId}`,
          content_bytes: 128,
          spdx_license: 'MIT',
          origin_run_id: null,
        },
      ],
      status_history: [{ event: 'registered', at_ms: 1_795_478_400_000, actor: 'researcher' }],
    });

    const skillsByProject: Record<string, CuratedSkillRecord[]> = {
      'proj-a': [makeSkill('proj-a-skill')],
      'proj-b': [makeSkill('proj-b-skill')],
    };

    const transport = vi.fn<typeof fetch>(async (input, init) => {
      const url = new URL(String(input), 'http://localhost');
      const method = init?.method ?? 'GET';
      if (url.pathname === '/api/v1/research/curated-skills' && method === 'GET') {
        return json({ audit_policy: 'spdx_permissive_only', count: 0, items: [] });
      }
      const listMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/skills\/curated$/);
      if (listMatch && method === 'GET') {
        const pid = decodeURIComponent(listMatch[1]);
        return json(skillsByProject[pid] ?? []);
      }
      const revMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/skills\/curated\/([^/]+)\/revisions\/(\d+)$/);
      if (revMatch && method === 'GET') {
        return json({
          skill_id: decodeURIComponent(revMatch[2]),
          revision: Number(revMatch[3]),
          sha256: VALID_SHA,
          content: `# ${decodeURIComponent(revMatch[2])} body`,
        });
      }
      return error('not_found', 404);
    });

    const api = new ApiClient('wave2-token', transport);
    const { rerender } = render(<CuratedResearchCatalog api={api} projectId="proj-a" connected />);

    const curatorSection = await screen.findByRole('region', { name: '项目级 Skill Curator' });
    expect(await within(curatorSection).findByText('proj-a-skill')).toBeVisible();

    // Open revision preview in proj-a, then switch to proj-b -> preview closes immediately.
    await user.click(within(curatorSection).getByRole('button', { name: '查看修订' }));
    expect(await screen.findByRole('dialog')).toBeVisible();
    expect(await screen.findByText(/# proj-a-skill body/)).toBeVisible();

    rerender(<CuratedResearchCatalog api={api} projectId="proj-b" connected />);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(await within(curatorSection).findByText('proj-b-skill')).toBeVisible();

    // Open archive modal with validation error in proj-b, then switch to proj-a -> modal & error reset.
    await user.click(within(curatorSection).getByRole('button', { name: '归档' }));
    const archiveDialog = await screen.findByRole('dialog');
    await user.click(within(archiveDialog).getByRole('button', { name: '确认归档' }));
    expect(within(archiveDialog).getByRole('alert')).toHaveTextContent('请填写归档理由');

    rerender(<CuratedResearchCatalog api={api} projectId="proj-a" connected />);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(await within(curatorSection).findByText('proj-a-skill')).toBeVisible();
  });

  it('ignores stale post-await archive, restore, and revision preview completions after projectId switch', async () => {
    const user = userEvent.setup();
    const proj1Active: CuratedSkillRecord = {
      format_version: 1,
      generation: 1,
      skill_id: 'proj1-skill',
      current_revision: 1,
      status: { status: 'active' },
      revisions: [
        {
          revision: 1,
          sha256: VALID_SHA,
          created_at_ms: 1_795_478_400_000,
          actor: 'researcher',
          summary: 'proj1 active skill',
          content_bytes: 120,
          spdx_license: 'MIT',
          origin_run_id: null,
        },
      ],
      status_history: [{ event: 'registered', at_ms: 1_795_478_400_000, actor: 'researcher' }],
    };
    const proj1Archived: CuratedSkillRecord = {
      format_version: 1,
      generation: 2,
      skill_id: 'proj1-archived',
      current_revision: 1,
      status: {
        status: 'archived',
        archived_at_ms: 1_795_500_000_000,
        reason: 'old method',
        archived_by: 'researcher',
      },
      revisions: [
        {
          revision: 1,
          sha256: ALT_SHA,
          created_at_ms: 1_795_400_000_000,
          actor: 'researcher',
          summary: 'proj1 archived skill',
          content_bytes: 96,
          spdx_license: 'MIT',
          origin_run_id: null,
        },
      ],
      status_history: [{ event: 'registered', at_ms: 1_795_400_000_000, actor: 'researcher' }],
    };
    const proj2Active: CuratedSkillRecord = {
      format_version: 1,
      generation: 1,
      skill_id: 'proj2-skill',
      current_revision: 1,
      status: { status: 'active' },
      revisions: [
        {
          revision: 1,
          sha256: VALID_SHA,
          created_at_ms: 1_795_478_400_000,
          actor: 'researcher',
          summary: 'proj2 active skill',
          content_bytes: 120,
          spdx_license: 'MIT',
          origin_run_id: null,
        },
      ],
      status_history: [{ event: 'registered', at_ms: 1_795_478_400_000, actor: 'researcher' }],
    };

    let resolveArchive!: (res: Response) => void;
    let resolveRestore!: (res: Response) => void;
    let resolveRevision!: (res: Response) => void;
    const deferredArchive = new Promise<Response>(resolve => { resolveArchive = resolve; });
    const deferredRestore = new Promise<Response>(resolve => { resolveRestore = resolve; });
    const deferredRevision = new Promise<Response>(resolve => { resolveRevision = resolve; });

    const transport = vi.fn<typeof fetch>(async (input, init) => {
      const url = new URL(String(input), 'http://localhost');
      const method = init?.method ?? 'GET';
      if (url.pathname === '/api/v1/research/curated-skills' && method === 'GET') {
        return json({ audit_policy: 'spdx_permissive_only', count: 0, items: [] });
      }
      if (url.pathname === '/api/v1/projects/proj-1/skills/curated' && method === 'GET') {
        const includeArchived = url.searchParams.get('include_archived') === 'true';
        return json(includeArchived ? [proj1Active, proj1Archived] : [proj1Active]);
      }
      if (url.pathname === '/api/v1/projects/proj-2/skills/curated' && method === 'GET') {
        return json([proj2Active]);
      }
      if (url.pathname === '/api/v1/projects/proj-1/skills/curated/proj1-skill/archive' && method === 'POST') {
        return deferredArchive;
      }
      if (url.pathname === '/api/v1/projects/proj-1/skills/curated/proj1-archived/restore' && method === 'POST') {
        return deferredRestore;
      }
      if (url.pathname === '/api/v1/projects/proj-1/skills/curated/proj1-skill/revisions/1' && method === 'GET') {
        return deferredRevision;
      }
      return error('not_found', 404);
    });

    const api = new ApiClient('wave2-token', transport);
    const { rerender } = render(<CuratedResearchCatalog api={api} projectId="proj-1" connected />);

    const curatorSection = await screen.findByRole('region', { name: '项目级 Skill Curator' });
    expect(await within(curatorSection).findByText('proj1-skill')).toBeVisible();

    // 1. Start in-flight archive in proj-1, then switch to proj-2 before it resolves.
    await user.click(within(curatorSection).getByRole('button', { name: '归档' }));
    const archiveDialog = await screen.findByRole('dialog');
    await user.type(within(archiveDialog).getByLabelText('归档理由'), 'replaced in proj-1');
    await user.click(within(archiveDialog).getByRole('button', { name: '确认归档' }));

    rerender(<CuratedResearchCatalog api={api} projectId="proj-2" connected />);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(await within(curatorSection).findByText('proj2-skill')).toBeVisible();
    expect(within(curatorSection).getByRole('button', { name: '归档' })).not.toBeDisabled();

    // Resolve stale proj-1 archive response; proj-2 must not show stale notice or lose proj2-skill.
    resolveArchive(json({
      ...proj1Active,
      generation: 2,
      status: {
        status: 'archived',
        archived_at_ms: 1_795_510_000_000,
        reason: 'replaced in proj-1',
        archived_by: 'researcher',
      },
    }));
    await new Promise(resolve => window.setTimeout(resolve, 25));
    expect(within(curatorSection).getByText('proj2-skill')).toBeVisible();
    expect(within(curatorSection).queryByText(/proj1-skill/)).not.toBeInTheDocument();
    expect(within(curatorSection).queryByRole('status')).not.toBeInTheDocument();

    // 2. Switch back to proj-1, start in-flight revision preview & restore, then switch to proj-2.
    rerender(<CuratedResearchCatalog api={api} projectId="proj-1" connected />);
    expect(await within(curatorSection).findByText('proj1-skill')).toBeVisible();

    await user.click(within(curatorSection).getByRole('checkbox', { name: '显示已归档' }));
    expect(await within(curatorSection).findByText('proj1-archived')).toBeVisible();

    await user.click(within(curatorSection).getByRole('button', { name: '从归档恢复' }));
    const proj1Row = within(curatorSection).getByText('proj1-skill').closest('li')!;
    await user.click(within(proj1Row).getByRole('button', { name: '查看修订' }));
    expect(await screen.findByRole('dialog')).toBeVisible();

    rerender(<CuratedResearchCatalog api={api} projectId="proj-2" connected />);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(await within(curatorSection).findByText('proj2-skill')).toBeVisible();

    // Resolve stale proj-1 revision + restore responses after switching to proj-2.
    resolveRevision(json({
      skill_id: 'proj1-skill',
      revision: 1,
      sha256: VALID_SHA,
      content: '# Stale proj-1 revision content',
    }));
    resolveRestore(json({
      ...proj1Archived,
      generation: 3,
      status: { status: 'active' },
    }));
    await new Promise(resolve => window.setTimeout(resolve, 25));

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.queryByText(/Stale proj-1 revision content/)).not.toBeInTheDocument();
    expect(within(curatorSection).getByText('proj2-skill')).toBeVisible();
    expect(within(curatorSection).queryByText(/proj1-archived/)).not.toBeInTheDocument();
    expect(within(curatorSection).queryByRole('status')).not.toBeInTheDocument();
  });

  it('enforces strict CSP, token-only CSS, font-weight <= 500, hover guard, and Blink scrollbar guard', () => {
    const tsx = readFileSync(resolve(TEST_DIR, 'CuratedResearchCatalog.tsx'), 'utf8');
    const css = readFileSync(resolve(TEST_DIR, 'resources.css'), 'utf8');
    const sliceStart = css.indexOf('/* Wave 2 (C5-3 / C5-2)');
    expect(sliceStart).toBeGreaterThan(-1);
    const wave2Css = css.slice(sliceStart);

    expect(tsx).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=/);
    expect(tsx).not.toMatch(/<style[\s>]/i);
    expect(tsx).not.toMatch(/\.css['"]/);

    expect(wave2Css).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(wave2Css).not.toMatch(/\brgba?\s*\(/i);
    expect(wave2Css).not.toMatch(/font-weight\s*:\s*(?:[6-9]00|bold|semibold)/i);
    expect(wave2Css).toContain('@media (hover: hover)');
    expect(wave2Css).toContain('@supports not selector(::-webkit-scrollbar)');
  });
});
