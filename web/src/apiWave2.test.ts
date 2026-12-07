import { describe, expect, it, vi } from 'vitest';
import {
  ApiClient,
  type ContextManifestValidateRequest,
  type ContextManifestValidationResponse,
  type CuratedSkillRecord,
  type CuratedSkillRevisionContent,
  type OrxParseResponse,
  type ResearchCuratedSkillsResponse,
} from './api';
import { error, json } from './test/fixtures';

function sampleCuratedSkill(overrides: Partial<CuratedSkillRecord> = {}): CuratedSkillRecord {
  return {
    format_version: 1,
    generation: 1,
    skill_id: 'literature-review',
    current_revision: 1,
    status: { status: 'active' },
    revisions: [
      {
        revision: 1,
        sha256: 'a'.repeat(64),
        created_at_ms: 1_795_478_400_000,
        actor: 'researcher',
        summary: '初始研究技能',
        content_bytes: 21,
        spdx_license: 'MIT',
        origin_run_id: null,
      },
    ],
    status_history: [
      {
        event: 'registered',
        at_ms: 1_795_478_400_000,
        actor: 'researcher',
      },
    ],
    ...overrides,
  };
}

function sampleManifestRequest(): ContextManifestValidateRequest {
  return {
    manifest_version: 1,
    run_id: 'run-context-audit',
    task_id: 'task-context-audit',
    revision: 2,
    captured_at_ms: 1_795_478_400_000,
    coordinator_instance: 'coordinator',
    executor_instance: 'executor',
    team_members: [
      {
        instance_id: 'executor',
        role: 'researcher',
        display_name: 'Researcher',
        model: null,
        thinking: null,
      },
    ],
    materials: [
      {
        material_id: 'paper',
        version: 1,
        display_name: 'paper.pdf',
        content_sha256: 'b'.repeat(64),
        injected_bytes: 100,
      },
    ],
    skills: [
      {
        skill_id: 'full-skill',
        version: '1',
        delivery_mode: 'full_injected',
        reference_path: 'skills/full-skill/SKILL.md',
        core_sha256: 'c'.repeat(64),
        injected_bytes: 22,
      },
      {
        skill_id: 'reference-skill',
        version: '1',
        delivery_mode: 'on_demand_reference',
        reference_path: 'skills/reference-skill/SKILL.md',
        core_sha256: null,
        injected_bytes: 0,
      },
    ],
    mcp_servers: [
      {
        server_id: 'local-tools',
        display_name: 'Local tools',
        tools: ['search'],
        injected_bytes: 32,
      },
    ],
    total_injected_bytes: 154,
    truncated: false,
  };
}

