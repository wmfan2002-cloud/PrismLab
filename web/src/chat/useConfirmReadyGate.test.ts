import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useConfirmReadyGate } from './useConfirmReadyGate';

function keyEvent(overrides: Partial<{ key: string; repeat: boolean; ctrlKey: boolean; metaKey: boolean; target: EventTarget | null; isComposing: boolean; keyCode: number }> = {}) {
  const preventDefault = vi.fn(); const stopPropagation = vi.fn();
  return { event: { key: 'Enter', repeat: false, ctrlKey: false, metaKey: false, target: document.body, preventDefault, stopPropagation, ...overrides }, preventDefault, stopPropagation };
}

describe('confirm ready gate', () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  it('stays unarmed for the guard window and then arms itself', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    expect(result.current.armed).toBe(false);
    act(() => { vi.advanceTimersByTime(349); }); expect(result.current.armed).toBe(false);
    act(() => { vi.advanceTimersByTime(1); }); expect(result.current.armed).toBe(true);
  });

  it('swallows the Enter that arrives with the dialog and reports why', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    const press = keyEvent();
    act(() => { expect(result.current.guardKeyDown(press.event)).toBe(true); });
    expect(press.preventDefault).toHaveBeenCalledOnce(); expect(press.stopPropagation).toHaveBeenCalledOnce();
    expect(result.current).toMatchObject({ armed: false, swallowed: true });
  });

  it('keeps swallowing a held Enter after the window and lets a fresh press through', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    act(() => { vi.advanceTimersByTime(400); }); expect(result.current.armed).toBe(true);
    const held = keyEvent({ repeat: true });
    act(() => { expect(result.current.guardKeyDown(held.event)).toBe(true); }); expect(held.preventDefault).toHaveBeenCalledOnce();
    const fresh = keyEvent();
    act(() => { expect(result.current.guardKeyDown(fresh.event)).toBe(false); }); expect(fresh.preventDefault).not.toHaveBeenCalled();
  });

  it('swallows a Space still down when the dialog opens, including its keyup activation', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    const down = keyEvent({ key: ' ' }); const up = keyEvent({ key: ' ' });
    act(() => { expect(result.current.guardKeyDown(down.event)).toBe(true); expect(result.current.guardKeyUp(up.event)).toBe(true); });
    expect(up.preventDefault).toHaveBeenCalledOnce();
  });

  it('swallows the keyup of a held Space that was swallowed after the gate opened', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    act(() => { vi.advanceTimersByTime(400); }); expect(result.current.armed).toBe(true);
    const heldDown = keyEvent({ key: ' ', repeat: true }); const heldUp = keyEvent({ key: ' ' });
    act(() => { expect(result.current.guardKeyDown(heldDown.event)).toBe(true); expect(result.current.guardKeyUp(heldUp.event)).toBe(true); });
    expect(heldUp.preventDefault).toHaveBeenCalledOnce(); expect(heldUp.stopPropagation).toHaveBeenCalledOnce();
    const freshSpaceDown = keyEvent({ key: ' ' }); const freshSpaceUp = keyEvent({ key: ' ' });
    act(() => { expect(result.current.guardKeyDown(freshSpaceDown.event)).toBe(false); expect(result.current.guardKeyUp(freshSpaceUp.event)).toBe(false); });
  });

  it('forgets a swallowed Space when another approval opens', () => {
    const { result, rerender } = renderHook(({ id }) => useConfirmReadyGate(id), { initialProps: { id: 'approval-one' } });
    act(() => { vi.advanceTimersByTime(400); });
    act(() => { expect(result.current.guardKeyDown(keyEvent({ key: ' ', repeat: true }).event)).toBe(true); });
    rerender({ id: 'approval-two' });
    const up = keyEvent({ key: ' ' });
    act(() => { vi.advanceTimersByTime(400); });
    act(() => { expect(result.current.guardKeyUp(up.event)).toBe(false); });
  });

  it('does not swallow a fresh Space after a held one lost its keyup', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    act(() => { vi.advanceTimersByTime(400); });
    act(() => { expect(result.current.guardKeyDown(keyEvent({ key: ' ', repeat: true }).event)).toBe(true); });
    const freshDown = keyEvent({ key: ' ' }); const freshUp = keyEvent({ key: ' ' });
    act(() => { expect(result.current.guardKeyDown(freshDown.event)).toBe(false); });
    act(() => { expect(result.current.guardKeyUp(freshUp.event)).toBe(false); });
    expect(freshUp.preventDefault).not.toHaveBeenCalled();
  });

  it('never treats an IME composition key as a decision', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    const composingDown = keyEvent({ isComposing: true }); const composingUp = keyEvent({ key: ' ', isComposing: true });
    const legacyDown = keyEvent({ keyCode: 229 }); const legacyUp = keyEvent({ key: ' ', keyCode: 229 });
    act(() => {
      expect(result.current.guardKeyDown(composingDown.event)).toBe(false);
      expect(result.current.guardKeyDown(legacyDown.event)).toBe(false);
      expect(result.current.guardKeyUp(composingUp.event)).toBe(false);
      expect(result.current.guardKeyUp(legacyUp.event)).toBe(false);
    });
    expect(result.current.swallowed).toBe(false);
  });

  it('never blocks typing, Escape or Tab', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    const textarea = document.createElement('textarea');
    const typing = keyEvent({ target: textarea }); const space = keyEvent({ key: ' ', target: textarea });
    act(() => { expect(result.current.guardKeyDown(typing.event)).toBe(false); expect(result.current.guardKeyDown(space.event)).toBe(false); });
    for (const key of ['Escape', 'Tab']) { const other = keyEvent({ key }); act(() => { expect(result.current.guardKeyDown(other.event)).toBe(false); }); }
    const chord = keyEvent({ target: textarea, ctrlKey: true });
    act(() => { expect(result.current.guardKeyDown(chord.event)).toBe(false); });
    expect(chord.preventDefault).not.toHaveBeenCalled();
  });

  it('accepts Ctrl/Cmd+Enter only from a field explicitly bound to confirm', () => {
    const { result } = renderHook(() => useConfirmReadyGate('approval-one'));
    const bound = document.createElement('textarea'); bound.setAttribute('data-confirm-chord', '');
    for (const modifier of [{ ctrlKey: true }, { metaKey: true }]) {
      const chord = keyEvent({ target: bound, ...modifier });
      act(() => { expect(result.current.guardKeyDown(chord.event)).toBe(true); });
      expect(chord.preventDefault).toHaveBeenCalledOnce();
    }
  });

  it('restarts the guard and clears the hint when another approval opens', () => {
    const { result, rerender } = renderHook(({ id }) => useConfirmReadyGate(id), { initialProps: { id: 'approval-one' } });
    act(() => { result.current.guardKeyDown(keyEvent().event); });
    act(() => { vi.advanceTimersByTime(400); });
    expect(result.current).toMatchObject({ armed: true, swallowed: true });
    rerender({ id: 'approval-two' });
    expect(result.current).toMatchObject({ armed: false, swallowed: false });
    act(() => { vi.advanceTimersByTime(400); });
    expect(result.current.armed).toBe(true);
  });

  it('clears its pending timer on unmount', () => {
    const { unmount } = renderHook(() => useConfirmReadyGate('approval-one'));
    const pending = vi.getTimerCount();
    unmount();
    expect(vi.getTimerCount()).toBe(pending - 1);
  });
});
