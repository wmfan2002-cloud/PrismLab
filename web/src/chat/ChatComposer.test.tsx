import { createRef, useState } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import ChatComposer, { LONG_PASTE_ATTACH_THRESHOLD, PRISMLAB_WORKSPACE_FILE_MIME } from './ChatComposer';
import { clearPromptHistory, loadPromptHistory } from './promptSnippets';
import {
  COMPOSER_SHORTCUT_EVENT,
  dispatchComposerShortcut,
  type ComposerShortcutAction,
} from '../search/commands';
import { clearToastHistory, getToastHistory } from '../ui/ToastHost';
import { updateAppPreferences } from '../settings/preferences';

async function readFileText(file: File): Promise<string> {
  if (typeof file.text === 'function') return file.text();
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ''));
    reader.onerror = () => reject(reader.error ?? new Error('Failed to read File'));
    reader.readAsText(file, 'utf-8');
  });
}

describe('compact chat composer', () => {
  const props = () => ({ value: '', onChange: vi.fn(), onSend: vi.fn(), onStop: vi.fn(), canSend: true, canStop: true });

  afterEach(() => {
    clearToastHistory();
    updateAppPreferences({ progressOrb: false });
  });

  it('starts with one line, preserves controlled long drafts, keeps the external input ref and icon-only stop accessible name', () => {
    const inputRef = createRef<HTMLTextAreaElement>();
    const base = props();
    const { rerender } = render(<ChatComposer {...base} inputRef={inputRef} coordinatorLabel={'长名称'.repeat(20)}/>);
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' });
    expect(input).toHaveAttribute('rows', '1');
    expect(input).toHaveAttribute('placeholder', '描述目标或继续讨论…');
    expect(inputRef.current).toBe(input);
    const longDraft = Array.from({ length: 30 }, (_, index) => `第 ${index + 1} 条要求`).join('\n');
    rerender(<ChatComposer {...base} value={longDraft} inputRef={inputRef}/>);
    expect(input).toHaveValue(longDraft);
    expect(screen.getByRole('button', { name: '发送消息' })).toBeEnabled();
    const stopButton = screen.getByRole('button', { name: '停止本轮' });
    expect(stopButton).toBeEnabled();
    expect(stopButton).toHaveAttribute('title', '停止本轮');
    expect(stopButton.querySelector('span.sr-only')).toHaveTextContent('停止本轮');
    rerender(<ChatComposer {...base} value="短草稿" inputRef={inputRef}/>);
    expect(input).toHaveValue('短草稿');
    expect(input).toHaveAttribute('rows', '1');
  });

  it('toggles queue intent cleanly without adding a visible help row or submitting', () => {
    const base = props(); const intent = vi.fn();
    const { container } = render(<ChatComposer {...base} value="补充条件" running onIntent={intent}/>);
    const queueToggle = screen.getByRole('button', { name: '暂存待发' });
    expect(queueToggle).toHaveAttribute('aria-pressed', 'false');
    expect(queueToggle).toHaveAttribute('title', '暂存待发');
    expect(container.querySelector('.composer-caption')).toBeNull();
    fireEvent.click(queueToggle);
    expect(intent).toHaveBeenCalledWith('queue');
    expect(base.onSend).not.toHaveBeenCalled();
  });

  it('keeps edit cancellation, resource and model entry points separate from save and stop', () => {
    const base = props(); const cancel = vi.fn(); const resources = vi.fn(); const model = vi.fn();
    render(<ChatComposer {...base} value="修改后的草稿" running editing={1} onIntent={vi.fn()} onCancelEdit={cancel} onOpenResources={resources} selectors={<button type="button" onClick={model}>选择测试模型</button>}/>);
    expect(screen.queryByRole('button', { name: '暂存待发' })).not.toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('正在编辑第 2 条待发送草稿');
    fireEvent.click(screen.getByRole('button', { name: '选择测试模型' }));
    fireEvent.click(screen.getByRole('button', { name: '添加资源' }));
    fireEvent.click(screen.getByRole('button', { name: '取消编辑' }));
    expect(model).toHaveBeenCalledOnce(); expect(resources).toHaveBeenCalledOnce(); expect(cancel).toHaveBeenCalledOnce();
    expect(base.onSend).not.toHaveBeenCalled(); expect(base.onStop).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '保存待发送草稿' }));
    expect(base.onSend).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '停止本轮' }));
    expect(base.onStop).toHaveBeenCalledOnce();
  });

  it('does not render an abrupt bare 按需 pill in the composer footer bar when resourceMode is on_demand', () => {
    const base = props();
    const { rerender } = render(
      <ChatComposer
        {...base}
        resourceMode="on_demand"
        renderToolbox={() => <button type="button" aria-label="添加内容或协作工具">+</button>}
        onOpenResources={vi.fn()}
      />,
    );
    expect(screen.queryByText('按需')).not.toBeInTheDocument();
    expect(screen.queryByText('MCP 按需加载')).not.toBeInTheDocument();

    rerender(<ChatComposer {...base} resourceMode="on_demand" onOpenResources={vi.fn()} />);
    expect(screen.queryByText('按需')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '添加资源' })).toBeVisible();
  });

  it('auto-converts long pasted plain text (>= 8,000 chars) into a UTF-8 .txt attachment instead of truncating', async () => {
    const base = props();
    const onAttachFiles = vi.fn();
    render(<ChatComposer {...base} onAttachFiles={onAttachFiles}/>);
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' });
    const longText = `StackTrace:\n${'A'.repeat(LONG_PASTE_ATTACH_THRESHOLD + 250)}`;

    const pasteEvent = new Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(pasteEvent, 'clipboardData', {
      value: {
        files: [],
        types: ['text/plain'],
        getData: (type: string) => (type === 'text/plain' ? longText : ''),
      },
    });
    input.dispatchEvent(pasteEvent);

    expect(pasteEvent.defaultPrevented).toBe(true);
    expect(onAttachFiles).toHaveBeenCalledOnce();
    const [files] = onAttachFiles.mock.calls[0] as [File[]];
    expect(files).toHaveLength(1);
    expect(files[0].name).toMatch(/^pasted-text-\d{6}\.txt$/);
    expect(files[0].type).toBe('text/plain;charset=utf-8');
    expect(await readFileText(files[0])).toBe(longText);
    expect(base.onChange).not.toHaveBeenCalled();
    expect(getToastHistory()[0]?.message).toBe(
      `粘贴内容较长（${longText.length.toLocaleString()} 字），已转为文本附件`,
    );
  });

  it('also converts pasted plain text >= 2,000 chars when draft + paste exceeds 14,000 chars, and falls back safely without onAttachFiles', () => {
    const base = props();
    const onAttachFiles = vi.fn();
    const existingDraft = 'D'.repeat(12500);
    const pastedChunk = 'P'.repeat(2100);
    const { rerender } = render(<ChatComposer {...base} value={existingDraft} onAttachFiles={onAttachFiles}/>);
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' });

    const overflowPaste = new Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(overflowPaste, 'clipboardData', {
      value: {
        files: [],
        types: ['text/plain'],
        getData: (type: string) => (type === 'text/plain' ? pastedChunk : ''),
      },
    });
    input.dispatchEvent(overflowPaste);
    expect(overflowPaste.defaultPrevented).toBe(true);
    expect(onAttachFiles).toHaveBeenCalledOnce();

    rerender(<ChatComposer {...base} value={existingDraft}/>);
    const fallbackPaste = new Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(fallbackPaste, 'clipboardData', {
      value: {
        files: [],
        types: ['text/plain'],
        getData: (type: string) => (type === 'text/plain' ? 'X'.repeat(LONG_PASTE_ATTACH_THRESHOLD + 100) : ''),
      },
    });
    input.dispatchEvent(fallbackPaste);
    expect(fallbackPaste.defaultPrevented).toBe(false);
  });

  it('highlights on workspace-file drag and references the dropped file via fileMentions or draft fallback', () => {
    const base = props();
    const onPickFile = vi.fn(() => true);
    const { container, rerender } = render(
      <ChatComposer
        {...base}
        value="请检查"
        fileMentions={{ items: [], status: 'ready', onOpen: vi.fn(), onPick: onPickFile }}
      />,
    );
    const shell = container.querySelector('.composer-nested-shell') as HTMLElement;
    const payload = JSON.stringify({ path: 'src/experiment.py', name: 'experiment.py' });
    const dragData = {
      types: [PRISMLAB_WORKSPACE_FILE_MIME, 'text/plain'],
      dropEffect: 'none',
      files: [],
      getData: (type: string) => (type === PRISMLAB_WORKSPACE_FILE_MIME ? payload : '@src/experiment.py'),
    };

    fireEvent.dragOver(shell, { dataTransfer: dragData });
    expect(shell).toHaveClass('dragging');
    expect(dragData.dropEffect).toBe('copy');

    fireEvent.drop(shell, { dataTransfer: dragData });
    expect(shell).not.toHaveClass('dragging');
    expect(onPickFile).toHaveBeenCalledWith({ path: 'src/experiment.py' }, '请检查 @src/experiment.py ');
    expect(base.onChange).not.toHaveBeenCalled();

    rerender(<ChatComposer {...base} value="查看"/>);
    fireEvent.drop(shell, { dataTransfer: dragData });
    expect(base.onChange).toHaveBeenCalledWith('查看 @src/experiment.py ', {
      start: 2,
      end: 2,
      inputType: 'insertText',
    });
  });

  it('responds to COMPOSER_SHORTCUT_EVENT and focused textarea shortcuts for model picker, effort cycling and mode toggle', () => {
    const onModelClick = vi.fn();
    const onEffortSelect = vi.fn();
    const onModeSwitch = vi.fn();

    function Harness({ locked = false, hidden = false }: { locked?: boolean; hidden?: boolean }) {
      const [effortOpen, setEffortOpen] = useState(false);
      const [effortIdx, setEffortIdx] = useState(0);
      const [modeOpen, setModeOpen] = useState(false);
      const [mode, setMode] = useState<'automatic' | 'fine'>('automatic');
      const efforts = ['low', 'medium', 'high'];

      return (
        <div hidden={hidden}>
          <ChatComposer
            {...props()}
            locked={locked}
            selectors={
              <div className="composer-selectors composer-unified-trigger">
                <button type="button" className="composer-unified-seg composer-unified-model" onClick={onModelClick}>
                  GPT-5
                </button>
                <button
                  type="button"
                  className="composer-effort-pill"
                  aria-expanded={effortOpen}
                  onClick={() => setEffortOpen(true)}
                >
                  {efforts[effortIdx]}
                </button>
              </div>
            }
            modeControl={
              <button
                type="button"
                className="composer-mode composer-tray-btn"
                data-mode={mode}
                aria-expanded={modeOpen}
                onClick={() => setModeOpen(true)}
              >
                {mode === 'fine' ? '精细' : '自动'}
              </button>
            }
          />
          {effortOpen && (
            <div className="effort-popover" role="dialog">
              {efforts.map((level, index) => (
                <button
                  key={level}
                  type="button"
                  className={`effort-slider-tick-btn${index === effortIdx ? ' is-active' : ''}`}
                  onClick={() => {
                    setEffortIdx(index);
                    onEffortSelect(level);
                  }}
                >
                  {level}
                </button>
              ))}
            </div>
          )}
          {modeOpen && (
            <div className="mode-popover" role="dialog">
              {(['automatic', 'fine'] as const).map(option => (
                <button
                  key={option}
                  type="button"
                  role="menuitemradio"
                  data-mode={option}
                  aria-checked={mode === option}
                  onClick={() => {
                    setMode(option);
                    setModeOpen(false);
                    onModeSwitch(option);
                  }}
                >
                  {option}
                </button>
              ))}
            </div>
          )}
        </div>
      );
    }

    const pendingFrames: FrameRequestCallback[] = [];
    const rafSpy = vi.spyOn(window, 'requestAnimationFrame').mockImplementation(callback => {
      pendingFrames.push(callback);
      return pendingFrames.length;
    });
    const flushFrames = () => {
      while (pendingFrames.length > 0) {
        const cb = pendingFrames.shift()!;
        cb(0);
      }
    };

    try {
      const { rerender } = render(<Harness/>);

      act(() => {
        dispatchComposerShortcut('modelPicker');
      });
      expect(onModelClick).toHaveBeenCalledTimes(1);

      act(() => {
        dispatchComposerShortcut('cycleEffort');
      });
      act(() => {
        flushFrames();
      });
      expect(onEffortSelect).toHaveBeenLastCalledWith('medium');

      act(() => {
        window.dispatchEvent(new CustomEvent<{ action: ComposerShortcutAction }>(COMPOSER_SHORTCUT_EVENT, {
          detail: { action: 'cycleEffort' },
        }));
      });
      expect(onEffortSelect).toHaveBeenLastCalledWith('high');

      act(() => {
        dispatchComposerShortcut('cycleEffort');
      });
      expect(onEffortSelect).toHaveBeenLastCalledWith('low');

      act(() => {
        dispatchComposerShortcut('toggleMode');
      });
      act(() => {
        flushFrames();
      });
      expect(onModeSwitch).toHaveBeenLastCalledWith('fine');

      const input = screen.getByRole('textbox', { name: '发送给主控的消息' });
      const keyEvent = new KeyboardEvent('keydown', { key: 'M', ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true });
      fireEvent(input, keyEvent);
      expect(keyEvent.defaultPrevented).toBe(true);
      expect(onModelClick).toHaveBeenCalledTimes(2);

      // Hidden or locked composer ignores global composer shortcut events.
      rerender(<Harness hidden/>);
      act(() => {
        dispatchComposerShortcut('modelPicker');
      });
      expect(onModelClick).toHaveBeenCalledTimes(2);

      rerender(<Harness locked/>);
      act(() => {
        dispatchComposerShortcut('modelPicker');
      });
      expect(onModelClick).toHaveBeenCalledTimes(2);
    } finally {
      rafSpy.mockRestore();
    }
  });

  it('skips prompt history recording for /btw commands while keeping normal messages recorded', () => {
    const scope = 'test-project:btw-history-scope';
    clearPromptHistory(scope);
    const onSend = vi.fn();
    const { rerender } = render(
      <ChatComposer
        {...props()}
        value="/btw"
        onSend={onSend}
        historyScopeKey={scope}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: '发送消息' }));
    expect(onSend).toHaveBeenCalledTimes(1);
    expect(loadPromptHistory(scope)).toEqual([]);

    rerender(
      <ChatComposer
        {...props()}
        value="/btw 当前进度是什么？"
        onSend={onSend}
        historyScopeKey={scope}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: '发送消息' }));
    expect(onSend).toHaveBeenCalledTimes(2);
    expect(loadPromptHistory(scope)).toEqual([]);

    rerender(
      <ChatComposer
        {...props()}
        value="普通主对话消息"
        onSend={onSend}
        historyScopeKey={scope}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: '发送消息' }));
    expect(onSend).toHaveBeenCalledTimes(3);
    expect(loadPromptHistory(scope)).toEqual(['普通主对话消息']);
    clearPromptHistory(scope);
  });

  it('selects /btw quick command on Tab in SlashCommandMenu without opening the Resource Library', () => {
    const onRunCommand = vi.fn();
    const onBrowseLibrary = vi.fn();
    const onOpenResources = vi.fn();

    function SlashHarness() {
      const [value, setValue] = useState('');
      return (
        <ChatComposer
          {...props()}
          value={value}
          onChange={setValue}
          onOpenResources={onOpenResources}
          slashCommands={{
            resources: [],
            status: 'ready',
            onOpen: vi.fn(),
            onRunCommand,
            onPickResource: vi.fn(),
            onBrowseLibrary,
          }}
        />
      );
    }

    render(<SlashHarness />);
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' });
    fireEvent.change(input, { target: { value: '/btw', selectionStart: 4, selectionEnd: 4 } });

    expect(screen.getByRole('option', { name: /旁路提问/ })).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(input, { key: 'Tab' });

    expect(onRunCommand).toHaveBeenCalledWith('btw');
    expect(onBrowseLibrary).not.toHaveBeenCalled();
    expect(onOpenResources).not.toHaveBeenCalled();
    expect(input).toHaveValue('');
  });

  it('shows only the running circular stop button while idle, and reveals send beside stop when typing a follow-up', () => {
    const base = props();
    const { rerender } = render(<ChatComposer {...base} value="" running stopLabel="停止此对话"/>);
    const stopButton = screen.getByRole('button', { name: '停止此对话' });
    expect(stopButton).toHaveClass('composer-stop');
    expect(stopButton).toHaveAttribute('data-running', 'true');
    expect(stopButton.querySelector('span.sr-only')).toHaveTextContent('停止此对话');
    expect(screen.queryByRole('button', { name: '发送消息' })).not.toBeInTheDocument();

    rerender(<ChatComposer {...base} value="下一条补充消息" running stopLabel="停止此对话"/>);
    expect(screen.getByRole('button', { name: '停止此对话' })).toBeVisible();
    expect(screen.getByRole('button', { name: '发送消息' })).toBeEnabled();
  });

  it('matches native agent commands like /compact by slug or Chinese alias and inserts /compact on Tab', () => {
    const onRunCommand = vi.fn();
    const onBrowseLibrary = vi.fn();

    function NativeSlashHarness() {
      const [value, setValue] = useState('');
      return (
        <ChatComposer
          {...props()}
          value={value}
          onChange={setValue}
          slashCommands={{
            runtimeLabel: 'Claude Code',
            nativeCommands: [
              {
                name: 'compact',
                description: '压缩当前会话上下文，保留核心工作记忆',
                argument_hint: '[focus]',
                kind: 'command',
              },
              {
                name: 'review',
                description: '审查当前代码改动',
                kind: 'command',
              },
            ],
            resources: [],
            status: 'ready',
            onOpen: vi.fn(),
            onRunCommand,
            onPickResource: vi.fn(),
            onBrowseLibrary,
          }}
        />
      );
    }

    render(<NativeSlashHarness />);
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' });

    fireEvent.change(input, { target: { value: '/com', selectionStart: 4, selectionEnd: 4 } });
    expect(screen.getByText('Claude Code 原生命令')).toBeVisible();
    const compactOption = screen.getByRole('option', { name: /\/compact/ });
    expect(compactOption).toHaveAttribute('aria-selected', 'true');
    expect(compactOption).toHaveTextContent('[focus]');

    fireEvent.keyDown(input, { key: 'Tab' });
    expect(input).toHaveValue('/compact ');
    expect(onRunCommand).not.toHaveBeenCalled();
    expect(onBrowseLibrary).not.toHaveBeenCalled();

    // Chinese alias search `/压缩` also surfaces `/compact`.
    fireEvent.change(input, { target: { value: '/压缩', selectionStart: 3, selectionEnd: 3 } });
    expect(screen.getByRole('option', { name: /\/compact/ })).toHaveAttribute('aria-selected', 'true');

    // Workbench `/new` and `/model` quick commands work cleanly.
    fireEvent.change(input, { target: { value: '/new', selectionStart: 4, selectionEnd: 4 } });
    expect(screen.getByRole('option', { name: /新建对话/ })).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(input, { key: 'Tab' });
    expect(onRunCommand).toHaveBeenCalledWith('new');

    fireEvent.change(input, { target: { value: '/model', selectionStart: 6, selectionEnd: 6 } });
    expect(screen.getByRole('option', { name: /切换模型/ })).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(input, { key: 'Tab' });
    expect(onRunCommand).toHaveBeenCalledWith('model');
  });

  it('mounts ProgressOrb beside stop only when progressOrb preference and running are both enabled, with zero inline styles', () => {
    const clearRect = vi.fn();
    const arc = vi.fn();
    const fill = vi.fn();
    const getContextSpy = vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
      clearRect,
      beginPath: vi.fn(),
      arc,
      fill,
      createRadialGradient: () => ({ addColorStop: vi.fn() }),
      fillStyle: '',
    } as unknown as CanvasRenderingContext2D);
    try {
      const base = props();
      const { container, rerender } = render(<ChatComposer {...base} running/>);
      expect(screen.queryByTestId('progress-orb')).not.toBeInTheDocument();

      act(() => {
        updateAppPreferences({ progressOrb: true });
      });
      const orb = screen.getByTestId('progress-orb');
      expect(orb).toBeVisible();
      expect(orb.querySelector('canvas.progress-orb-canvas')).not.toBeNull();
      expect(container.querySelectorAll('[style]').length).toBe(0);

      rerender(<ChatComposer {...base} running={false}/>);
      expect(screen.queryByTestId('progress-orb')).not.toBeInTheDocument();
    } finally {
      getContextSpy.mockRestore();
    }
  });
});
