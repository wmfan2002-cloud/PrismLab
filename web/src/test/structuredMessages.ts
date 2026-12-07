import type { Message } from '../chat/types';

// Shapes captured from the synthetic production /messages route; display_text follows the server DTO projection.
export const structuredTaskId = 'task-call-turn-189dc862a8d908b9fa533b6558593f0e-31';
export const structuredRunId = 'run-call-turn-189dc862a8d908b9fa533b6558593f0e-31';
export const structuredGoal = '【合成 QA】核对任务提交与结果回流';
const summary = '【合成 QA】结果回流样例已提交，等待主控验收。';
const artifacts = ['synthetic-qa-notes.md'];
const checks = ['合成输入经公开协作 API 写入真实 SQLite；并非真实 Agent 测试'];
const remainingWork = ['真实 Agent 协作需另行授权与测试'];
const base: Message = { id: 'structured-message', sequence: '1', author: 'lab', instance_id: 'codex-one', task_id: structuredTaskId, run_id: structuredRunId, kind: 'status', text: '', delivery: 'reconcile', delivery_applicable: true, recipient: 'claude-one', turn_id: 'turn-feedback' };
function fact(id: string, kind: unknown, display: string): Message {
  return { ...base, id, text: JSON.stringify({ RecordFact: { run_id: structuredRunId, revision: 1, instance_id: 'codex-one', kind } }), display_text: display };
}
export const structuredMessages: Message[] = [
  { ...base, id: 'assignment', author: 'coordinator', instance_id: 'claude-one', kind: 'text', delivery: 'processed', text: JSON.stringify({ requirements: { acceptance_criteria: ['界面清楚区分提交、完成、待答与待核对状态'], deliverables: artifacts, goal: structuredGoal, work_scope: '仅合成 QA 工作区，不读写个人配置、不调用真实模型' }, revision: 1, run: structuredRunId, task: structuredTaskId }), display_text: `已派发任务（修订 1）\n${structuredGoal}\n范围：仅合成 QA 工作区，不读写个人配置、不调用真实模型\n交付：synthetic-qa-notes.md\n验收：界面清楚区分提交、完成、待答与待核对状态` },
  fact('delivery', 'Delivery', '执行者已确认收到任务输入'),
  fact('started', 'Started', '执行者已开始运行（修订 1）'),
  fact('adoption', { Adoption: { authorization: 'grant-assignment' } }, '执行者已声明采用修订 1'),
  { ...base, id: 'submission-display', author: 'executor', kind: 'submission', delivery: 'processed', delivery_applicable: false, recipient: null, text: JSON.stringify({ applied: true, artifacts, checks, remaining_work: remainingWork, revision: 1, summary }), display_text: `已提交（修订 1）：${summary}\n产物：${artifacts[0]}\n检查：${checks[0]}\n未完成项：${remainingWork[0]}` },
  { ...base, id: 'question-one', author: 'executor', kind: 'question', text: JSON.stringify({ question: '【合成 QA】恢复前需要核对旧进程及已有文件。这个提示是否足够清楚？主控或用户可以回答。', question_id: 'question-one' }), display_text: '提问：【合成 QA】恢复前需要核对旧进程及已有文件。这个提示是否足够清楚？主控或用户可以回答。' },
  fact('submitted', { Submitted: { id: 'submission-one', summary, artifacts, checks, remaining_work: remainingWork } }, `执行者已正式提交：${summary}`),
  fact('exited', { Exited: 'Succeeded' }, '原生进程已退出：成功'),
];
