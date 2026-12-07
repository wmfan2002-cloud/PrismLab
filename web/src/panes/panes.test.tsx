import { useEffect, useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import {
  KeptTabPanel,
  PANE_SHORTCUT_HINTS,
  SNAP_LAYOUT_PRESETS,
  usePaneShortcuts,
  type PaneShortcutTarget,
  type SnapLayoutPreset,
} from './index';

function StatefulCounterPane({
  name,
  onMount,
}: {
  name: string;
  onMount?: (name: string) => void;
}) {
  const [count, setCount] = useState(0);
  const [note, setNote] = useState('');

  useEffect(() => {
    onMount?.(name);
  }, [name, onMount]);

  return (
    <div>
      <button type="button" onClick={() => setCount(value => value + 1)}>
        {name} count: {count}
      </button>
      <input
        aria-label={`${name} note`}
        value={note}
        onChange={event => setNote(event.target.value)}
      />
    </div>
  );
}

function ShortcutHarness({
  onShortcut,
  enabled = true,
  extra,
}: {
  onShortcut: (target: PaneShortcutTarget, event: KeyboardEvent) => void;
  enabled?: boolean;
  extra?: React.ReactNode;
}) {
  usePaneShortcuts({ onShortcut, enabled });
  return <div data-testid="shortcut-harness">{extra}</div>;
}

describe('KeptTabPanel', () => {
  it('lazy-mounts children on first activation and preserves state across active -> inactive -> active', () => {
    const onMount = vi.fn();
    const { rerender } = render(
      <KeptTabPanel paneId="files" active={false} testId="files-panel">
        <StatefulCounterPane name="files" onMount={onMount} />
      </KeptTabPanel>,
    );

    // Not mounted until first activation
    expect(screen.queryByTestId('files-panel')).not.toBeInTheDocument();
    expect(onMount).not.toHaveBeenCalled();

    // Activate: mounts and exposes active state
    rerender(
      <KeptTabPanel paneId="files" active={true} testId="files-panel">
        <StatefulCounterPane name="files" onMount={onMount} />
      </KeptTabPanel>,
    );

    const panel = screen.getByTestId('files-panel') as HTMLDivElement & { inert: boolean };
    expect(onMount).toHaveBeenCalledTimes(1);
    expect(panel).toHaveAttribute('data-pane-state', 'active');
    expect(panel).toHaveAttribute('data-pane-id', 'files');
    expect(panel.hidden).toBe(false);
    expect(panel).not.toHaveAttribute('aria-hidden');
    expect(panel.inert).toBe(false);
    expect(panel).not.toHaveAttribute('inert');

    // Mutate local state inside the panel
    fireEvent.click(screen.getByRole('button', { name: 'files count: 0' }));
    fireEvent.click(screen.getByRole('button', { name: 'files count: 1' }));
    fireEvent.change(screen.getByLabelText('files note'), { target: { value: 'keep-me' } });
    expect(screen.getByRole('button', { name: 'files count: 2' })).toBeInTheDocument();

    // Deactivate: stays mounted, hidden + aria-hidden + inert applied
    rerender(
      <KeptTabPanel paneId="files" active={false} testId="files-panel">
        <StatefulCounterPane name="files" onMount={onMount} />
      </KeptTabPanel>,
    );

    const inactivePanel = screen.getByTestId('files-panel') as HTMLDivElement & { inert: boolean };
    expect(inactivePanel).toHaveAttribute('data-pane-state', 'inactive');
    expect(inactivePanel.hidden).toBe(true);
    expect(inactivePanel).toHaveAttribute('aria-hidden', 'true');
    expect(inactivePanel.inert).toBe(true);
    expect(inactivePanel).toHaveAttribute('inert');

    // Reactivate: state preserved, no remount, inert & hidden cleared
    rerender(
      <KeptTabPanel paneId="files" active={true} testId="files-panel">
        <StatefulCounterPane name="files" onMount={onMount} />
      </KeptTabPanel>,
    );

    expect(onMount).toHaveBeenCalledTimes(1);
    expect(panel).toHaveAttribute('data-pane-state', 'active');
    expect(panel.hidden).toBe(false);
    expect(panel).not.toHaveAttribute('aria-hidden');
    expect(panel.inert).toBe(false);
    expect(panel).not.toHaveAttribute('inert');
    expect(screen.getByRole('button', { name: 'files count: 2' })).toBeInTheDocument();
    expect(screen.getByLabelText('files note')).toHaveValue('keep-me');
  });

  it('mounts immediately in inactive inert state when eager is true', () => {
    const onMount = vi.fn();
    render(
      <KeptTabPanel paneId="browser" active={false} eager={true} testId="browser-panel">
        <StatefulCounterPane name="browser" onMount={onMount} />
      </KeptTabPanel>,
    );

    expect(onMount).toHaveBeenCalledTimes(1);
    const panel = screen.getByTestId('browser-panel') as HTMLDivElement & { inert: boolean };
    expect(panel).toHaveAttribute('data-pane-state', 'inactive');
    expect(panel.hidden).toBe(true);
    expect(panel).toHaveAttribute('aria-hidden', 'true');
    expect(panel.inert).toBe(true);
    expect(panel).toHaveAttribute('inert');
  });

  it('blurs focused descendants when transitioning to inactive and restores scroll position on reactivation', () => {
    const { rerender } = render(
      <KeptTabPanel paneId="diff" active={true} testId="diff-panel">
        <div data-testid="diff-scroller">
          <button type="button">focus-me</button>
        </div>
      </KeptTabPanel>,
    );

    const scroller = screen.getByTestId('diff-scroller');
    scroller.scrollTop = 180;
    scroller.scrollLeft = 24;
    fireEvent.scroll(scroller);

    const button = screen.getByRole('button', { name: 'focus-me' });
    button.focus();
    expect(document.activeElement).toBe(button);

    rerender(
      <KeptTabPanel paneId="diff" active={false} testId="diff-panel">
        <div data-testid="diff-scroller">
          <button type="button">focus-me</button>
        </div>
      </KeptTabPanel>,
    );

    expect(document.activeElement).not.toBe(button);

    // Simulate browser resetting scrollTop/scrollLeft while hidden (display: none)
    scroller.scrollTop = 0;
    scroller.scrollLeft = 0;

    rerender(
      <KeptTabPanel paneId="diff" active={true} testId="diff-panel">
        <div data-testid="diff-scroller">
          <button type="button">focus-me</button>
        </div>
      </KeptTabPanel>,
    );

    expect(scroller.scrollTop).toBe(180);
    expect(scroller.scrollLeft).toBe(24);
  });
});

describe('usePaneShortcuts', () => {
  it('fires for b/B/t/f/d/s and exports matching PANE_SHORTCUT_HINTS', () => {
    const onShortcut = vi.fn();
    render(<ShortcutHarness onShortcut={onShortcut} />);

    const pairs: Array<[string, PaneShortcutTarget]> = [
      ['b', 'browser'],
      ['B', 'browser'],
      ['t', 'timetravel'],
      ['T', 'timetravel'],
      ['f', 'files'],
      ['F', 'files'],
      ['d', 'diff'],
      ['D', 'diff'],
      ['s', 'summary'],
      ['S', 'summary'],
    ];

    for (const [key, expected] of pairs) {
      onShortcut.mockClear();
      const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true });
      window.dispatchEvent(event);
      expect(onShortcut).toHaveBeenCalledTimes(1);
      expect(onShortcut).toHaveBeenCalledWith(expected, event);
      expect(event.defaultPrevented).toBe(true);
    }

    expect(PANE_SHORTCUT_HINTS.browser.key).toBe('B');
    expect(PANE_SHORTCUT_HINTS.timetravel.key).toBe('T');
    expect(PANE_SHORTCUT_HINTS.files.key).toBe('F');
    expect(PANE_SHORTCUT_HINTS.diff.key).toBe('D');
    expect(PANE_SHORTCUT_HINTS.summary.key).toBe('S');
  });

  it('strictly ignores events inside <input>, <textarea>, <select>, and [contenteditable]', () => {
    const onShortcut = vi.fn();
    render(
      <ShortcutHarness
        onShortcut={onShortcut}
        extra={
          <>
            <input aria-label="text-input" />
            <textarea aria-label="text-area" />
            <select aria-label="select-box">
              <option value="a">A</option>
            </select>
            <div data-testid="ce-true" contentEditable="true" suppressContentEditableWarning>
              <span data-testid="ce-child">editable child</span>
            </div>
            <div
              data-testid="ce-empty"
              ref={node => {
                node?.setAttribute('contenteditable', '');
              }}
            >
              empty attr editable
            </div>
          </>
        }
      />,
    );

    const targets = [
      screen.getByLabelText('text-input'),
      screen.getByLabelText('text-area'),
      screen.getByLabelText('select-box'),
      screen.getByTestId('ce-true'),
      screen.getByTestId('ce-child'),
      screen.getByTestId('ce-empty'),
    ];

    for (const element of targets) {
      fireEvent.keyDown(element, { key: 'b' });
      fireEvent.keyDown(element, { key: 'F' });
    }

    // Also verify when focus is on input even if event is dispatched at window
    screen.getByLabelText('text-input').focus();
    fireEvent.keyDown(window, { key: 'd' });

    expect(onShortcut).not.toHaveBeenCalled();
  });

  it('strictly ignores events inside or behind open dialogs, modals, menus, and listboxes', () => {
    const onShortcut = vi.fn();
    const { rerender } = render(
      <ShortcutHarness
        onShortcut={onShortcut}
        extra={
          <div role="dialog" aria-label="settings-dialog">
            <button type="button">inside-dialog</button>
          </div>
        }
      />,
    );

    fireEvent.keyDown(screen.getByRole('button', { name: 'inside-dialog' }), { key: 'b' });
    fireEvent.keyDown(window, { key: 'f' });
    expect(onShortcut).not.toHaveBeenCalled();

    // Open native <dialog open>
    rerender(
      <ShortcutHarness
        onShortcut={onShortcut}
        extra={
          <dialog open>
            <button type="button">native-dialog-btn</button>
          </dialog>
        }
      />,
    );
    fireEvent.keyDown(screen.getByRole('button', { name: 'native-dialog-btn' }), { key: 't' });
    expect(onShortcut).not.toHaveBeenCalled();

    // aria-modal="true"
    rerender(
      <ShortcutHarness
        onShortcut={onShortcut}
        extra={
          <div aria-modal="true">
            <button type="button">modal-btn</button>
          </div>
        }
      />,
    );
    fireEvent.keyDown(screen.getByRole('button', { name: 'modal-btn' }), { key: 'd' });
    expect(onShortcut).not.toHaveBeenCalled();

    // role="menu"
    rerender(
      <ShortcutHarness
        onShortcut={onShortcut}
        extra={
          <div role="menu">
            <button type="button" role="menuitem">menu-item</button>
          </div>
        }
      />,
    );
    fireEvent.keyDown(screen.getByRole('menuitem', { name: 'menu-item' }), { key: 's' });
    expect(onShortcut).not.toHaveBeenCalled();

    // role="listbox"
    rerender(
      <ShortcutHarness
        onShortcut={onShortcut}
        extra={
          <div role="listbox" aria-label="model-list">
            <div role="option" aria-selected="false">opt-1</div>
          </div>
        }
      />,
    );
    fireEvent.keyDown(screen.getByRole('option', { name: 'opt-1' }), { key: 'b' });
    expect(onShortcut).not.toHaveBeenCalled();

    // Hidden/inert overlay inside inactive KeptTabPanel should NOT block global shortcuts
    rerender(
      <ShortcutHarness
        onShortcut={onShortcut}
        extra={
          <KeptTabPanel paneId="hidden-list" active={false} eager={true}>
            <div role="listbox" aria-label="inactive-list">
              <div role="option" aria-selected="false">hidden-opt</div>
            </div>
          </KeptTabPanel>
        }
      />,
    );
    fireEvent.keyDown(window, { key: 'b' });
    expect(onShortcut).toHaveBeenCalledTimes(1);
    expect(onShortcut).toHaveBeenCalledWith('browser', expect.any(KeyboardEvent));
  });

  it('strictly ignores modified shortcuts, repeats, defaultPrevented, IME composing, and enabled=false', () => {
    const onShortcut = vi.fn();
    const { rerender } = render(<ShortcutHarness onShortcut={onShortcut} enabled={true} />);

    // Modifiers
    fireEvent.keyDown(window, { key: 'b', ctrlKey: true });
    fireEvent.keyDown(window, { key: 'f', metaKey: true });
    fireEvent.keyDown(window, { key: 'd', altKey: true });

    // Repeat
    fireEvent.keyDown(window, { key: 's', repeat: true });

    // IME isComposing
    fireEvent.keyDown(window, { key: 't', isComposing: true });

    // IME compositionstart / compositionend lifecycle
    fireEvent.compositionStart(document);
    fireEvent.keyDown(window, { key: 'b' });
    fireEvent.compositionEnd(document);

    // defaultPrevented
    const prevented = new KeyboardEvent('keydown', { key: 'f', bubbles: true, cancelable: true });
    prevented.preventDefault();
    window.dispatchEvent(prevented);

    expect(onShortcut).not.toHaveBeenCalled();

    // After composition ends, regular key works again
    fireEvent.keyDown(window, { key: 's' });
    expect(onShortcut).toHaveBeenCalledTimes(1);
    expect(onShortcut).toHaveBeenCalledWith('summary', expect.any(KeyboardEvent));

    // enabled === false disables handling
    onShortcut.mockClear();
    rerender(<ShortcutHarness onShortcut={onShortcut} enabled={false} />);
    fireEvent.keyDown(window, { key: 'b' });
    expect(onShortcut).not.toHaveBeenCalled();
  });
});

