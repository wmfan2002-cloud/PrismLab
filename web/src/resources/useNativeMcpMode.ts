import { useCallback, useEffect, useState } from 'react';
import { ApiClient, asApiError } from '../api';

const CHANGED = 'prismlab:native-mcp-mode';

/** An idempotent call (a read, or a write that carries its own command id) repeated while the private library answers busy. */
export async function whileBusy<T>(call: () => Promise<T>): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    try { return await call(); }
    catch (error) {
      const failure = asApiError(error);
      if (failure.code !== 'busy' || failure.status !== 503 || attempt >= 5) throw error;
      await new Promise(resolve => setTimeout(resolve, 120 * (attempt + 1)));
    }
  }
}

/**
 * How Lab sessions get MCP servers: on demand through the Lab (the default), or every server of the Agent's own
 * configuration at start. The places that show or change it stay in step through a window event.
 */
export function useNativeMcpMode(api: ApiClient, connected: boolean) {
  const [onDemand, setOnDemand] = useState<boolean | null>(null); const [busy, setBusy] = useState(false); const [error, setError] = useState('');
  useEffect(() => {
    if (!connected) return;
    let active = true;
    void whileBusy(() => api.resourceRouting()).then(value => { if (active) setOnDemand(value.native_mcp_on_demand !== false); }).catch(reason => { if (active) setError(asApiError(reason).message); });
    const changed = (event: Event) => setOnDemand((event as CustomEvent<boolean>).detail);
    window.addEventListener(CHANGED, changed);
    return () => { active = false; window.removeEventListener(CHANGED, changed); };
  }, [api, connected]);
  const choose = useCallback((value: boolean) => {
    setBusy(true); setError('');
    void whileBusy(() => api.routeNativeMcp(value))
      .then(routing => window.dispatchEvent(new CustomEvent(CHANGED, { detail: routing.native_mcp_on_demand !== false })))
      .catch(reason => setError(asApiError(reason).message)).finally(() => setBusy(false));
  }, [api]);
  return { onDemand, busy, error, choose };
}
