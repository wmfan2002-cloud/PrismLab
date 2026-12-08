import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { feedInstances, feedMessage, feedResponse } from '../test/feedFixtures';
import { applyFeed, emptyFeed } from './feed/feedStore';
import MessageView from './MessageView';
import { questionPromptMessage } from './QuestionPromptCard';
import Transcript from './transcript/Transcript';
import type { Message, QuestionRecord } from './types';

const SAMPLE_ID = 'call-turn-00112233445566778899aabbccddeeff-37';
const SAMPLE_PAYLOAD = JSON.stringify({
  allow_custom: true,
  dependent_work: null,
  options: [
    {
      description: '保留原任务，待额度恢复后继续原 Task，不新建替代任务',
      label: '等待额度恢复后重试',
    },
    {
      description: '将剩余步骤转派给当前可用的其他执行器完成',
      label: '改用其他执行器继续',
    },
    {
      description: '仅验收已完成部分的输出，稍后再补跑剩余分支',
      label: '仅验证已完成输出',
    },
  ],
  question: '某个执行器因额度不足（quota_exceeded）无法启动，其他任务仍在运行。该分支如何处理？',
  question_id: SAMPLE_ID,
});

function sampleMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: SAMPLE_ID,
    sequence: '35',
    author: 'coordinator',
    instance_id: 'claude-one',
    task_id: null,
    run_id: null,
    kind: 'question',
    text: SAMPLE_PAYLOAD,
    display_text: null,
    delivery: 'processed',
    delivery_applicable: false,
    recipient: null,
    turn_id: null,
    ...overrides,
  };
}

describe('QuestionPromptCard and questionPromptMessage', () => {
  it('parses structured Lab question payloads and rejects unrecognized fields', () => {
    const parsed = questionPromptMessage(sampleMessage());
    expect(parsed).not.toBeNull();
    expect(parsed?.question).toContain('该分支如何处理？');
    expect(parsed?.options).toHaveLength(3);
    expect(parsed?.options[0].label).toBe('等待额度恢复后重试');
    expect(parsed?.allowCustom).toBe(true);
    expect(parsed?.hasStructuredFields).toBe(true);

    expect(questionPromptMessage(sampleMessage({
      text: '{"question":"缺少字段","unrecognized":true}',
    }))).toBeNull();
    expect(questionPromptMessage(sampleMessage({
      text: JSON.stringify({ question_id: 'wrong-id', question: 'id 不匹配' }),
    }))).toBeNull();
  });

  it('renders structured options cleanly instead of raw JSON even when display_text is null', () => {
    const { container } = render(<MessageView message={sampleMessage()} instances={feedInstances} />);
    expect(screen.getByText('某个执行器因额度不足（quota_exceeded）无法启动，其他任务仍在运行。该分支如何处理？')).toBeVisible();
    expect(screen.getByText('等待额度恢复后重试')).toBeVisible();
    expect(screen.getByText('改用其他执行器继续')).toBeVisible();
    expect(screen.getByText('仅验证已完成输出')).toBeVisible();
    expect(container.textContent).not.toContain('allow_custom');
    expect(container.textContent).not.toContain(SAMPLE_ID);
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('shows live open action button and settled custom/option answers in Transcript', () => {
    const openQuestion = vi.fn();
    const record = feedMessage({
      id: SAMPLE_ID,
      sequence: '35',
      rev: '35',
      author: 'coordinator',
      instance_id: 'claude-one',
      kind: 'question',
      text: SAMPLE_PAYLOAD,
      display_text: null,
      turn_id: null,
    });
    const feed = applyFeed(emptyFeed, feedResponse({ rev: '35', messages: [record] }));
    const openRecord: QuestionRecord = {
      id: SAMPLE_ID,
      task_id: null,
      run_id: null,
      instance_id: 'claude-one',
      revision: null,
      dependent_work: '协作复核阶段',
      question: '某个执行器因额度不足（quota_exceeded）无法启动，其他任务仍在运行。该分支如何处理？',
      options: JSON.parse(SAMPLE_PAYLOAD).options,
      allow_custom: true,
      answer: null,
      answered_by: null,
      answers: [],
    };
    const { rerender } = render(
      <Transcript
        feed={feed}
        scope="main"
        instances={feedInstances}
        questions={[openRecord]}
        onOpenQuestion={openQuestion}
      />,
    );
    expect(screen.getByText('等待回答')).toBeVisible();
    expect(screen.getByText('等待中：协作复核阶段')).toBeVisible();
    expect(screen.getByText('支持自定义回复')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '回答这个问题' }));
    expect(openQuestion).toHaveBeenCalledWith(SAMPLE_ID);

    // Custom answer settled in questionHistory
    const answeredCustom: QuestionRecord = {
      ...openRecord,
      answer: '已切换备用模型，请继续重试原任务',
      answered_by: 'user',
    };
    rerender(
      <Transcript
        feed={feed}
        scope="main"
        instances={feedInstances}
        questions={[]}
        questionHistory={[answeredCustom]}
        onOpenQuestion={openQuestion}
      />,
    );
    expect(screen.getByText('已回答')).toBeVisible();
    expect(screen.getByText('已切换备用模型，请继续重试原任务')).toBeVisible();
    expect(screen.queryByRole('button', { name: '回答这个问题' })).not.toBeInTheDocument();

    // Option-matched answer highlights the picked option
    const answeredOption: QuestionRecord = {
      ...openRecord,
      answer: '等待额度恢复后重试',
      answered_by: 'user',
    };
    rerender(
      <Transcript
        feed={feed}
        scope="main"
        instances={feedInstances}
        questions={[]}
        questionHistory={[answeredOption]}
        onOpenQuestion={openQuestion}
      />,
    );
    expect(screen.getByText('已选')).toBeVisible();
  });
});
