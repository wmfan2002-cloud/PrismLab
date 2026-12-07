import { Globe, LoaderCircle, Plus, X } from 'lucide-react';
import { splitDisplayUrl } from './browserApi';
import type { BrowserAgentAction, BrowserStreamState, BrowserTabSummary } from './types';

export type BrowserTabBarProps = {
  tabs: BrowserTabSummary[];
  activeTabId: string | null;
  agentAction: BrowserAgentAction | null;
  streamState: BrowserStreamState;
  available: boolean;
  busy?: boolean;
  onSelectTab: (tabId: string) => void;
  onCloseTab: (tabId: string) => void;
  onCreateTab: () => void;
};

function tabLabel(tab: BrowserTabSummary): string {
  const title = tab.title.trim();
  if (title) return title;
  const parts = splitDisplayUrl(tab.url);
  if (parts.host) return parts.host;
  return '新标签页';
}

function streamTitle(state: BrowserStreamState): string {
  switch (state) {
    case 'live':
      return '画面已连接';
    case 'connecting':
      return '正在连接画面';
    case 'reconnecting':
      return '连接中断，正在重连';
    case 'error':
      return '画面连接失败';
    case 'idle':
      return '画面已暂停';
  }
}

export function BrowserTabBar({
  tabs,
  activeTabId,
  agentAction,
  streamState,
  available,
  busy = false,
  onSelectTab,
  onCloseTab,
  onCreateTab,
}: BrowserTabBarProps) {
  return (
    <div className="bp-tabbar">
      <div className="bp-tabs" role="tablist" aria-label="浏览器标签页">
        {tabs.map(tab => {
          const selected = tab.id === activeTabId;
          const matchesActionTab = Boolean(
            agentAction && (agentAction.tab_id === tab.id || (!agentAction.tab_id && selected)),
          );
          const liveAgent =
            Boolean(tab.agent_active) ||
            (matchesActionTab && (agentAction?.phase ?? 'done') === 'running');
          const agentLabel =
            (matchesActionTab && agentAction ? agentAction.actor_label : null) ??
            tab.agent_label ??
            'Agent';
          const label = tabLabel(tab);
          const hasErrors = (tab.error_count ?? 0) > 0;

          return (
            <div
              key={tab.id}
              className="bp-tab-item"
              data-active={selected ? 'true' : undefined}
              data-agent-active={liveAgent ? 'true' : undefined}
              onAuxClick={event => {
                if (event.button === 1) {
                  event.preventDefault();
                  onCloseTab(tab.id);
                }
              }}
            >
              <button
                type="button"
                role="tab"
                aria-selected={selected}
                className="bp-tab-trigger"
                title={tab.url ? `${label}\n${tab.url}` : label}
                onClick={() => onSelectTab(tab.id)}
              >
                <span className="bp-tab-leading" aria-hidden="true">
                  {tab.loading ? (
                    <LoaderCircle size={12} className="spin bp-tab-spinner" />
                  ) : hasErrors ? (
                    <span className="bp-tab-dot bp-tab-dot-error" />
                  ) : (
                    <Globe size={12} className="bp-tab-globe" />
                  )}
                </span>
                <span className="bp-tab-title">{label}</span>
                {liveAgent ? (
                  <span className="bp-tab-agent-pill" title={`${agentLabel} 正在操作`}>
                    <span className="bp-live-dot bp-live-dot-pulse" aria-hidden="true" />
                    <span className="bp-tab-agent-name">{agentLabel}</span>
                  </span>
                ) : null}
              </button>
              <button
                type="button"
                className="bp-tab-close"
                aria-label={`关闭标签页 ${label}`}
                title="关闭标签页"
                onClick={event => {
                  event.stopPropagation();
                  onCloseTab(tab.id);
                }}
              >
                <X size={12} aria-hidden="true" />
              </button>
            </div>
          );
        })}

        <button
          type="button"
          className="bp-tab-new"
          aria-label="新建标签页"
          title="新建标签页"
          disabled={!available || busy}
          onClick={onCreateTab}
        >
          <Plus size={16} aria-hidden="true" />
        </button>
      </div>

      <div
        className="bp-stream-pill"
        data-stream={streamState}
        title={streamTitle(streamState)}
        aria-label={streamTitle(streamState)}
      >
        <span className="bp-stream-dot" aria-hidden="true" />
      </div>
    </div>
  );
}
