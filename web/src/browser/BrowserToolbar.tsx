import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  Camera,
  Crosshair,
  ExternalLink,
  Eye,
  Globe,
  Hand,
  LoaderCircle,
  Lock,
  Monitor,
  Power,
  RotateCw,
  Server,
  Smartphone,
  Tablet,
  TerminalSquare,
  X,
} from 'lucide-react';
import { sanitizeExternalHttpUrl } from '../chat/htmlRenderGuard';
import { splitDisplayUrl } from './browserApi';
import {
  VIEWPORT_PRESETS,
  type BrowserControlMode,
  type BrowserHistoryAction,
  type BrowserTabSummary,
  type BrowserViewportPreset,
} from './types';

export type BrowserToolbarProps = {
  activeTab: BrowserTabSummary | null;
  available: boolean;
  running?: boolean;
  shuttingDown?: boolean;
  controlMode: BrowserControlMode;
  viewportPreset: BrowserViewportPreset;
  pickMode: boolean;
  capturing: boolean;
  busyNavigation: boolean;
  diagnosticsOpen: boolean;
  errorCount: number;
  onNavigate: (url: string) => void;
  onHistory: (action: BrowserHistoryAction) => void;
  onControlMode: (mode: BrowserControlMode) => void;
  onViewportPreset: (preset: BrowserViewportPreset) => void;
  onTogglePickMode: () => void;
  onCaptureScreenshot: () => void;
  onToggleDiagnostics: () => void;
  onShutdown?: () => void;
};

const PRESET_LIST: readonly {
  preset: BrowserViewportPreset;
  label: string;
  title: string;
}[] = [
  { preset: 'desktop', label: '桌面', title: `桌面 ${VIEWPORT_PRESETS.desktop.width}×${VIEWPORT_PRESETS.desktop.height}` },
  { preset: 'tablet', label: '平板', title: `平板 ${VIEWPORT_PRESETS.tablet.width}×${VIEWPORT_PRESETS.tablet.height}` },
  { preset: 'mobile', label: '手机', title: `手机 ${VIEWPORT_PRESETS.mobile.width}×${VIEWPORT_PRESETS.mobile.height}` },
];

