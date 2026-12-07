import { act, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import ChatMessage from './ChatMessage';
import AssistantText from './transcript/AssistantText';

const original = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
afterEach(() => { if (original) Object.defineProperty(navigator, 'clipboard', original); else Reflect.deleteProperty(navigator, 'clipboard'); });
function clipboard(writeText = vi.fn().mockResolvedValue(undefined)) { Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } }); return writeText; }

describe('Markdown code block copy', () => {
  it.each([
    ['```ts\n  const n = 1;  \n\treturn n;\n\n```', '  const n = 1;  \n\treturn n;\n\n'],
    ['```\r\n a \r\n\tb\r\n```', ' a \r\n\tb\r\n'],
    ['~~~~\n```inside```\n~~~~', '```inside```\n'],
    ['```\nline', 'line'],
    ['```\nline\n', 'line\n'],
    ['> ```js\n>   x\n> ```', '  x\n'],
    ['- ```js\n  x\n  ```', 'x\n'],
    ['```\n> ```\n', '> ```\n'],
    ['```\n```', ''],
    ['```\n\n```', '\n'],
  ])('copies only the exact code text of %j', async (text, expected) => {
    const write = clipboard(); const { container } = render(<AssistantText text={text}/>);
    expect(container.querySelector('pre code')?.textContent).toBe(expected);
    fireEvent.click(screen.getByRole('button', { name: '复制代码' }));
    expect(write).toHaveBeenCalledWith(expected);
    expect(await within(container.querySelector('.message-code-block') as HTMLElement).findByText('已复制')).toBeVisible();
  });

  it('keeps each block’s success and failure beside that block, while whole-message copy still works', async () => {
    const write = clipboard(vi.fn().mockRejectedValueOnce(new Error('denied')).mockResolvedValue(undefined));
    const text = '```js\none\n```\n\n```\ntwo\n```';
    const { container } = render(<ChatMessage author="助手" role="coordinator" content={text}/>);
    const [first, second] = [...container.querySelectorAll<HTMLElement>('.message-code-block')];
    fireEvent.click(within(first).getByRole('button', { name: '复制代码' }));
    expect(await within(first).findByText('复制未完成，请选中文字复制。')).toBeVisible();
    expect(within(second).getByRole('status')).toBeEmptyDOMElement();
    fireEvent.click(within(second).getByRole('button', { name: '复制代码' }));
    expect(await within(second).findByText('已复制')).toBeVisible();
    expect(within(first).getByRole('status')).toHaveTextContent('复制未完成');
    fireEvent.click(within(first).getByRole('button', { name: '复制代码' }));
    await within(first).findByText('已复制');
    fireEvent.click(screen.getByRole('button', { name: '复制消息' }));
    expect(write.mock.calls.map(([value]) => value)).toEqual(['one\n', 'two\n', 'one\n', text]);
  });

  it('does not add code controls to inline code, tables or the user’s plain text', () => {
    const text = '`inline`\n\n| Name | Value |\n| --- | --- |\n| x | `1` |';
    const { container, unmount } = render(<AssistantText text={text}/>);
    expect(container.querySelectorAll('table')).toHaveLength(1);
    expect(container.querySelectorAll('code')).toHaveLength(2);
    expect(screen.queryByRole('button', { name: '复制代码' })).not.toBeInTheDocument();
    unmount();
    render(<ChatMessage author="你" role="user" content={'```\nplain\n```'}/>);
    expect(screen.queryByRole('button', { name: '复制代码' })).not.toBeInTheDocument();
  });

  it('supports keyboard copy and leaves a long line in the block’s focusable scroll area', async () => {
    const user = userEvent.setup(); const write = clipboard();
    const text = 'x'.repeat(10000);
    const { container } = render(<AssistantText text={`\`\`\`\n${text}\n\`\`\``}/>);
    const button = screen.getByRole('button', { name: '复制代码' });
    button.focus(); await user.keyboard('{Enter}');
    expect(write).toHaveBeenCalledWith(`${text}\n`);
    expect(await within(container.querySelector('.message-code-block') as HTMLElement).findByText('已复制')).toBeVisible();
    expect(screen.getByLabelText('代码块')).toHaveAttribute('tabindex', '0');
    expect(container.querySelector('pre code')?.textContent).toBe(`${text}\n`);
  });

  it('copies the current streamed block and does not attach a late confirmation to its newer content', async () => {
    let resolve!: () => void;
    const write = clipboard(vi.fn().mockImplementationOnce(() => new Promise<void>(done => { resolve = done; })).mockResolvedValue(undefined));
    const { container, rerender } = render(<AssistantText text={'```js\nconst x'} streaming/>);
    const code = container.querySelector('pre');
    fireEvent.click(screen.getByRole('button', { name: '复制代码' }));
    expect(write).toHaveBeenCalledWith('const x');
    rerender(<AssistantText text={'```js\nconst x = 1;\n```'} streaming/>);
    expect(container.querySelector('pre')).toBe(code);
    await act(async () => resolve());
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
    expect(screen.queryByRole('button', { name: '复制消息' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '复制代码' }));
    expect(write).toHaveBeenLastCalledWith('const x = 1;\n');
    await screen.findByText('已复制');
  });
});
