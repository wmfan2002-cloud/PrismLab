import type { MaterialIndex, MaterialView, RunMaterialIndex, RunMaterials, TaskMaterials } from '../materials/types';

export function material(overrides: Partial<MaterialView> = {}): MaterialView {
  return {
    material_id: 'material-plan', version: '1', latest_version: '1', title: '研究问题与验证计划', category: '计划', tags: ['检索'],
    kind: 'markdown', change_note: '建立验证起点', author: { role: 'user', instance_id: null }, origin: null, inputs: [], created_at_ms: '1793126400000',
    content: { media_type: 'text/markdown', byte_length: '44', file_name: 'plan.md', source_path: null, external_url: null, preview: 'text', text: '# 研究问题\n\n先核对基线，再做对照实验。' },
    ...overrides,
  };
}

export function fileMaterial(overrides: Partial<MaterialView> = {}): MaterialView {
  return material({
    material_id: 'material-results', title: '对照实验结果', category: '结果', kind: 'workspace_file',
    change_note: '登记首轮实验', author: { role: 'executor', instance_id: 'codex-one' }, origin: { task_id: 'task-one', run_id: 'run-one', revision: 1 },
    inputs: [{ material_id: 'material-plan', version: '1' }],
    content: { media_type: 'text/csv', byte_length: '34', file_name: 'metrics.csv', source_path: 'results/metrics.csv', external_url: null, preview: 'text', text: null },
    ...overrides,
  });
}

export function taskMaterials(overrides: Partial<TaskMaterials> = {}): TaskMaterials {
  return { task_id: 'task-one', task_version: '4', revision: 1, version: '1', inputs: [materialIndex()], editable: false, edit_blocker: '当前运行已冻结输入。', runs: [runMaterialIndex()], runs_total: 1, runs_next_after: null, ...overrides };
}

export function materialIndex(value = material()): MaterialIndex {
  return { material_id: value.material_id, version: value.version, latest_version: value.latest_version, title: value.title, category: value.category, kind: value.kind, created_at_ms: value.created_at_ms, has_origin: !!value.origin, content: { preview: value.content.preview, media_type: value.content.media_type } };
}

export function runMaterials(overrides: Partial<RunMaterials> = {}): RunMaterials {
  return { task_id: 'task-one', run_id: 'run-one', revision: 1, adopted_revision: 1,
    input_groups: [{ revision: 1, selection_version: '1', delivered_turn_id: 'turn-worker-one', revision_adopted: true, inputs: [{ material_id: 'material-plan', version: '1', title: '研究问题与验证计划', kind: 'markdown', delivered_turn_id: 'turn-worker-one', adopted_turn_id: null }] }],
    input_groups_total: 1, input_groups_next_before: null, outputs: [materialIndex(fileMaterial())], outputs_total: 1, outputs_next_after: null, ...overrides };
}

export function runMaterialIndex(value = runMaterials()): RunMaterialIndex {
  return { run_id: value.run_id, revision: value.revision, adopted_revision: value.adopted_revision, input_groups_total: value.input_groups_total, outputs_total: value.outputs_total };
}