describe('ApiClient Wave 2 (C5-2 Skill Curator & ContextManifest + C5-3 Research & ORX)', () => {
  it('calls C5-2 curated skill lifecycle & manifest validation endpoints with exact URLs and payloads', async () => {
    const skill = sampleCuratedSkill();
    const archivedSkill = sampleCuratedSkill({
      generation: 2,
      status: {
        status: 'archived',
        archived_at_ms: 1_795_478_500_000,
        reason: '当前方法已替换',
        archived_by: 'researcher',
      },
    });
    const revisionContent: CuratedSkillRevisionContent = {
      skill_id: 'lit/review?v1',
      revision: 1,
      sha256: 'a'.repeat(64),
      content: '# Review\nFirst body.\n',
    };
    const manifestReq = sampleManifestRequest();
    const manifestRes: ContextManifestValidationResponse = {
      manifest: {
        manifest_version: 1,
        run_id: manifestReq.run_id,
        task_id: manifestReq.task_id,
        revision: manifestReq.revision,
        captured_at_ms: manifestReq.captured_at_ms,
        coordinator_instance: manifestReq.coordinator_instance ?? null,
        executor_instance: manifestReq.executor_instance,
        team_members: manifestReq.team_members ?? [],
        materials: manifestReq.materials ?? [],
        skills: manifestReq.skills ?? [],
        mcp_servers: manifestReq.mcp_servers ?? [],
        total_injected_bytes: manifestReq.total_injected_bytes,
        truncated: false,
      },
      digest_sha256: 'd'.repeat(64),
      component_bytes: {
        materials_injected_bytes: 100,
        skills_injected_bytes: 22,
        mcp_injected_bytes: 32,
        total_injected_bytes: 154,
      },
      skill_deliveries: [
        { skill_id: 'full-skill', delivery_mode: 'full_injected', injected_bytes: 22 },
        { skill_id: 'reference-skill', delivery_mode: 'on_demand_reference', injected_bytes: 0 },
      ],
    };

    const transport = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(json([skill]))
      .mockResolvedValueOnce(json([skill, archivedSkill]))
      .mockResolvedValueOnce(json(skill))
      .mockResolvedValueOnce(json(archivedSkill))
      .mockResolvedValueOnce(json(skill))
      .mockResolvedValueOnce(json(revisionContent))
      .mockResolvedValueOnce(json(manifestRes));

    const api = new ApiClient('wave2-token', transport);

    const active = await api.listCuratedSkills('proj/1');
    const withArchived = await api.listCuratedSkills('proj/1', { includeArchived: true });
    const saved = await api.saveCuratedSkill('proj/1', {
      skill_id: 'literature-review',
      content: '# Review\nFirst body.\n',
      expected_revision: null,
      actor: 'researcher',
      summary: '初始研究技能',
      spdx_license: 'MIT',
      origin_run_id: null,
    });
    const archived = await api.archiveCuratedSkill('proj/1', 'lit/review?v1', {
      actor: 'researcher',
      reason: '当前方法已替换',
    });
    const restored = await api.restoreCuratedSkill('proj/1', 'lit/review?v1', {
      actor: 'researcher',
    });
    const rev = await api.readCuratedSkillRevision('proj/1', 'lit/review?v1', 1);
    const validated = await api.validateContextManifest('proj/1', manifestReq);

    expect(active).toEqual([skill]);
    expect(withArchived).toEqual([skill, archivedSkill]);
    expect(saved).toEqual(skill);
    expect(archived).toEqual(archivedSkill);
    expect(restored).toEqual(skill);
    expect(rev).toEqual(revisionContent);
    expect(validated).toEqual(manifestRes);

    expect(transport.mock.calls.map(([url, init]) => [url, init?.method])).toEqual([
      ['/api/v1/projects/proj%2F1/skills/curated', 'GET'],
      ['/api/v1/projects/proj%2F1/skills/curated?include_archived=true', 'GET'],
      ['/api/v1/projects/proj%2F1/skills/curated', 'POST'],
      ['/api/v1/projects/proj%2F1/skills/curated/lit%2Freview%3Fv1/archive', 'POST'],
      ['/api/v1/projects/proj%2F1/skills/curated/lit%2Freview%3Fv1/restore', 'POST'],
      ['/api/v1/projects/proj%2F1/skills/curated/lit%2Freview%3Fv1/revisions/1', 'GET'],
      ['/api/v1/projects/proj%2F1/context-manifest/validate', 'POST'],
    ]);

    for (const [, init] of transport.mock.calls) {
      expect(init).toMatchObject({
        headers: expect.objectContaining({ Authorization: 'Bearer wave2-token' }),
        cache: 'no-store',
        credentials: 'omit',
      });
    }
    expect(JSON.parse(String(transport.mock.calls[2][1]?.body))).toEqual({
      skill_id: 'literature-review',
      content: '# Review\nFirst body.\n',
      expected_revision: null,
      actor: 'researcher',
      summary: '初始研究技能',
      spdx_license: 'MIT',
      origin_run_id: null,
    });
    expect(JSON.parse(String(transport.mock.calls[3][1]?.body))).toEqual({
      actor: 'researcher',
      reason: '当前方法已替换',
    });
    expect(JSON.parse(String(transport.mock.calls[4][1]?.body))).toEqual({
      actor: 'researcher',
    });
    expect(JSON.parse(String(transport.mock.calls[6][1]?.body))).toEqual(manifestReq);
  });

  it('calls C5-3 research curated-skills and ORX parse endpoints with exact query params and payloads', async () => {
    const catalogRes: ResearchCuratedSkillsResponse = {
      audit_policy: 'spdx_permissive_only',
      count: 1,
      items: [
        {
          id: 'prismlab-dual-review-pack',
          name: 'Dual Review Pack',
          category: 'peer_review',
          spdx_license: 'MIT',
          source_repo: 'https://example.com/repo',
          source_path: 'skills/dual-review/SKILL.md',
          summary: 'Methodology and claims review checklist',
          tags: ['review', 'methodology'],
          excluded_subpaths: [],
          verified_audit_date: '2026-11-28',
        },
      ],
    };
    const orxRes: OrxParseResponse = {
      events_parsed: 4,
      series: {
        loss: {
          name: 'loss',
          points: [{ step: 2, value: 1.5, observed_at_ms: 1_700_000_000_000 }],
          min: 1.5,
          max: 1.5,
          latest: 1.5,
          dropped_points: 0,
        },
      },
      progress: {
        done: 2,
        total: 10,
        unit: null,
        reported_eta_sec: 90,
        estimated_eta_sec: null,
        observed_at_ms: 1_700_000_000_000,
      },
      artifacts: [
        {
          path: 'figures/loss.png',
          kind: 'figure',
          label: null,
          observed_at_ms: 1_700_000_000_000,
        },
      ],
      latest_status: {
        phase: 'training',
        note: 'started',
        observed_at_ms: 1_700_000_000_000,
      },
    };

    const transport = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(json(catalogRes))
      .mockResolvedValueOnce(json(catalogRes))
      .mockResolvedValueOnce(json(orxRes));

    const api = new ApiClient('research-tok', transport);
    const allSkills = await api.researchCuratedSkills();
    const filteredSkills = await api.researchCuratedSkills({
      category: 'peer_review',
      q: 'METHODOLOGY',
    });
    const parsed = await api.parseOrxLines({
      lines: [
        '::orx:: metric loss=1.5 step=2',
        '::orx:: progress done=2 total=10 eta_sec=90',
        '::orx:: artifact path=figures/loss.png kind=figure',
        '::orx:: status phase=training note=started',
      ],
      observed_at_ms: 1_700_000_000_000,
    });

    expect(allSkills).toEqual(catalogRes);
    expect(filteredSkills).toEqual(catalogRes);
    expect(parsed).toEqual(orxRes);

    expect(transport.mock.calls.map(([url, init]) => [url, init?.method])).toEqual([
      ['/api/v1/research/curated-skills', 'GET'],
      ['/api/v1/research/curated-skills?category=peer_review&q=METHODOLOGY', 'GET'],
      ['/api/v1/research/orx/parse', 'POST'],
    ]);
    expect(JSON.parse(String(transport.mock.calls[2][1]?.body))).toEqual({
      lines: [
        '::orx:: metric loss=1.5 step=2',
        '::orx:: progress done=2 total=10 eta_sec=90',
        '::orx:: artifact path=figures/loss.png kind=figure',
        '::orx:: status phase=training note=started',
      ],
      observed_at_ms: 1_700_000_000_000,
    });
  });

  it('exempts project-level skills/curated and context-manifest paths and global research routes on conversation-scoped ApiClient', async () => {
    const urls: string[] = [];
    const transport: typeof fetch = vi.fn(async input => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      urls.push(url);
      if (url.includes('/skills/curated') && url.endsWith('/revisions/1')) {
        return json({ skill_id: 's1', revision: 1, sha256: 'a'.repeat(64), content: '# S1' });
      }
      if (url.includes('/skills/curated') && !url.endsWith('/archive') && !url.endsWith('/restore') && urls.length === 1) {
        return json([]);
      }
      if (url.includes('/context-manifest/validate')) {
        return json({
          manifest: sampleManifestRequest(),
          digest_sha256: 'd'.repeat(64),
          component_bytes: {
            materials_injected_bytes: 100,
            skills_injected_bytes: 22,
            mcp_injected_bytes: 32,
            total_injected_bytes: 154,
          },
          skill_deliveries: [],
        });
      }
      if (url.includes('/research/curated-skills')) {
        return json({ audit_policy: 'spdx_permissive_only', count: 0, items: [] });
      }
      if (url.includes('/research/orx/parse')) {
        return json({ events_parsed: 0, series: {}, progress: null, artifacts: [], latest_status: null });
      }
      return json(sampleCuratedSkill());
    });

    const scoped = new ApiClient('scoped-tok', transport).forConversation('proj-alpha', 'conv-77');
    await scoped.listCuratedSkills('proj-alpha');
    await scoped.saveCuratedSkill('proj-alpha', {
      skill_id: 's1',
      content: '# S1\n',
      actor: 'researcher',
      summary: 'save',
    });
    await scoped.archiveCuratedSkill('proj-alpha', 's1', { actor: 'researcher', reason: 'done' });
    await scoped.restoreCuratedSkill('proj-alpha', 's1', { actor: 'researcher' });
    await scoped.readCuratedSkillRevision('proj-alpha', 's1', 1);
    await scoped.validateContextManifest('proj-alpha', sampleManifestRequest());
    await scoped.researchCuratedSkills({ category: 'literature' });
    await scoped.parseOrxLines({ lines: [] });

    expect(urls).toEqual([
      '/api/v1/projects/proj-alpha/skills/curated',
      '/api/v1/projects/proj-alpha/skills/curated',
      '/api/v1/projects/proj-alpha/skills/curated/s1/archive',
      '/api/v1/projects/proj-alpha/skills/curated/s1/restore',
      '/api/v1/projects/proj-alpha/skills/curated/s1/revisions/1',
      '/api/v1/projects/proj-alpha/context-manifest/validate',
      '/api/v1/research/curated-skills?category=literature',
      '/api/v1/research/orx/parse',
    ]);

    await expect(scoped.listCuratedSkills('other-project')).rejects.toMatchObject({
      code: 'conversation_scope_mismatch',
      status: 400,
    });
  });

  it('surfaces backend domain error codes for revision conflicts and manifest mismatches', async () => {
    const conflictApi = new ApiClient(
      'tok',
      vi.fn<typeof fetch>().mockResolvedValue(error('skill_curator_revision_conflict', 409)),
    );
    await expect(
      conflictApi.saveCuratedSkill('proj-1', {
        skill_id: 's1',
        content: '# Stale',
        expected_revision: 1,
        actor: 'researcher',
        summary: 'stale write',
      }),
    ).rejects.toMatchObject({
      code: 'skill_curator_revision_conflict',
      status: 409,
      uncertain: false,
    });

    const manifestApi = new ApiClient(
      'tok',
      vi.fn<typeof fetch>().mockResolvedValue(error('context_manifest_byte_total_mismatch', 400)),
    );
    await expect(
      manifestApi.validateContextManifest('proj-1', { ...sampleManifestRequest(), total_injected_bytes: 0 }),
    ).rejects.toMatchObject({
      code: 'context_manifest_byte_total_mismatch',
      status: 400,
      uncertain: false,
    });
  });
});
