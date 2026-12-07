import { describe, expect, it } from 'vitest';
import { fineRuleIssue, fineRuleSummary, normalizeFineRules } from './fineRuleFields';
import type { FineToolRules } from '../api';

const approved = (edit_roots: string[] = [], test_commands: { directory: string; command: string }[] = []): FineToolRules => ({ mode: 'task_approved', edit_roots, test_commands });
describe('fine rule fields', () => {
  it('normalizes only the values that are actually submitted', () => {
    expect(normalizeFineRules(approved([' src ', ' ', 'reports'], [{ directory: ' . ', command: ' npm test ' }]))).toEqual(approved(['src', 'reports'], [{ directory: '.', command: 'npm test' }]));
    expect(normalizeFineRules({ mode: 'all_ask' })).toEqual({ mode: 'all_ask' });
  });
  it.each(['.', 'src', 'reports/figures', '中文路径', 'a'.repeat(2048)])('accepts a relative scope %s', path => {
    expect(fineRuleIssue(approved([path], [{ directory: path, command: 'npm test' }]))).toBeNull();
  });
  it.each(['../outside', '/tmp', 'a//b', './src', 'src/../b', 'D:/project', 'src\\tests', 'src\u007f', 'src\u0085', 'a'.repeat(2049), '中'.repeat(683)])('rejects paths outside the stored contract: %s', path => {
    expect(fineRuleIssue(approved([path]))?.field).toBe('edit_roots');
    expect(fineRuleIssue(approved([], [{ directory: path, command: 'npm test' }]))?.field).toBe('test-directory-0');
  });
  it('allows no preapproved edit roots, but requires a test directory and command', () => {
    expect(fineRuleIssue(approved([' ']))).toBeNull();
    expect(fineRuleIssue(approved([], [{ directory: ' ', command: 'npm test' }]))?.field).toBe('test-directory-0');
    expect(fineRuleIssue(approved([], [{ directory: '.', command: ' \n ' }]))?.field).toBe('test-command-0');
    expect(fineRuleIssue({ mode: 'all_ask' })).toBeNull();
  });
  it('matches backend collection and UTF-8 byte limits', () => {
    const test = { directory: '.', command: 'a'.repeat(4096) };
    expect(fineRuleIssue(approved(Array(100).fill('src'), Array(100).fill(test)))).toBeNull();
    expect(fineRuleIssue(approved(Array(101).fill('src')))?.field).toBe('edit_roots');
    expect(fineRuleIssue(approved([], Array(101).fill(test)))?.field).toBe('test_commands');
    for (const command of ['a'.repeat(4097), '中'.repeat(1366), 'npm test\necho done', 'npm\ttest', 'npm\u0085test']) {
      expect(fineRuleIssue(approved([], [{ directory: '.', command }]))?.field).toBe('test-command-0');
    }
  });
  it('summarizes the full-workspace grant even when other roots precede it', () => {
    expect(fineRuleSummary(approved(['src', '.', 'tests']))).toBe('按任务规则批准 · 编辑：整个工作区 · 测试逐项确认');
    expect(fineRuleSummary(approved([]))).toContain('编辑：逐项确认');
    expect(fineRuleSummary(approved(['src', 'reports'], [{ directory: '.', command: 'npm test' }]))).toBe('按任务规则批准 · 编辑：src、reports · 测试 1 条');
    expect(fineRuleSummary(approved(['a'.repeat(100), 'b', 'c']))).toContain('编辑：3 个指定路径');
    expect(fineRuleSummary({ mode: 'all_ask' })).toBe('全部工具逐项确认');
  });
});
