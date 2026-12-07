import { asApiError } from '../api';

const RETRY_DELAYS_MS = [100, 200, 350, 500, 700] as const;

/** Concurrent private-library reads may briefly contend with another request's
 * reconciliation lock or startup initialization. Retry only explicit 503 transient responses, never a write. */
export async function readResourceSnapshot<T>(read: () => Promise<T>, cancelled: () => boolean = () => false): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    try { return await read(); }
    catch (error) {
      const failure = asApiError(error);
      const retryable = failure.status === 503 && (failure.code === 'busy' || failure.code === 'agent_config_starting');
      if (!retryable || attempt >= RETRY_DELAYS_MS.length || cancelled()) throw error;
      await new Promise(resolve => setTimeout(resolve, RETRY_DELAYS_MS[attempt]));
      if (cancelled()) throw error;
    }
  }
}
