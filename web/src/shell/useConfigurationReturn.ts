import { useEffect, useRef, useState } from 'react';
import { CHANNEL_SETTINGS, requestNavigationAfterClose } from './Navigation';

/** The original form owns its draft; the shell retains only where to return. */
export type ConfigurationSettingsRequest = {
  label: string;
  runtime: string;
  surface?: 'chat' | 'workbench';
  onReturn: (error?: string) => void;
};
type Continuation = ConfigurationSettingsRequest & { scope: string; controller: AbortController };

export function useConfigurationReturn(scope: string | undefined) {
  const [continuation, setContinuation] = useState<Continuation | null>(null);
  const current = useRef<Continuation | null>(null);
  const currentScope = useRef(scope); currentScope.current = scope;
  useEffect(() => {
    if (current.current && current.current.scope !== scope) {
      current.current.controller.abort(); current.current = null; setContinuation(null);
    }
  }, [scope]);
  useEffect(() => () => { current.current?.controller.abort(); }, []);

  function begin(request: ConfigurationSettingsRequest) {
    if (!scope) { request.onReturn('当前对话已关闭，请重新打开后继续配置。'); return; }
    if (current.current) { request.onReturn('请先返回并完成已有的助手配置，当前填写已保留。'); return; }
    const next = { ...request, scope, controller: new AbortController() };
    current.current = next; setContinuation(next);
    requestNavigationAfterClose(CHANNEL_SETTINGS, 20, 25, {
      signal: next.controller.signal,
      onResult(opened) {
        if (current.current !== next || currentScope.current !== next.scope) return;
        if (!opened) {
          current.current = null; setContinuation(null);
          request.onReturn('设置暂时无法打开，当前配置已保留。请完成其他操作后重试。');
        }
      },
    });
  }
  function resume() {
    const next = current.current;
    if (!next || next.scope !== scope) return false;
    next.controller.abort(); current.current = null; setContinuation(null); next.onReturn();
    return true;
  }
  return { continuation: continuation?.scope === scope ? continuation : null, begin, resume };
}
