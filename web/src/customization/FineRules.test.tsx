import { useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { FineToolRules, GranularApprovalDomains, Run } from '../api';
import { FineRulesView, RunFineRules, allAskDomains, defaultFineDomains } from './FineRules';

const taskApprovedRules: FineToolRules = {
  mode: 'task_approved',
  edit_roots: ['src'],
  test_commands: [{ directory: 'tests', command: 'cargo test --offline' }],
};

const noTestRules: FineToolRules = {
  mode: 'task_approved',
  edit_roots: ['.'],
  test_commands: [],
};

function baseRun(grants: Run['fine_rule_grants']): Run {
  return {
    id: 'run-1',
    instance_id: 'claude-one',
    dispatched_revision: 1,
    adopted_revisions: [1],
    delivered: true,
    started: true,
    exit: null,
    review_closed: false,
    fine_rule_grants: grants,
  };
}

describe('FineRules five-domain helpers and views', () => {
  it('derives default five-domain policies from the fine tool rule mode', () => {
    expect(allAskDomains()).toEqual({
      sandbox: 'ask',
      rules: 'ask',
      skill: 'ask',
      request_permissions: 'ask',
      mcp_elicitations: 'ask',
    });
    expect(defaultFineDomains({ mode: 'all_ask' })).toEqual(allAskDomains());
    expect(defaultFineDomains(taskApprovedRules)).toEqual({
      sandbox: 'allow_in_scope',
      rules: 'allow_in_scope',
      skill: 'ask',
      request_permissions: 'ask',
      mcp_elicitations: 'ask',
    });
  });

  it('toggles rules and sandbox checkboxes, updates read/edit summary honestly, and supports all-ask reset', () => {
    function Interactive() {
      const [domains, setDomains] = useState<GranularApprovalDomains>(() => defaultFineDomains(taskApprovedRules));
      return <FineRulesView value={taskApprovedRules} domains={domains} onChangeDomains={setDomains}/>;
    }

    const { container } = render(<Interactive/>);
    const rulesCheckbox = screen.getByRole('checkbox', { name: '工作区内读取与列出的修改：免确认' });
    const sandboxCheckbox = screen.getByRole('checkbox', { name: '运行上面列出的测试命令：免确认' });
    const allAskButton = screen.getByRole('button', { name: '全部逐项确认' });

    expect(rulesCheckbox).toBeChecked();
    expect(sandboxCheckbox).toBeChecked();
    expect(allAskButton).toBeEnabled();
    expect(screen.getByText(/本地读取随任务派发一并批准；编辑范围：src/)).toBeVisible();
    expect(screen.getByText('调用技能、联网与安装、MCP 工具与询问：始终逐项确认。')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();

    fireEvent.click(rulesCheckbox);
    expect(rulesCheckbox).not.toBeChecked();
    expect(screen.getByText(/本地读取与编辑均逐项确认（已列出编辑范围：src）/)).toBeVisible();

    fireEvent.click(sandboxCheckbox);
    expect(sandboxCheckbox).not.toBeChecked();
    expect(allAskButton).toBeDisabled();

    fireEvent.click(rulesCheckbox);
    expect(rulesCheckbox).toBeChecked();
    expect(allAskButton).toBeEnabled();

    fireEvent.click(allAskButton);
    expect(rulesCheckbox).not.toBeChecked();
    expect(sandboxCheckbox).not.toBeChecked();
    expect(allAskButton).toBeDisabled();
  });

  it('disables the sandbox checkbox with a hint when no test commands are listed', () => {
    const onChange = vi.fn();
    render(
      <FineRulesView
        value={noTestRules}
        domains={defaultFineDomains(noTestRules)}
        onChangeDomains={onChange}
      />,
    );

    const sandboxCheckbox = screen.getByRole('checkbox', { name: /运行上面列出的测试命令：免确认/ });
    expect(sandboxCheckbox).toBeDisabled();
    expect(sandboxCheckbox).not.toBeChecked();
    expect(screen.getByText('未列出测试命令')).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '全部逐项确认' }));
    expect(onChange).toHaveBeenCalledWith(allAskDomains());
  });

  it('coerces sandbox to ask when toggling rules with empty test_commands', () => {
    const onChange = vi.fn();
    render(
      <FineRulesView
        value={noTestRules}
        domains={defaultFineDomains(noTestRules)}
        onChangeDomains={onChange}
      />,
    );

    const rulesCheckbox = screen.getByRole('checkbox', { name: '工作区内读取与列出的修改：免确认' });
    fireEvent.click(rulesCheckbox);
    expect(onChange).toHaveBeenCalledWith({
      ...defaultFineDomains(noTestRules),
      rules: 'ask',
      sandbox: 'ask',
    });
  });

  it('shows concise ask-all text without toggles when preapproval is false', () => {
    render(
      <FineRulesView
        value={taskApprovedRules}
        domains={defaultFineDomains(taskApprovedRules)}
        preapproval={false}
        onChangeDomains={vi.fn()}
      />,
    );

    expect(screen.getByText('该助手的工具请求都会逐项确认。')).toBeVisible();
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '全部逐项确认' })).not.toBeInTheDocument();
  });

  it('disables all domain controls and shows committed status when committed', () => {
    render(
      <FineRulesView
        value={taskApprovedRules}
        domains={defaultFineDomains(taskApprovedRules)}
        committed
        onChangeDomains={vi.fn()}
      />,
    );

    expect(screen.getByRole('checkbox', { name: '工作区内读取与列出的修改：免确认' })).toBeDisabled();
    expect(screen.getByRole('checkbox', { name: '运行上面列出的测试命令：免确认' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '全部逐项确认' })).toBeDisabled();
    expect(screen.getByText('授权已生效')).toBeVisible();
  });

  it('renders frozen five-domain policies read-only in RunFineRules for explicit and legacy grants', () => {
    const run = baseRun([
      {
        authorization_id: 'auth-r1',
        revision: 1,
        instance_id: 'claude-one',
        workspace: 'D:\\research',
        rules: taskApprovedRules,
        domains: {
          rules: 'allow_in_scope',
          sandbox: 'ask',
          skill: 'ask',
          request_permissions: 'ask',
          mcp_elicitations: 'ask',
        },
      },
      {
        authorization_id: 'auth-r2',
        revision: 2,
        instance_id: 'claude-one',
        workspace: 'D:\\research',
        rules: noTestRules,
      },
    ]);

    render(<RunFineRules run={run}/>);
    fireEvent.click(screen.getByText('各修订已批准的工具规则'));

    expect(screen.getByText('修订 r1')).toBeVisible();
    expect(screen.getByText('工作区内读取与列出的修改：免确认（编辑范围：src）。')).toBeVisible();
    expect(screen.getByText('运行列出的测试命令：逐项确认。')).toBeVisible();
    expect(screen.getByText('修订 r2')).toBeVisible();
    expect(screen.getByText('工作区内读取与列出的修改：免确认（编辑范围：整个工作区（.））。')).toBeVisible();
    expect(screen.getByText('运行列出的测试命令：未列出测试命令。')).toBeVisible();
    expect(screen.getAllByText('调用技能、联网与安装、MCP 工具与询问：始终逐项确认。')).toHaveLength(2);
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
  });
});
