import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import { task, json } from '../test/fixtures';
import { LabActivityContext } from '../labActivity';
import TaskReviewDialog from './TaskReviewDialog';

function reviewable(overrides: Partial<TaskDetail> = {}) {
  return task({ status: 'awaiting_review', execution_actions: ['review'], current_review_candidate_id: 's1', submissions: [{ id: 's1', revision: 1, run_id: 'r1', summary: '形成比较报告', checks: ['计时口径已核对'], artifacts: ['report.md'], remaining_work: ['扩大样本'] }], reviews: [], ...overrides });
}
function setup(current = reviewable()) {
  const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api);
  const readTask = vi.spyOn(api, 'task').mockResolvedValue(current);
  const review = vi.spyOn(api, 'reviewTask').mockResolvedValue({ command_id: 'c', committed_version: '2', task: current });
  const project = vi.spyOn(api, 'project'); const instances = vi.spyOn(api, 'instances');
  const props = { api, projectId: 'p', task: current, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onFailure: vi.fn() };
  const view = render(<TaskReviewDialog {...props}/>); return { ...view, api, props, readTask, review, project, instances };
}
function set(label: string, value: string) { fireEvent.change(screen.getByLabelText(label), { target: { value } }); }
function save() { fireEvent.click(screen.getByRole('button', { name: '保存验收结论' })); }
function fillAccepted() { for (const n of [1, 2]) { set(`标准 ${n} 的结论`, 'satisfied'); set(`标准 ${n} 的依据`, `报告第 ${n} 节`); } set('验收说明', '逐项核对通过'); }

