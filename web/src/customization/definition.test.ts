import { describe, expect, it } from 'vitest';
import { definition } from '../test/customizationFixtures';
import { canDependOn, definitionError, definitionIssues, newDefinition, newStep, normalizeDefinition } from './definition';

describe('editable work definitions', () => {
  it('creates a neutral single-step starting point without runtime or Project identity', () => {
    const value = newDefinition(); expect(value.roles[0].label).toBe('协作助手'); expect(value.steps).toHaveLength(1); expect(value.steps[0].role_id).toBe(value.roles[0].role_id); expect(value.steps[0].depends_on).toEqual([]); expect(newStep(value.roles[0].role_id, 2).step_id).not.toBe(value.steps[0].step_id);
  });
  it('normalizes user text without mutating the editor or changing stable step/role IDs', () => {
    const value = definition(); value.name = '  名称  '; value.steps[0].requirements.deliverables = ['  证据  ', '', '  ']; value.steps[1].execution.model = { kind: 'explicit', id: '  chosen  ' };
    const next = normalizeDefinition(value); expect(next.name).toBe('名称'); expect(next.steps[0].requirements.deliverables).toEqual(['证据']); expect(next.steps[1].execution.model).toEqual({ kind: 'explicit', id: 'chosen' }); expect(value.name).toBe('  名称  '); expect(next.steps[0].step_id).toBe(value.steps[0].step_id);
  });
  it('preserves existing fine-mode rules when saving a plan definition', () => {
    const value = definition(); value.steps[0].requirements.fine_rules = { mode: 'task_approved', edit_roots: ['src'], test_commands: [{ directory: '.', command: 'npm test' }] };
    expect(normalizeDefinition(value).steps[0].requirements.fine_rules).toEqual(value.steps[0].requirements.fine_rules);
  });
  it('identifies the step and field to repair without changing step identity', () => {
    const value = definition(); value.steps[1].requirements.deliverables = [' ']; value.steps[0].execution.per_run_max_turns = 0;
    expect(definitionIssues(value)).toEqual(expect.arrayContaining([
      expect.objectContaining({ stepId: 'collect', field: 'turns' }),
      expect.objectContaining({ stepId: 'compare', field: 'deliverables' }),
    ]));
  });
  it('prevents adding a cycle but allows independent work and removing an existing cycle', () => {
    const value = definition();
    expect(canDependOn(value, 'collect', 'compare')).toBe(false); expect(canDependOn(value, 'compare', 'collect')).toBe(true);
    expect(canDependOn(value, 'collect', 'collect')).toBe(false); expect(canDependOn(value, 'collect', 'missing')).toBe(false);
    value.steps[1].depends_on = []; expect(canDependOn(value, 'collect', 'compare')).toBe(true);
  });
  it('accepts parallel steps and valid dependencies without inferring order', () => { const value = definition(); expect(definitionError(value)).toBeNull(); value.steps[1].depends_on = []; expect(definitionError(value)).toBeNull(); });
  it('rejects incomplete requirements, unknown roles, missing models and invalid turn limits', () => {
    const value = definition(); value.name = ''; expect(definitionError(value)).toContain('名称'); value.name = 'name'; value.roles[0].label = ''; expect(definitionError(value)).toContain('角色'); value.roles[0].label = 'role'; value.steps[0].requirements.goal = ''; expect(definitionError(value)).toContain('整理材料'); value.steps[0].requirements.goal = 'goal'; value.steps[0].role_id = 'missing'; expect(definitionError(value)).toContain('选择角色'); value.steps[0].role_id = 'research'; value.steps[1].execution.model = { kind: 'explicit', id: '' }; expect(definitionError(value)).toContain('指定模型'); value.steps[1].execution.model = { kind: 'inherit' }; value.steps[1].execution.per_run_max_turns = 10001; expect(definitionError(value)).toContain('1–10000'); value.steps = []; expect(definitionError(value)).toContain('至少');
  });
  it('rejects cyclic, self and absent dependencies', () => { const value = definition(); value.steps[0].depends_on = ['compare']; expect(definitionError(value)).toContain('循环'); value.steps[0].depends_on = ['collect']; expect(definitionError(value)).toContain('循环'); value.steps[0].depends_on = ['missing']; expect(definitionError(value)).toContain('不存在'); });
});
