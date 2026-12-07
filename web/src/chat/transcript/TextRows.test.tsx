import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { legacyToolMessage } from '../../test/feedFixtures';
import AssistantText from './AssistantText';
import LegacyToolRow from './LegacyToolRow';

describe('legacy tool record', () => {
  it('shows the first line collapsed, the verbatim text expanded, and claims no status of its own', () => {
    const { container } = render(<LegacyToolRow message={legacyToolMessage}/>);
    const toggle = screen.getByRole('button', { name: /工具记录\s*工具结束：读取文件\s*旧格式记录/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false'); expect(container.querySelector('pre')).toBeNull();
    fireEvent.click(toggle); expect(toggle).toHaveAttribute('aria-expanded', 'true');
    const text = document.getElementById(toggle.getAttribute('aria-controls')!)!;
    expect(text.tagName).toBe('PRE'); expect(text.textContent).toBe(legacyToolMessage.text); expect(container.querySelector('h1')).toBeNull();
    expect(container.querySelector('.activity-row')).toHaveClass('tone-muted');
  });
  it('does not offer to expand a single-line record', () => {
    render(<LegacyToolRow message={{ id: 'one', text: '工具开始：Bash' }}/>);
    expect(screen.getByRole('button')).toBeDisabled(); expect(document.querySelector('.activity-chevron')).toBeNull();
  });
});

describe('assistant prose', () => {
  it('renders Markdown without a bubble and keeps the chat link and image rules', () => {
    const { container } = render(<AssistantText text={'**结论**：见 [文档](https://example.com/a) 与 [本地](javascript:alert(1))\n\n![架构图](https://example.com/x.png)'}/>);
    expect(container.querySelector('.assistant-text strong')).toHaveTextContent('结论');
    const link = screen.getByRole('link', { name: '文档' }); expect(link).toHaveAttribute('href', 'https://example.com/a'); expect(link).toHaveAttribute('rel', 'noopener noreferrer'); expect(link).toHaveAttribute('target', '_blank');
    expect(screen.queryByRole('link', { name: '本地' })).not.toBeInTheDocument(); expect(screen.getByText('本地')).toHaveClass('message-inert-link');
    expect(container.querySelector('img')).toBeNull(); expect(screen.getByText('[图片：架构图]')).toBeVisible();
    expect(container.querySelector('.assistant-text')).not.toHaveClass('streaming');
  });
  it('marks streaming prose with a CSS-only cursor class', () => {
    const { container } = render(<AssistantText text="正在检查" streaming/>);
    expect(container.querySelector('.assistant-text')).toHaveClass('streaming'); expect(container.querySelector('[style]')).toBeNull();
  });
});