describe('SNAP_LAYOUT_PRESETS + usePaneShortcuts + KeptTabPanel', () => {
  it('exposes focus / split / wide snap layout presets and preserves KeptTabPanel state across shortcut switches', () => {
    expect(SNAP_LAYOUT_PRESETS.map(item => item.id)).toEqual(['focus', 'split', 'wide']);

    function MultiPaneWorkbench() {
      const [activeTab, setActiveTab] = useState<PaneShortcutTarget>('summary');
      const [preset, setPreset] = useState<SnapLayoutPreset>('split');
      usePaneShortcuts({ onShortcut: target => setActiveTab(target) });

      return (
        <div>
          <div className="pane-snap-group" role="group" aria-label="布局预设">
            {SNAP_LAYOUT_PRESETS.map(item => (
              <button
                key={item.id}
                type="button"
                className="pane-snap-btn"
                aria-pressed={preset === item.id}
                onClick={() => setPreset(item.id)}
              >
                {item.label}
              </button>
            ))}
          </div>
          <KeptTabPanel
            paneId="summary"
            id="wb-panel-summary"
            ariaLabel="协作概览"
            active={activeTab === 'summary'}
            testId="panel-summary"
          >
            <StatefulCounterPane name="summary" />
          </KeptTabPanel>
          <KeptTabPanel
            paneId="files"
            id="wb-panel-files"
            ariaLabel="工作区文件"
            active={activeTab === 'files'}
            testId="panel-files"
          >
            <StatefulCounterPane name="files" />
          </KeptTabPanel>
        </div>
      );
    }

    render(<MultiPaneWorkbench />);

    fireEvent.click(screen.getByRole('button', { name: '宽工作区' }));
    expect(screen.getByRole('button', { name: '宽工作区' })).toHaveAttribute('aria-pressed', 'true');

    // Increment counter in summary, then press 'f' to jump to files
    fireEvent.click(screen.getByRole('button', { name: 'summary count: 0' }));
    expect(screen.queryByTestId('panel-files')).not.toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'f' });
    const filesPanel = screen.getByTestId('panel-files') as HTMLDivElement & { inert: boolean };
    const summaryPanel = screen.getByTestId('panel-summary') as HTMLDivElement & { inert: boolean };
    expect(filesPanel).toHaveAttribute('data-pane-state', 'active');
    expect(summaryPanel).toHaveAttribute('data-pane-state', 'inactive');
    expect(summaryPanel.inert).toBe(true);

    // Typing 's' inside files note input MUST NOT switch back to summary
    const filesInput = screen.getByLabelText('files note');
    filesInput.focus();
    fireEvent.keyDown(filesInput, { key: 's' });
    fireEvent.change(filesInput, { target: { value: 'src/panes' } });
    expect(filesPanel).toHaveAttribute('data-pane-state', 'active');

    // Blur input, press 'S' -> switches back to summary with count still at 1
    filesInput.blur();
    fireEvent.keyDown(window, { key: 'S' });
    expect(summaryPanel).toHaveAttribute('data-pane-state', 'active');
    expect(filesPanel).toHaveAttribute('data-pane-state', 'inactive');
    expect(filesPanel.inert).toBe(true);
    expect(screen.getByRole('button', { name: 'summary count: 1' })).toBeInTheDocument();
  });
});