export function BrowserToolbar({
  activeTab,
  available,
  running = false,
  shuttingDown = false,
  controlMode,
  viewportPreset,
  pickMode,
  capturing,
  busyNavigation,
  diagnosticsOpen,
  errorCount,
  onNavigate,
  onHistory,
  onControlMode,
  onViewportPreset,
  onTogglePickMode,
  onCaptureScreenshot,
  onToggleDiagnostics,
  onShutdown,
}: BrowserToolbarProps) {
  const currentUrl = activeTab?.url ?? '';
  const displayParts = useMemo(() => splitDisplayUrl(currentUrl), [currentUrl]);
  const safeExternalHref = useMemo(
    () => (displayParts.canOpenExternal ? sanitizeExternalHttpUrl(displayParts.full) : null),
    [displayParts.canOpenExternal, displayParts.full],
  );
  const [editing, setEditing] = useState(false);
  const [draftUrl, setDraftUrl] = useState(currentUrl);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!editing) {
      setDraftUrl(currentUrl);
    }
  }, [currentUrl, editing]);

  const enterEditMode = () => {
    setDraftUrl(currentUrl);
    setEditing(true);
    window.requestAnimationFrame(() => {
      const input = inputRef.current;
      if (input) {
        input.focus();
        input.select();
      }
    });
  };

  const commitNavigation = () => {
    const target = draftUrl.trim();
    setEditing(false);
    if (!target) {
      setDraftUrl(currentUrl);
      return;
    }
    onNavigate(target);
  };

  const hasTab = activeTab !== null;
  const isLoading = Boolean(activeTab?.loading);
  const badgeText = errorCount > 99 ? '99+' : String(errorCount);

  return (
    <div className="bp-toolbar">
      {/* Row 1: Navigation + Split Omnibox + Open Externally */}
      <div className="bp-toolbar-row bp-toolbar-nav-row">
        <div className="bp-nav-group" role="group" aria-label="页面导航">
          <button
            type="button"
            className="bp-icon-btn"
            aria-label="后退"
            title="后退"
            disabled={!hasTab || activeTab.can_go_back === false}
            onClick={() => onHistory('back')}
          >
            <ArrowLeft size={16} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="bp-icon-btn"
            aria-label="前进"
            title="前进"
            disabled={!hasTab || activeTab.can_go_forward === false}
            onClick={() => onHistory('forward')}
          >
            <ArrowRight size={16} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="bp-icon-btn"
            aria-label="刷新页面"
            title="刷新"
            disabled={!hasTab}
            onClick={event => onHistory(event.shiftKey ? 'hard_reload' : 'reload')}
          >
            <RotateCw size={16} className={busyNavigation ? 'spin' : undefined} aria-hidden="true" />
          </button>
          {isLoading ? (
            <button
              type="button"
              className="bp-icon-btn bp-icon-btn-stop"
              aria-label="停止加载"
              title="停止加载"
              onClick={() => onHistory('stop')}
            >
              <X size={16} aria-hidden="true" />
            </button>
          ) : null}
        </div>

        <div className="bp-omnibox" data-editing={editing ? 'true' : undefined} data-security={displayParts.security}>
          <span
            className="bp-omnibox-sec"
            data-security={displayParts.security}
            title={
              displayParts.security === 'https'
                ? '安全连接'
                : displayParts.security === 'local'
                  ? '本地地址'
                  : displayParts.security === 'http'
                    ? '未加密连接'
                    : undefined
            }
          >
            {displayParts.security === 'https' ? (
              <Lock size={12} aria-hidden="true" />
            ) : displayParts.security === 'local' ? (
              <Server size={12} aria-hidden="true" />
            ) : displayParts.security === 'http' ? (
              <AlertTriangle size={12} aria-hidden="true" />
            ) : (
              <Globe size={12} aria-hidden="true" />
            )}
          </span>

          {editing || !displayParts.host ? (
            <form
              className="bp-omnibox-form"
              onSubmit={event => {
                event.preventDefault();
                commitNavigation();
              }}
            >
              <input
                ref={inputRef}
                type="text"
                className="bp-omnibox-input"
                aria-label="地址栏"
                placeholder={available ? '输入网址' : '未检测到本地浏览器'}
                value={draftUrl}
                disabled={!available}
                spellCheck={false}
                autoComplete="off"
                onFocus={() => setEditing(true)}
                onChange={event => setDraftUrl(event.target.value)}
                onBlur={() => {
                  setEditing(false);
                  setDraftUrl(currentUrl);
                }}
                onKeyDown={event => {
                  if (event.key === 'Escape') {
                    event.preventDefault();
                    event.stopPropagation();
                    setEditing(false);
                    setDraftUrl(currentUrl);
                    inputRef.current?.blur();
                  }
                }}
              />
            </form>
          ) : (
            <button
              type="button"
              className="bp-omnibox-display"
              aria-label={`地址栏：${displayParts.full}`}
              title={displayParts.full}
              disabled={!available}
              onClick={enterEditMode}
            >
              {displayParts.security === 'local' ? (
                <span className="bp-omnibox-local-tag">本地</span>
              ) : null}
              <span className="bp-omnibox-host">{displayParts.host}</span>
              {displayParts.path ? (
                <span className="bp-omnibox-path">{displayParts.path}</span>
              ) : null}
            </button>
          )}
        </div>

        {safeExternalHref ? (
          <a
            href={safeExternalHref}
            target="_blank"
            rel="noopener noreferrer"
            className="bp-icon-btn"
            aria-label="在系统浏览器打开"
            title="在系统浏览器打开"
          >
            <ExternalLink size={16} aria-hidden="true" />
          </a>
        ) : (
          <button
            type="button"
            className="bp-icon-btn"
            aria-label="在系统浏览器打开"
            title="在系统浏览器打开"
            disabled
          >
            <ExternalLink size={16} aria-hidden="true" />
          </button>
        )}

        {running && onShutdown ? (
          <button
            type="button"
            className="bp-icon-btn bp-icon-btn-shutdown"
            aria-label="关闭浏览器"
            title="关闭浏览器"
            disabled={shuttingDown}
            aria-busy={shuttingDown || undefined}
            onClick={onShutdown}
          >
            {shuttingDown ? (
              <LoaderCircle size={16} className="spin" aria-hidden="true" />
            ) : (
              <Power size={16} aria-hidden="true" />
            )}
          </button>
        ) : null}
      </div>

      {/* Row 2: Control Mode + Viewport Presets + Studio Actions */}
      <div className="bp-toolbar-row bp-toolbar-studio-row">
        <div className="bp-toolbar-left">
          <div
            className="bp-segmented bp-control-switch"
            role="group"
            aria-label="控制模式"
            data-mode={controlMode}
          >
            <button
              type="button"
              className="bp-seg-btn"
              data-active={controlMode === 'shared' ? 'true' : undefined}
              aria-pressed={controlMode === 'shared'}
              disabled={!hasTab}
              onClick={() => onControlMode('shared')}
            >
              <Eye size={12} aria-hidden="true" />
              <span>共享观察</span>
            </button>
            <button
              type="button"
              className="bp-seg-btn bp-seg-btn-takeover"
              data-active={controlMode === 'human_takeover' ? 'true' : undefined}
              aria-pressed={controlMode === 'human_takeover'}
              disabled={!hasTab}
              onClick={() => onControlMode('human_takeover')}
            >
              <Hand size={12} aria-hidden="true" />
              <span>人工接管</span>
            </button>
          </div>

          <div className="bp-segmented bp-viewport-switch" role="group" aria-label="视口预设">
            {PRESET_LIST.map(item => {
              const active = viewportPreset === item.preset;
              const Icon =
                item.preset === 'desktop' ? Monitor : item.preset === 'tablet' ? Tablet : Smartphone;
              return (
                <button
                  key={item.preset}
                  type="button"
                  className="bp-seg-btn bp-seg-btn-viewport"
                  data-active={active ? 'true' : undefined}
                  aria-pressed={active}
                  aria-label={item.label}
                  title={item.title}
                  disabled={!hasTab}
                  onClick={() => onViewportPreset(item.preset)}
                >
                  <Icon size={12} aria-hidden="true" />
                  <span className="bp-viewport-label">{item.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div className="bp-toolbar-actions">
          <button
            type="button"
            className="bp-action-btn"
            data-active={pickMode ? 'true' : undefined}
            aria-pressed={pickMode}
            title={pickMode ? '退出框选（Esc）' : '框选元素'}
            disabled={!hasTab}
            onClick={onTogglePickMode}
          >
            <Crosshair size={12} aria-hidden="true" />
            <span className="bp-action-label">框选元素</span>
          </button>

          <button
            type="button"
            className="bp-action-btn"
            title="截图发到对话"
            disabled={!hasTab || capturing}
            aria-busy={capturing || undefined}
            onClick={onCaptureScreenshot}
          >
            {capturing ? (
              <LoaderCircle size={12} className="spin" aria-hidden="true" />
            ) : (
              <Camera size={12} aria-hidden="true" />
            )}
            <span className="bp-action-label">截图发到对话</span>
          </button>

          <button
            type="button"
            className="bp-action-btn bp-action-console"
            data-active={diagnosticsOpen ? 'true' : undefined}
            aria-pressed={diagnosticsOpen}
            title="控制台"
            disabled={!hasTab}
            onClick={onToggleDiagnostics}
          >
            <TerminalSquare size={12} aria-hidden="true" />
            <span className="bp-action-label">控制台</span>
            {errorCount > 0 ? (
              <span className="bp-error-badge" aria-label={`${errorCount} 条错误`}>
                {badgeText}
              </span>
            ) : null}
          </button>
        </div>
      </div>
    </div>
  );
}
