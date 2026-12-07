import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiError } from '../api';
import { readResourceSnapshot } from './resourceReads';

afterEach(() => vi.useRealTimers());
describe('bounded resource reads', () => {
  it('retries transient busy reads without surfacing a recovered error', async () => {
    vi.useFakeTimers(); const read = vi.fn().mockRejectedValueOnce(new ApiError('busy', 'Busy', 503)).mockResolvedValue({ items: [] });
    const result = readResourceSnapshot(read); await vi.runAllTimersAsync();
    await expect(result).resolves.toEqual({ items: [] }); expect(read).toHaveBeenCalledTimes(2);
  });
  it('reports persistent contention after bounded retries', async () => {
    vi.useFakeTimers(); const error = new ApiError('busy', 'Still busy', 503); const read = vi.fn().mockRejectedValue(error);
    const result = readResourceSnapshot(read); const assertion = expect(result).rejects.toBe(error); await vi.runAllTimersAsync(); await assertion;
    expect(read).toHaveBeenCalledTimes(6);
  });
  it('does not hide permissions, corruption or transport failures', async () => {
    for (const error of [new ApiError('forbidden', 'No access', 403), new ApiError('storage_unavailable', 'Unreadable', 503), new TypeError('network')]) {
      const read = vi.fn().mockRejectedValue(error); await expect(readResourceSnapshot(read)).rejects.toBe(error); expect(read).toHaveBeenCalledOnce();
    }
  });
  it('does not retry a superseded view', async () => {
    vi.useFakeTimers(); let cancelled = false; const error = new ApiError('busy', 'Busy', 503); const read = vi.fn().mockRejectedValue(error);
    const result = readResourceSnapshot(read, () => cancelled); const assertion = expect(result).rejects.toBe(error); await Promise.resolve(); cancelled = true;
    await vi.runAllTimersAsync(); await assertion; expect(read).toHaveBeenCalledOnce();
  });
});
