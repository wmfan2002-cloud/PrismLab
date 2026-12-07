import type { FineToolRules } from '../api';

export type FineRuleField = 'edit_roots' | 'test_commands' | `test-directory-${number}` | `test-command-${number}`;
export type FineRuleIssue = { field: FineRuleField; message: string };

export function normalizeFineRules(value: FineToolRules): FineToolRules {
  return value.mode === 'all_ask' ? value : {
    ...value, edit_roots: value.edit_roots.map(root => root.trim()).filter(Boolean),
    test_commands: value.test_commands.map(test => ({ directory: test.directory.trim(), command: test.command.trim() })),
  };
}

// Match the saved-rule contract in prismlab-application/src/fine_rules.rs.
const byteLength = (value: string) => new TextEncoder().encode(value).length;
const hasControl = (value: string) => /\p{Cc}/u.test(value);
function relativeScope(value: string) {
  return value === '.' || !!value && byteLength(value) <= 2048 && !hasControl(value) && !/[:\\]/.test(value) && value.split('/').every(part => !!part && part !== '.' && part !== '..');
}

export function fineRuleIssue(value: FineToolRules): FineRuleIssue | null {
  const rules = normalizeFineRules(value);
  if (rules.mode === 'all_ask') return null;
  if (rules.edit_roots.length > 100) return { field: 'edit_roots', message: '最多填写 100 个编辑路径。' };
  if (rules.edit_roots.some(root => !relativeScope(root))) return { field: 'edit_roots', message: '请填写工作区内的相对路径，如 src 或 reports/figures；用 / 分隔，不含 ..。整个工作区填写 .，每项最多 2048 字节。' };
  if (rules.test_commands.length > 100) return { field: 'test_commands', message: '最多预批准 100 条测试命令，请移除多余项。' };
  for (const [index, test] of rules.test_commands.entries()) {
    if (!relativeScope(test.directory)) return { field: `test-directory-${index}`, message: '请填写测试目录的相对路径；工作区根目录填 .，用 / 分隔，不含 ..，最多 2048 字节。' };
    if (!test.command) return { field: `test-command-${index}`, message: '请填写这条测试命令，或移除不需要的测试项。' };
    if (byteLength(test.command) > 4096 || hasControl(test.command)) return { field: `test-command-${index}`, message: '测试命令须为一行，不含控制字符，最多 4096 字节。' };
  }
  return null;
}

export function fineRuleSummary(value: FineToolRules): string {
  const rules = normalizeFineRules(value);
  if (rules.mode === 'all_ask') return '全部工具逐项确认';
  const roots = rules.edit_roots;
  const scope = roots.includes('.') ? '整个工作区' : roots.length === 0 ? '逐项确认' : roots.length <= 2 && roots.join('、').length <= 48 ? roots.join('、') : `${roots.length} 个指定路径`;
  return `按任务规则批准 · 编辑：${scope} · ${rules.test_commands.length ? `测试 ${rules.test_commands.length} 条` : '测试逐项确认'}`;
}