describe('submission review dialog', () => {
  it('leads with the submitted result, keeps complete requirements accessible and does not read unrelated Agent configuration', () => {
    const { project, instances } = setup();
    expect(screen.getByRole('region', { name: '本次验收的提交' })).toHaveTextContent('形成比较报告');
    expect(screen.getByText('扩大样本')).toBeVisible();
    const requirements = screen.getByText('本次完整要求 · r1').closest('details')!;
    expect(requirements).not.toHaveAttribute('open'); fireEvent.click(screen.getByText('本次完整要求 · r1'));
    expect(within(requirements).getByText('阅读现有材料，不执行实验。')).toBeVisible();
    expect(project).not.toHaveBeenCalled(); expect(instances).not.toHaveBeenCalled();
  });
  it('reveals the next unmet criterion and its missing evidence without sending a request', () => {
    const { review } = setup(); fireEvent.click(screen.getByText('逐项核对')); save();
    expect(screen.getByLabelText('标准 1 的结论')).toHaveFocus(); expect(screen.getByLabelText('标准 1 的结论')).toHaveAttribute('aria-invalid', 'true');
    set('标准 1 的结论', 'satisfied'); save();
    expect(screen.getByLabelText('标准 1 的依据')).toHaveFocus(); expect(screen.getByLabelText('标准 1 的依据')).toHaveAccessibleDescription();
    set('标准 1 的依据', '报告第一节'); fireEvent.click(screen.getByRole('button', { name: '定位待核对项' }));
    expect(screen.getByLabelText('标准 2 的结论')).toHaveFocus(); expect(review).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText('逐项核对')); expect(screen.getByText('逐项核对').closest('details')).not.toHaveAttribute('open');
  });
  it.each(['needs_evidence', 'rework'] as const)('saves %s with rationale and no manufactured per-criterion evidence', async outcome => {
    const { review, props } = setup(); set('验收结果', outcome);
    expect(screen.getByText('逐项核对（可选）').closest('details')).not.toHaveAttribute('open');
    save(); expect(screen.getByLabelText('验收说明')).toHaveFocus();
    set('验收说明', '  补充计时单位  '); save();
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(review.mock.calls[0][1]).toMatchObject({ revision: 1, submission_id: 's1', outcome, rationale: '补充计时单位', assessments: [] });
  });
  it('does not drop an explicit failing verdict when its evidence is missing', async () => {
    const { review } = setup(); set('标准 2 的结论', 'not_satisfied'); set('验收结果', 'rework'); set('验收说明', '需要补充');
    fireEvent.click(screen.getByText('逐项核对（可选）')); save(); expect(screen.getByLabelText('标准 2 的依据')).toHaveFocus(); expect(review).not.toHaveBeenCalled();
    set('标准 2 的依据', '第二项缺少局限说明'); set('标准 2 的依据来源', 'executor_report'); save(); await waitFor(() => expect(review).toHaveBeenCalled());
    expect(review.mock.calls[0][1].assessments).toEqual([{ criterion_index: 1, verdict: 'not_satisfied', evidence: [{ source: 'executor_report', detail: '第二项缺少局限说明' }] }]);
  });
  it('preserves draft conclusions and evidence through collapsing and result changes', async () => {
    const { review } = setup(); fillAccepted(); set('标准 1 的依据来源', 'lab_observation');
    fireEvent.click(screen.getByText('逐项核对')); set('验收结果', 'needs_evidence'); set('验收结果', 'accepted');
    expect(screen.getByLabelText('标准 1 的依据')).toHaveValue('报告第 1 节'); expect(screen.getByLabelText('标准 1 的依据来源')).toHaveValue('lab_observation'); save();
    await waitFor(() => expect(review).toHaveBeenCalled()); expect(review.mock.calls[0][1].assessments).toHaveLength(2);
  });
  it('requires explicit review of a polled version before preserving the draft and saving', async () => {
    const { props, rerender, readTask, review } = setup(reviewable({ version: '18446744073709551610' })); fillAccepted();
    const updated = reviewable({ version: '18446744073709551611' }); readTask.mockResolvedValue(updated); rerender(<TaskReviewDialog {...props} task={updated}/>);
    expect(screen.getByRole('button', { name: '保存验收结论' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '载入最新版本' })); await screen.findByRole('region', { name: '核对当前验收对象' });
    expect(screen.getByLabelText('验收说明')).toHaveValue('逐项核对通过'); fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); save();
    await waitFor(() => expect(review).toHaveBeenCalled()); expect(review.mock.calls[0][1].expected_version).toBe('18446744073709551611');
  });
  it('keeps the original candidate and blocks applying judgments to a replacement submission', async () => {
    const { props, rerender, readTask, review } = setup(); fillAccepted(); const updated = reviewable({ version: '7', current_review_candidate_id: 's2', submissions: [...props.task.submissions, { ...props.task.submissions[0], id: 's2', summary: '替代提交' }] });
    readTask.mockResolvedValue(updated); rerender(<TaskReviewDialog {...props} task={updated}/>);
    fireEvent.click(screen.getByRole('button', { name: '载入最新版本' })); await screen.findByRole('region', { name: '核对当前验收对象' });
    expect(screen.queryByRole('button', { name: '保留当前编辑' })).not.toBeInTheDocument();
    expect(screen.getByRole('region', { name: '本次验收的提交' })).toHaveTextContent('形成比较报告'); expect(screen.getByLabelText('标准 1 的依据')).toHaveValue('报告第 1 节');
    fireEvent.submit(screen.getByRole('dialog').querySelector('form')!); expect(review).not.toHaveBeenCalled();
  });
  it('keeps draft values and offers another read after a conflict reload fails', async () => {
    const { review, readTask } = setup(); review.mockRejectedValueOnce(new ApiError('version_conflict', 'changed', 409)); readTask.mockRejectedValueOnce(new ApiError('network_error', '读取失败'));
    fillAccepted(); save(); await screen.findByRole('alert'); fireEvent.click(screen.getByRole('button', { name: '载入最新版本' })); await screen.findByText('读取失败');
    expect(screen.getByLabelText('验收说明')).toHaveValue('逐项核对通过'); expect(screen.getByRole('button', { name: '保存验收结论' })).toBeDisabled();
    readTask.mockResolvedValue(reviewable({ version: '3' })); fireEvent.click(screen.getByRole('button', { name: '载入最新版本' })); fireEvent.click(await screen.findByRole('button', { name: '保留当前编辑' })); save();
    await waitFor(() => expect(review).toHaveBeenCalledTimes(2)); expect(review.mock.calls[1][1].expected_version).toBe('3');
  });
  it('retries an unknown result with the exact original payload, even after a newer snapshot arrives', async () => {
    const user = userEvent.setup(); const { review, props, rerender } = setup(); review.mockRejectedValueOnce(new ApiError('network_error', 'unknown')); fillAccepted(); save();
    await screen.findByText('尚未确认请求结果'); await user.keyboard('{Escape}'); expect(props.onClose).not.toHaveBeenCalled(); expect(screen.getByLabelText('验收说明')).toBeDisabled();
    rerender(<TaskReviewDialog {...props} task={reviewable({ version: '9', current_review_candidate_id: null, execution_actions: [] })}/>);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(props.onSaved).toHaveBeenCalled()); expect(review.mock.calls[1]).toEqual(review.mock.calls[0]);
  });
  it.each(['offline', 'context', 'shutdown'] as const)('blocks new submissions when %s and retains the original draft', condition => {
    const { props, rerender, review } = setup();
    const activity = { active: true, work: vi.fn(), openExit: vi.fn() };
    rerender(<LabActivityContext.Provider value={activity}><TaskReviewDialog {...props}/></LabActivityContext.Provider>); fillAccepted();
    rerender(<LabActivityContext.Provider value={{ ...activity, active: condition !== 'shutdown' }}><TaskReviewDialog {...props} connected={condition !== 'offline'} projectId={condition === 'context' ? 'another-project' : props.projectId}/></LabActivityContext.Provider>);
    expect(screen.getByRole('button', { name: '保存验收结论' })).toBeDisabled(); fireEvent.submit(screen.getByRole('dialog').querySelector('form')!); expect(review).not.toHaveBeenCalled(); expect(screen.getByLabelText('验收说明')).toHaveValue('逐项核对通过');
  });
  it('does not substitute current requirements when the submission revision is missing', () => {
    const { review } = setup(reviewable({ revisions: [] })); expect(screen.getByRole('button', { name: '保存验收结论' })).toBeDisabled();
    expect(screen.queryByLabelText('标准 1 的结论')).not.toBeInTheDocument(); fireEvent.submit(screen.getByRole('dialog').querySelector('form')!); expect(review).not.toHaveBeenCalled();
  });
  it('does not retry a pending result during Lab shutdown', async () => {
    const { props, rerender, review } = setup(); const activity = { active: true, work: vi.fn(), openExit: vi.fn() };
    rerender(<LabActivityContext.Provider value={activity}><TaskReviewDialog {...props}/></LabActivityContext.Provider>);
    review.mockRejectedValueOnce(new ApiError('network_error', 'unknown')); fillAccepted(); save(); await screen.findByText('尚未确认请求结果');
    rerender(<LabActivityContext.Provider value={{ ...activity, active: false }}><TaskReviewDialog {...props}/></LabActivityContext.Provider>);
    expect(screen.getByRole('button', { name: '重试原请求' })).toBeDisabled(); expect(review).toHaveBeenCalledOnce();
  });
  it('uses refreshed credentials for the original request and never switches conversation on retry', async () => {
    const current = reviewable();
    const transport = vi.fn<typeof fetch>().mockRejectedValueOnce(new TypeError('offline')).mockResolvedValueOnce(json({ error: { code: 'authentication_required', message: 'auth' } }, 401)).mockResolvedValueOnce(json({ command_id: 'c', committed_version: '2', task: current }));
    const props = { api: new ApiClient('old-token', transport, 'p', 'one'), projectId: 'p', task: current, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onFailure: vi.fn() };
    const { rerender } = render(<TaskReviewDialog {...props}/>); fillAccepted(); save(); await screen.findByText('尚未确认请求结果');
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await screen.findByText('auth');
    rerender(<TaskReviewDialog {...props} api={new ApiClient('new-token', transport, 'p', 'two')}/>);
    expect(screen.getByRole('button', { name: '重试原请求' })).toBeDisabled(); expect(transport).toHaveBeenCalledTimes(2);
    rerender(<TaskReviewDialog {...props} api={new ApiClient('new-token', transport, 'p', 'one')}/>);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(transport.mock.calls.map(call => call[0])).toEqual(Array(3).fill('/api/v1/projects/p/conversations/one/task-records/task-one/review'));
    expect(transport.mock.calls[2][1]?.body).toBe(transport.mock.calls[0][1]?.body);
    expect(transport.mock.calls[2][1]?.headers).toMatchObject({ Authorization: 'Bearer new-token' });
  });
});
