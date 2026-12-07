import { StrictMode, useEffect } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { installDesktopExit, useDesktopExit, type DesktopExitHook, type DesktopExitOwner, type DesktopExitRequest, type DesktopExitState } from './desktopExit';
import { DesktopCloseDialogHost } from './shell/DesktopCloseDialog';

const input: DesktopExitRequest = { version: 1, requestId: 'a'.repeat(32), serviceId: 'service-one', ownership: 'owned', serviceEnded: false };
const cleanups: (() => void)[] = [];
afterEach(() => {
  cleanups.splice(0).forEach(cleanup => cleanup());
  delete window.__PRISMLAB_DESKTOP_SERVICE_END__;
  delete window.__PRISMLAB_DESKTOP_CLOSE__;
});
function mount(state: DesktopExitState = { disposition: 'presented' }) {
  const value = { state }; const owner: DesktopExitOwner = { request: vi.fn(), status: vi.fn(() => value.state) };
  const dispose = installDesktopExit(owner); cleanups.push(dispose);
  return { value, owner, dispose, hook: window.__PRISMLAB_DESKTOP_EXIT__! };
}

describe('narrow native pull interface', () => {
  it('only opens on request, returns a stable binding, and never synchronously releases', () => {
    const b = mount({ disposition: 'release', release: { kind: 'window_only' } });
    const first = b.hook.request({ ...input, ownership: 'attached' });
    expect(first).toMatchObject({ version: 1, requestId: input.requestId, disposition: 'opening' });
    expect(first.bindingId).toMatch(/^[a-f0-9]{32}$/);
    expect(b.owner.request).toHaveBeenCalledWith({ ...input, ownership: 'attached' }, 'new');
    expect(b.hook.status(input.requestId)).toEqual({ ...first, disposition: 'release', release: { kind: 'window_only' } });
    expect(Object.keys(b.hook)).toEqual(['version', 'request', 'status', 'cancel', 'serviceEnded']);
  });
  it.each([null, {}, [], { ...input, version: 2 }, { ...input, requestId: 'A'.repeat(32) }, { ...input, requestId: 'short' }, { ...input, serviceId: 'http://127.0.0.1/stop' }, { ...input, serviceId: 'x'.repeat(129) }, { ...input, ownership: 'external' }, { ...input, serviceEnded: 1 }, { ...input, force: true }])('rejects malformed input without calling an owner: %j', value => {
    const b = mount(); expect(b.hook.request(value).disposition).toBe('unavailable'); expect(b.owner.request).not.toHaveBeenCalled();
  });
  it('handles throwing properties without leaking an exception or performing a request', () => {
    const b = mount(); const hostile = { ...input, get version() { throw new Error('untrusted'); } };
    expect(b.hook.request(hostile).disposition).toBe('unavailable'); expect(b.owner.request).not.toHaveBeenCalled();
  });
  it('coalesces a live request and only permits a monotonic native end update', () => {
    const b = mount(); b.hook.request(input); b.hook.request(input);
    expect(b.owner.request).toHaveBeenLastCalledWith(input, 'focus');
    const ended = { ...input, serviceEnded: true }; b.hook.request(ended);
    expect(b.owner.request).toHaveBeenLastCalledWith(ended, 'ended');
    const calls = vi.mocked(b.owner.request).mock.calls.length;
    for (const bad of [input, { ...ended, ownership: 'attached' }, { ...ended, serviceId: 'service-two' }]) expect(b.hook.request(bad).disposition).toBe('unavailable');
    expect(b.owner.request).toHaveBeenCalledTimes(calls);
  });
  it('supersedes an orphan native attempt without downgrading its known work block to unavailable', () => {
    const b = mount({ disposition: 'blocked' }); b.hook.request(input); expect(b.hook.status(input.requestId).disposition).toBe('blocked');
    const next = { ...input, requestId: 'b'.repeat(32) };
    expect(b.hook.request(next).disposition).toBe('opening'); expect(b.hook.status(next.requestId).disposition).toBe('blocked');
    expect(b.hook.status(input.requestId).disposition).toBe('cancelled');
    expect(b.owner.request).toHaveBeenLastCalledWith(next, 'new');
  });
  it('tombstones native cancellation before a delayed request arrives', () => {
    const b = mount(); expect(b.hook.cancel(input.requestId).disposition).toBe('cancelled');
    expect(b.hook.request(input).disposition).toBe('cancelled'); expect(b.hook.status(input.requestId).disposition).toBe('cancelled');
    expect(b.owner.request).not.toHaveBeenCalled(); expect(b.hook.cancel('invalid').disposition).toBe('unavailable');
  });
  it('hands native cancellation to only the matching owner once and ignores late permission', () => {
    const b = mount(); const cancel = vi.fn(); b.owner.cancel = cancel; b.hook.request(input);
    expect(b.hook.cancel(input.requestId).disposition).toBe('cancelled'); b.hook.cancel(input.requestId);
    expect(cancel).toHaveBeenCalledExactlyOnceWith(input.requestId);
    b.value.state = { disposition: 'release', release: { kind: 'service_finished', serviceId: input.serviceId, commandId: 'shutdown-old' } };
    expect(b.hook.status(input.requestId).disposition).toBe('cancelled');
    b.hook.cancel('c'.repeat(32)); expect(cancel).toHaveBeenCalledOnce();
    b.dispose(); expect(b.hook.cancel(input.requestId).disposition).toBe('unavailable');
  });
  it('does not supersede a live owner with a different native service or ownership', () => {
    const b = mount({ disposition: 'blocked' }); b.hook.request(input);
    for (const next of [{ ...input, requestId: 'b'.repeat(32), serviceId: 'other' }, { ...input, requestId: 'c'.repeat(32), ownership: 'attached' }]) {
      expect(b.hook.request(next).disposition).toBe('blocked'); expect(b.hook.status(next.requestId).disposition).toBe('blocked');
    }
    expect(b.owner.request).toHaveBeenCalledOnce(); expect(b.hook.status(input.requestId).disposition).toBe('blocked');
  });
  it('bounds pre-arrival cancellations without allowing overflow to reopen or use native fallback', () => {
    const b = mount(); for (let i = 0; i < 260; i++) b.hook.cancel(i.toString(16).padStart(32, '0'));
    expect(b.hook.request(input).disposition).toBe('blocked'); expect(b.hook.status(input.requestId).disposition).toBe('blocked');
    expect(b.owner.request).not.toHaveBeenCalled();
  });
  it('never revives a cancelled nonce, even after a new request and late end', () => {
    const b = mount(); b.hook.request(input); b.value.state = { disposition: 'cancelled' };
    expect(b.hook.status(input.requestId).disposition).toBe('cancelled');
    b.value.state = { disposition: 'presented' }; b.hook.request({ ...input, requestId: 'b'.repeat(32) });
    const calls = vi.mocked(b.owner.request).mock.calls.length;
    expect(b.hook.request({ ...input, serviceEnded: true }).disposition).toBe('cancelled');
    expect(b.owner.request).toHaveBeenCalledTimes(calls);
  });
  it('rejects live-owned window-only release but allows an explicitly observed ended window', () => {
    const b = mount({ disposition: 'release', release: { kind: 'window_only' } }); b.hook.request(input);
    expect(b.hook.status(input.requestId).disposition).toBe('unavailable');
    // A different valid attempt can establish the native-ended fact; it is never inferred from a bad release.
    b.value.state = { disposition: 'cancelled' }; b.hook.status(input.requestId);
    const next = { ...input, requestId: 'b'.repeat(32), serviceEnded: true };
    b.hook.request(next); b.value.state = { disposition: 'release', release: { kind: 'window_only' } };
    expect(b.hook.status(next.requestId).release).toEqual({ kind: 'window_only' });
  });
  it.each([
    { kind: 'service_finished', serviceId: 'wrong', commandId: 'shutdown-one' },
    { kind: 'service_finished', serviceId: input.serviceId },
    { kind: 'service_finished', serviceId: input.serviceId, commandId: 'https://bad' },
    { kind: 'force' },
  ])('rejects a release that lacks an exact service/command shape: %j', release => {
    const b = mount({ disposition: 'release', release } as DesktopExitState); b.hook.request({ ...input, serviceEnded: true });
    expect(b.hook.status(input.requestId).disposition).toBe('unavailable');
  });
  it('retains blocked state without treating it as unavailable or a release', () => {
    const b = mount({ disposition: 'blocked' }); b.hook.request(input);
    for (let i = 0; i < 10; i++) expect(b.hook.status(input.requestId)).toMatchObject({ disposition: 'blocked' });
    expect(b.owner.request).toHaveBeenCalledOnce();
    b.value.state = { disposition: 'release', release: { kind: 'service_finished', serviceId: input.serviceId, commandId: 'shutdown-one' } };
    expect(b.hook.status(input.requestId).release).toEqual(b.value.state.release);
  });
  it('bounds remembered nonces without evicting and replaying cancelled requests', () => {
    const b = mount({ disposition: 'cancelled' });
    for (let i = 0; i < 256; i++) b.hook.request({ ...input, requestId: i.toString(16).padStart(32, '0') });
    expect(b.hook.request(input).disposition).toBe('blocked');
    expect(b.hook.status(input.requestId).disposition).toBe('blocked');
    expect(b.hook.status('0'.repeat(32)).disposition).toBe('cancelled');
    expect(b.owner.request).toHaveBeenCalledTimes(256);
  });
  it('revokes old hooks on cleanup and does not erase a later registration', () => {
    const first = mount(); first.hook.request(input); first.dispose();
    const second = mount(); expect(second.hook).not.toBe(first.hook);
    first.dispose(); expect(window.__PRISMLAB_DESKTOP_EXIT__).toBe(second.hook);
    expect(first.hook.status(input.requestId).disposition).toBe('unavailable');
    expect(first.hook.request(input).disposition).toBe('unavailable');
  });
  it('does not overwrite another owner and uses the latest callbacks under StrictMode', () => {
    const seen: DesktopExitHook[] = []; const first = vi.fn(); const second = vi.fn();
    function Owner({ request }: { request: DesktopExitOwner['request'] }) {
      useDesktopExit({ request, status: () => ({ disposition: 'presented' }) });
      useEffect(() => { seen.push(window.__PRISMLAB_DESKTOP_EXIT__!); }, []);
      return null;
    }
    const view = render(<StrictMode><Owner request={first}/></StrictMode>);
    expect(seen).toHaveLength(2); expect(seen[0]).not.toBe(seen[1]);
    expect(seen[0].request(input).disposition).toBe('unavailable');
    const current = window.__PRISMLAB_DESKTOP_EXIT__!;
    const foreignDispose = installDesktopExit({ request: vi.fn(), status: () => ({ disposition: 'blocked' }) }); foreignDispose();
    expect(window.__PRISMLAB_DESKTOP_EXIT__).toBe(current);
    view.rerender(<StrictMode><Owner request={second}/></StrictMode>); current.request(input);
    expect(first).not.toHaveBeenCalled(); expect(second).toHaveBeenCalledOnce();
    view.unmount(); expect(window.__PRISMLAB_DESKTOP_EXIT__).toBeUndefined();
  });
  it('turns owner failures and unknown status IDs into unavailable rather than authorization', () => {
    const b = mount(); vi.mocked(b.owner.request).mockImplementationOnce(() => { throw new Error('failed'); });
    expect(b.hook.request(input).disposition).toBe('unavailable');
    expect(b.hook.status('not-an-id').disposition).toBe('unavailable');
    b.hook.request({ ...input, requestId: 'b'.repeat(32) });
    vi.mocked(b.owner.status).mockImplementation(() => { throw new Error('failed'); });
    expect(b.hook.status('b'.repeat(32)).disposition).toBe('unavailable');
  });
  it('delivers a passive native end without creating a close request or release', () => {
    const observed = vi.fn(); const b = mount(); b.owner.serviceEnded = observed;
    b.hook.serviceEnded({ version: 1, serviceId: input.serviceId });
    expect(observed).toHaveBeenCalledExactlyOnceWith({ version: 1, serviceId: input.serviceId });
    expect(b.owner.request).not.toHaveBeenCalled(); expect(b.hook.status(input.requestId).disposition).toBe('unavailable');
    b.dispose(); b.hook.serviceEnded({ version: 1, serviceId: input.serviceId }); expect(observed).toHaveBeenCalledOnce();
  });
  it.each([null, {}, [], { version: 2, serviceId: 'boot' }, { version: 1, serviceId: 'https://bad' }, { version: 1, serviceId: 'boot', release: true }])('ignores malformed passive native end: %j', value => {
    const b = mount(); const observed = vi.fn(); b.owner.serviceEnded = observed;
    b.hook.serviceEnded(value); expect(observed).not.toHaveBeenCalled(); expect(b.owner.request).not.toHaveBeenCalled();
  });
  it('consumes an end captured before React mounted and tolerates throwing payloads', () => {
    const observed = vi.fn(); window.__PRISMLAB_DESKTOP_SERVICE_END__ = { version: 1, serviceId: input.serviceId };
    const cleanup = installDesktopExit({ request: vi.fn(), status: () => ({ disposition: 'presented' }), serviceEnded: observed }); cleanups.push(cleanup);
    expect(observed).toHaveBeenCalledExactlyOnceWith(window.__PRISMLAB_DESKTOP_SERVICE_END__);
    window.__PRISMLAB_DESKTOP_EXIT__!.serviceEnded({ get version() { throw Error('bad'); }, serviceId: input.serviceId });
    expect(observed).toHaveBeenCalledOnce();
  });
  it('coexists cleanly with the primary Antumi-style __PRISMLAB_DESKTOP_CLOSE__ bridge', () => {
    const b = mount();
    const view = render(<DesktopCloseDialogHost />);
    const closeBridge = window.__PRISMLAB_DESKTOP_CLOSE__!;
    expect(closeBridge).toBeDefined();

    act(() => {
      expect(
        closeBridge.request({
          requestId: 'close-coexist-1',
          ownership: 'owned',
          activeAgents: 1,
          trayAvailable: true,
        }),
      ).toEqual({ accepted: true });
    });

    expect(closeBridge.status('close-coexist-1')).toEqual({ state: 'pending' });
    expect(b.owner.request).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: '最小化到托盘' }));
    expect(closeBridge.status('close-coexist-1')).toEqual({
      state: 'decided',
      action: 'tray',
      remember: false,
    });
    expect(window.__PRISMLAB_DESKTOP_EXIT__).toBe(b.hook);

    view.unmount();
    expect(window.__PRISMLAB_DESKTOP_CLOSE__).toBeUndefined();
    expect(window.__PRISMLAB_DESKTOP_EXIT__).toBe(b.hook);
  });
});
