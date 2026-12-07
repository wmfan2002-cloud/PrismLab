import { describe, expect, it } from 'vitest';
import { instances } from '../test/chatFixtures';
import { fileMaterial, material } from '../test/materialFixtures';
import { downloadName, formatBytes, formatMaterialTime, inputState, materialAuthor, materialCategoryLabel, materialKey, materialRef, materialWriteError, parseResultTable, textPresentation } from './presentation';
import type { MaterialInput, MaterialWrite } from './types';

describe('material presentation', () => {
  it('localizes known category display aliases without normalizing custom or stored values', () => {
    for (const [raw, label] of [['goal', '目标'], ['plan', '计划'], ['decision', '决定'], ['evidence', '证据'], ['experiment', '实验记录'], ['实验', '实验记录'], ['实验记录', '实验记录'], ['result', '结果'], ['report', '报告'], ['dataset', '数据集'], ['other', '其他']]) expect(materialCategoryLabel(raw)).toBe(label);
    for (const custom of ['野外观测', 'sampling-notes', 'Report', ' report ', '']) expect(materialCategoryLabel(custom)).toBe(custom);
    const value = material({ category: 'report' }); materialCategoryLabel(value.category); expect(value.category).toBe('report');
  });
  it('keeps decimal revision identity and formats exact sizes without unsafe integer casts', () => {
    expect(materialKey({ material_id: 'm', version: '9007199254740993' })).toBe('m:9007199254740993');
    expect(materialRef(material())).toEqual({ material_id: 'material-plan', version: '1' });
    expect(formatBytes('0')).toBe('0 B'); expect(formatBytes('1024')).toBe('1 KiB'); expect(formatBytes('1572864')).toBe('1.5 MiB');
    expect(formatBytes('18446744073709551615')).toBe('16384 PiB'); expect(formatBytes('-1')).toBe('大小未知');
    expect(formatMaterialTime('no')).toBe('时间未记录'); expect(formatMaterialTime('999999999999999999')).toBe('时间未记录'); expect(formatMaterialTime('1793126400000')).not.toBe('时间未记录');
  });
  it('labels the actual author and treats reading/delivery separately from explicit adoption', () => {
    expect(materialAuthor(material(), instances)).toBe('用户');
    expect(materialAuthor(fileMaterial(), instances)).toContain('协作助手');
    expect(materialAuthor(material({ author: { role: 'coordinator', instance_id: 'unknown' } }), instances)).toBe('项目助手 · 助手名称未记录');
    expect(materialAuthor(material({ author: { role: 'executor', instance_id: null } }))).toBe('协作助手');
    const input: MaterialInput = { material_id: 'm', version: '1', title: '资料', kind: 'markdown', delivered_turn_id: null, adopted_turn_id: null };
    expect(inputState(input).label).toBe('等待送达'); expect(inputState({ ...input, delivered_turn_id: 't' }).label).toBe('已送达'); expect(inputState({ ...input, adopted_turn_id: 't' }).label).toBe('已明确采用');
  });
  it('uses server content media to distinguish inert text, markdown and tables', () => {
    expect(textPresentation(material())).toBe('markdown'); expect(textPresentation(fileMaterial())).toBe('csv');
    expect(textPresentation(fileMaterial({ content: { ...fileMaterial().content, media_type: 'text/html' } }))).toBe('text');
    expect(textPresentation(fileMaterial({ content: { ...fileMaterial().content, media_type: 'text/tab-separated-values; charset=utf-8' } }))).toBe('csv');
    expect(downloadName(fileMaterial({ version: '2' }))).toBe('metrics.v2.csv');
    expect(downloadName(material({ title: 'a/b', content: { ...material().content, file_name: null } }))).toBe('a_b.v1.md');
    expect(downloadName(fileMaterial({ content: { ...fileMaterial().content, file_name: '...' } }))).toBe('material.v1');
  });
  it('parses quoted CSV and TSV, keeps formulas inert, and discloses preview limits and malformed rows', () => {
    expect(parseResultTable('method,score,note\n"a,b",0.4,"first\nsecond"\n=SUM(A1),0.5,', 'text/csv')).toMatchObject({ header: ['method', 'score', 'note'], rows: [['a,b', '0.4', 'first\nsecond'], ['=SUM(A1)', '0.5', '']], more: false, error: null });
    expect(parseResultTable('name\tvalue\na\t1', 'text/tab-separated-values').rows).toEqual([['a', '1']]);
    expect(parseResultTable('', 'text/csv').rows).toEqual([]);
    expect(parseResultTable(`name,value\n${Array.from({ length: 205 }, (_, i) => `row${i},${i}`).join('\n')}`, 'text/csv')).toMatchObject({ more: true });
    expect(parseResultTable('a,b\n1,2', 'text/csv', true).more).toBe(true);
    expect(parseResultTable('a,b\n"unterminated', 'text/csv').error).toContain('无法完整解析');
  });
  it('validates the write contract without introducing new requirements for task identity', () => {
    const value: Omit<MaterialWrite, 'command_id'> = { title: '记录', category: '自定义领域', tags: [], content: { kind: 'markdown', text: '正文' }, change_note: '', origin: null, inputs: [] };
    expect(materialWriteError(value)).toBeNull();
    expect(materialWriteError({ ...value, title: '' })).toContain('标题'); expect(materialWriteError({ ...value, title: '字'.repeat(201) })).toContain('200');
    expect(materialWriteError({ ...value, category: '' })).toContain('类别'); expect(materialWriteError({ ...value, category: 'x'.repeat(81) })).toContain('80');
    expect(materialWriteError({ ...value, tags: Array(33).fill('t') })).toContain('32'); expect(materialWriteError({ ...value, change_note: '汉'.repeat(1500) })).toContain('4 KiB');
    expect(materialWriteError({ ...value, content: { kind: 'markdown', text: '' } })).toContain('内容'); expect(materialWriteError({ ...value, content: { kind: 'markdown', text: '汉'.repeat(22000) } })).toContain('64 KiB');
    expect(materialWriteError({ ...value, content: { kind: 'workspace_file', path: '' } })).toContain('相对路径'); expect(materialWriteError({ ...value, content: { kind: 'workspace_file', path: 'out.csv' } })).toBeNull();
    expect(materialWriteError({ ...value, content: { kind: 'external_link', url: 'javascript:alert(1)' } })).toContain('HTTP'); expect(materialWriteError({ ...value, content: { kind: 'external_link', url: 'https://user:key@example.com' } })).toContain('HTTP'); expect(materialWriteError({ ...value, content: { kind: 'external_link', url: 'https://example.com/paper' } })).toBeNull();
  });
});
