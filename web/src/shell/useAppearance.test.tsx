import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

async function loadUseAppearance() {
  vi.resetModules();
  return (await import('./useAppearance')).useAppearance;
}

afterEach(() => { cleanup(); localStorage.clear(); delete document.documentElement.dataset.theme; });

describe('local appearance', () => {
  it('keeps browser chrome on the selected canvas color', async () => {
    const useAppearance = await loadUseAppearance();
    const theme = document.createElement('meta'); theme.name = 'theme-color'; document.head.append(theme);
    const canvas = document.createElement('style'); canvas.textContent = ':root { --color-canvas: #f5f5f7; } :root[data-theme="dark"] { --color-canvas: #131315; }'; document.head.append(canvas);
    const hook = renderHook(useAppearance); expect(theme.content).toBe('#f5f5f7');
    act(() => hook.result.current.toggle()); expect(theme.content).toBe('#131315');
    theme.remove(); canvas.remove();
  });
  it('follows the system until a user chooses and restores the explicit preference', async () => {
    const useAppearance = await loadUseAppearance();
    let change: ((event: MediaQueryListEvent) => void) | undefined;
    const remove = vi.fn();
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: false, addEventListener: (_: string, listener: unknown) => { change = listener as typeof change; }, removeEventListener: remove } as unknown as MediaQueryList);
    const first = renderHook(useAppearance);
    expect(document.documentElement).toHaveAttribute('data-theme', 'light');
    act(() => change?.({ matches: true } as MediaQueryListEvent));
    expect(first.result.current.appearance).toBe('dark');
    act(() => first.result.current.toggle());
    expect(localStorage.getItem('prismlab:appearance')).toBe('light');
    act(() => change?.({ matches: true } as MediaQueryListEvent));
    expect(first.result.current.appearance).toBe('light');
    first.unmount(); expect(remove).toHaveBeenCalledOnce();
    const reloaded = await loadUseAppearance();
    const second = renderHook(reloaded); expect(second.result.current.appearance).toBe('light');
    act(() => second.result.current.toggle()); expect(second.result.current.appearance).toBe('dark');
  });
  it('ignores an invalid preference and works in a window with restricted storage', async () => {
    localStorage.setItem('prismlab:appearance', 'invalid');
    const firstHook = await loadUseAppearance();
    const first = renderHook(firstHook); expect(first.result.current.appearance).toBe('light'); first.unmount();
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('blocked'); });
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked'); });
    const secondHook = await loadUseAppearance();
    const second = renderHook(secondHook);
    act(() => second.result.current.toggle()); expect(second.result.current.appearance).toBe('dark');
    expect(document.documentElement).toHaveAttribute('data-theme', 'dark');
  });
});
