import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { HintProvider } from '../ui/Hint';
import ModelSwitchDivider, {
  COORDINATOR_SWITCH_TOOLTIP,
  MODEL_SWITCH_TOOLTIP,
  parseModelSwitchMessage,
} from './ModelSwitchDivider';
import type { Message } from './types';

function makeMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: 'msg-1',
    sequence: '1',
    author: 'lab',
    instance_id: null,
    task_id: null,
    run_id: null,
    kind: 'status',
    text: '',
    delivery: 'processed',
    delivery_applicable: false,
    recipient: null,
    turn_id: null,
    ...overrides,
  };
}

describe('parseModelSwitchMessage', () => {
  it('recognizes switch messages by id suffix or switch text format', () => {
    expect(parseModelSwitchMessage(makeMessage({
      id: 'switch-1-model-switch',
      text: '已将模型切换为 claude-sonnet-4-6',
    }))).toEqual({
      kind: 'model',
      text: '已将模型切换为 claude-sonnet-4-6',
    });

    expect(parseModelSwitchMessage(makeMessage({
      id: 'switch-2-coordinator-switch',
      text: '{"runtime":"codex"}',
      display_text: '已将主控切换为 Codex',
    }))).toEqual({
      kind: 'coordinator',
      text: '已将主控切换为 Codex',
      runtime: 'codex',
    });

    expect(parseModelSwitchMessage(makeMessage({
      id: 'plain-id',
      text: '已将模型从 gpt-5.3 切换为 gpt-5.4',
    }))).toEqual({
      kind: 'model',
      text: '已将模型从 gpt-5.3 切换为 gpt-5.4',
    });

    expect(parseModelSwitchMessage(makeMessage({
      id: 'plain-coord-id',
      text: '已将主控从 Claude 切换为 Gemini',
    }))).toEqual({
      kind: 'coordinator',
      text: '已将主控从 Claude 切换为 Gemini',
    });
  });

  it('rejects non-lab, non-status, empty, or unrelated messages', () => {
    expect(parseModelSwitchMessage(makeMessage({ author: 'coordinator', id: 'x-model-switch', text: '已将模型切换为 a' }))).toBeNull();
    expect(parseModelSwitchMessage(makeMessage({ kind: 'text', id: 'x-model-switch', text: '已将模型切换为 a' }))).toBeNull();
    expect(parseModelSwitchMessage(makeMessage({ id: 'x-model-switch', text: '   ' }))).toBeNull();
    expect(parseModelSwitchMessage(makeMessage({ id: 'other-status', text: '执行者已开始运行' }))).toBeNull();
  });
});

describe('ModelSwitchDivider', () => {
  it('renders centered hairlines, model tooltip on keyboard focus, and zero inline styles', async () => {
    const user = userEvent.setup();
    const { container } = render(
      <HintProvider>
        <ModelSwitchDivider
          kind="model"
          text="已将模型切换为 gpt-5.4"
          anchorKey="message:m-1"
        />
      </HintProvider>,
    );

    const root = container.querySelector('.model-switch-divider')!;
    expect(root).toHaveAttribute('data-switch-kind', 'model');
    expect(root).toHaveAttribute('data-transcript-anchor', 'message:m-1');
    expect(root.querySelectorAll('.model-switch-line')).toHaveLength(2);
    expect(screen.getByText('已将模型切换为 gpt-5.4')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();
    expect(container.querySelector('style')).toBeNull();

    await user.tab();
    const infoBtn = screen.getByRole('button', { name: MODEL_SWITCH_TOOLTIP });
    expect(infoBtn).toHaveFocus();
    expect(await screen.findByRole('tooltip')).toHaveTextContent(MODEL_SWITCH_TOOLTIP);
  });

  it('renders runtime avatar when provided and coordinator tooltip copy', async () => {
    const user = userEvent.setup();
    const { container } = render(
      <HintProvider>
        <ModelSwitchDivider
          kind="coordinator"
          text="已将主控切换为 Claude Code"
          runtime="claude"
        />
      </HintProvider>,
    );

    expect(container.querySelector('.model-switch-avatar')).toHaveAttribute('data-runtime', 'claude');
    expect(container.querySelector('[style]')).toBeNull();

    await user.tab();
    expect(await screen.findByRole('tooltip')).toHaveTextContent(COORDINATOR_SWITCH_TOOLTIP);
  });
});
