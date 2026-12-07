import { useEffect, useId, useRef, useState, type FormEvent } from 'react';
import {
  Check,
  CheckCircle2,
  Cloud,
  Copy,
  Cpu,
  ExternalLink,
  Lock,
  LogIn,
  RefreshCw,
} from 'lucide-react';
import { asApiError, newId, type ApiClient } from '../api';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../events/serviceEventStream';
import { Button, IconButton, InlineLoading, Notice, StatusChip, TextButton, publishToast } from '../ui';
import { asConfigError, type AgentConfigApi, type AgentConfigError } from './api';
import { ErrorNotice } from './ErrorNotice';
import type {
  AntigravityAuthMode,
  AntigravityOAuthPhase,
  AntigravityOAuthView,
  NativeLoginTerminalPreview,
  RuntimeAuthView,
} from './types';
import { useWrite } from './useWrite';
import { WriteStatus } from './WriteStatus';

export type AntigravityAuthProps = {
  api: AgentConfigApi;
  runtimeApi: ApiClient;
  projectId?: string;
  connected: boolean;
  onChanged?: () => void;
  onFailure?: (err: AgentConfigError) => void;
};

const POLL_INTERVAL_MS = 1000;
const LIVE_OAUTH_FALLBACK_MS = 5000;

// Hints this card writes itself are already plain sentences; any other OAuth error is raw service text.
const BROWSER_HINT = '无法自动打开浏览器，请复制登录链接后手动打开。';
const CLIPBOARD_HINT = '无法访问剪贴板，请直接点击“打开 Google 登录页”。';
const OAUTH_HINTS = new Set([BROWSER_HINT, CLIPBOARD_HINT]);

function isSafeHttpsUrl(value: string | null | undefined): value is string {
  if (typeof value !== 'string') return false;
  const trimmed = value.trim();
  if (!trimmed || /[\u0000-\u001f\u007f\s]/.test(trimmed)) return false;
  try {
    const parsed = new URL(trimmed);
    return (
      parsed.protocol === 'https:'
      && parsed.username === ''
      && parsed.password === ''
      && parsed.hostname.length > 0
    );
  } catch {
    return false;
  }
}

/**
 * Dual auth mode switcher for Antigravity:
 * - Official Google Account login (with inline embedded OAuth callback-code input)
 * - Local custom configuration (local config file or environment variables)
 * Seamlessly maps legacy/saved `auto` preference without extra visual clutter.
 */
export function AntigravityAuth({
  api,
  runtimeApi,
  projectId,
  connected,
  onChanged,
  onFailure,
}: AntigravityAuthProps) {
  const [view, setView] = useState<RuntimeAuthView | null>(null);
  const [loading, setLoading] = useState(false);
  const [readError, setReadError] = useState('');
  const [reloadTick, setReloadTick] = useState(0);

  const [oauth, setOauth] = useState<AntigravityOAuthView | null>(null);
  const [oauthBusy, setOauthBusy] = useState(false);
  const [oauthError, setOauthError] = useState('');
  const [callbackInput, setCallbackInput] = useState('');
  const [openingBrowser, setOpeningBrowser] = useState(false);
  const [copiedUrl, setCopiedUrl] = useState(false);

  const [terminalPreview, setTerminalPreview] = useState<NativeLoginTerminalPreview | null>(null);
  const [terminalOpening, setTerminalOpening] = useState(false);
  const [terminalMessage, setTerminalMessage] = useState<{ tone: 'info' | 'error'; text: string; summary?: string } | null>(null);

  const codeInputId = useId();
  const copyUrlTimer = useRef<number>(0);
  const mountedRef = useRef(true);
  const prevOAuthPhase = useRef<AntigravityOAuthPhase | null>(null);
  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;
  const changedRef = useRef(onChanged);
  changedRef.current = onChanged;
  const write = useWrite(api, onFailure);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      window.clearTimeout(copyUrlTimer.current);
    };
  }, []);

  useEffect(() => {
    setTerminalPreview(null);
  }, [reloadTick, projectId]);

  useEffect(() => {
    if (!connected) return;
    let active = true;
    setLoading(true);
    setReadError('');
    api.agentAuth('antigravity').then(result => {
      if (active) setView(result);
    }).catch(err => {
      if (!active) return;
      const next = asConfigError(err);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setReadError(next.message);
    }).finally(() => {
      if (active) setLoading(false);
    });
    return () => { active = false; };
  }, [api, connected, reloadTick]);

  const activeChoice: 'google_account' | 'local_api_key' = view
    ? (view.mode === 'auto' ? view.resolved : view.mode)
    : 'google_account';
  const showGoogleLogin = view !== null && activeChoice === 'google_account';

  function acceptOAuthView(next: AntigravityOAuthView, initial = false) {
    const previous = prevOAuthPhase.current;
    prevOAuthPhase.current = next.phase;
    setOauth(next);
    if (next.phase === 'succeeded' && !initial && previous !== 'succeeded') {
      setCallbackInput('');
      setOauthError('');
      publishToast({
        id: 'antigravity-oauth-succeeded',
        message: '已通过 Google 官方账号登录',
        tone: 'success',
        durationMs: 4500,
      });
      changedRef.current?.();
      setReloadTick(value => value + 1);
    } else if (next.phase === 'cancelled' || next.phase === 'idle') {
      setCallbackInput('');
    }
  }

  // Load current OAuth state when the Google Account section is visible.
  useEffect(() => {
    if (!connected || !showGoogleLogin) return;
    let active = true;
    api.antigravityOAuth().then(result => {
      if (active) acceptOAuthView(result, true);
    }).catch(() => {
      // Endpoint may not have an active session or be initializing; default safely to idle.
    });
    return () => { active = false; };
  }, [api, connected, showGoogleLogin, reloadTick]);

  // Push-first OAuth status tracking while preparing the login URL or verifying the submitted callback code.
  const shouldPollOAuth = connected && showGoogleLogin && (oauth?.phase === 'starting' || oauth?.phase === 'verifying');
  useEffect(() => {
    if (!shouldPollOAuth) return;
    let active = true;
    let inFlight = false;
    let timer: number | undefined;
    const clearTimer = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const readOAuth = () => {
      if (!active || inFlight || document.visibilityState === 'hidden' || document.hidden) return;
      inFlight = true;
      api.antigravityOAuth().then(result => {
        if (active) acceptOAuthView(result);
      }).catch(() => {
        // Keep waiting quietly until next tick or user cancel.
      }).finally(() => {
        inFlight = false;
      });
    };
    const armTimer = () => {
      clearTimer();
      if (!active || document.visibilityState === 'hidden' || document.hidden) return;
      const cadence = getServiceStreamStatus() === 'live' ? LIVE_OAUTH_FALLBACK_MS : POLL_INTERVAL_MS;
      timer = window.setInterval(readOAuth, cadence);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) {
        clearTimer();
        return;
      }
      readOAuth();
      armTimer();
    };
    armTimer();
    const unsubOp = subscribeServiceEvent('operation', readOAuth);
    const unsubAgents = subscribeServiceEvent('agents', readOAuth);
    const unsubResync = subscribeServiceEvent('resync', readOAuth);
    const unsubStatus = subscribeServiceStreamStatus(() => armTimer());
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      active = false;
      clearTimer();
      unsubOp();
      unsubAgents();
      unsubResync();
      unsubStatus();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [api, shouldPollOAuth]);

  function selectMode(mode: AntigravityAuthMode) {
    if (!view || !connected || write.locked || view.mode === mode) return;
    const body = {
      command_id: newId('command'),
      expected_version: view.version,
      mode,
    };
    write.run(
      body.command_id,
      client => client.putAgentAuth('antigravity', body),
      operation => (operation.kind === 'runtime_auth' && operation.receipt.command_id === body.command_id ? operation.receipt : null),
      receipt => {
        setView(receipt);
        publishToast({
          id: 'antigravity-auth-saved',
          message: 'Antigravity 登录方式已更新',
          tone: 'success',
          durationMs: 4500,
        });
        onChanged?.();
      },
    );
  }

  async function handleStartOAuth() {
    if (!connected || oauthBusy) return;
    setOauthBusy(true);
    setOauthError('');
    setCallbackInput('');
    try {
      const next = await api.startAntigravityOAuth();
      if (!mountedRef.current) return;
      acceptOAuthView(next);
    } catch (err) {
      if (!mountedRef.current) return;
      const next = asConfigError(err);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setOauthError(next.message);
    } finally {
      if (mountedRef.current) setOauthBusy(false);
    }
  }

  async function handleSubmitCode(event: FormEvent) {
    event.preventDefault();
    const submitted = callbackInput.trim();
    if (!connected || oauthBusy || !oauth?.flow_id || !submitted) return;
    setOauthBusy(true);
    setOauthError('');
    try {
      const next = await api.submitAntigravityOAuthCode(oauth.flow_id, submitted);
      if (!mountedRef.current) return;
      if (next.phase === 'verifying' || next.phase === 'succeeded') {
        setCallbackInput('');
      }
      acceptOAuthView(next);
    } catch (err) {
      if (!mountedRef.current) return;
      const next = asConfigError(err);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setOauthError(next.message);
    } finally {
      if (mountedRef.current) setOauthBusy(false);
    }
  }

  async function handleCancelOAuth() {
    if (!connected || oauthBusy) return;
    setOauthBusy(true);
    setOauthError('');
    try {
      const next = await api.cancelAntigravityOAuth(oauth?.flow_id ?? undefined);
      if (!mountedRef.current) return;
      setCallbackInput('');
      acceptOAuthView(next);
    } catch (err) {
      if (!mountedRef.current) return;
      const next = asConfigError(err);
      if (next.status === 401 || next.status === 0) failureRef.current?.(next);
      setOauthError(next.message);
    } finally {
      if (mountedRef.current) setOauthBusy(false);
    }
  }

  async function handleOpenBrowser() {
    if (!connected || openingBrowser || !oauth?.flow_id) return;
    setOpeningBrowser(true);
    setOauthError('');
    try {
      await api.openAntigravityOAuthBrowser(oauth.flow_id);
    } catch {
      if (!mountedRef.current) return;
      if (isSafeHttpsUrl(oauth.authorization_url)) {
        const opened = window.open(oauth.authorization_url.trim(), '_blank', 'noopener,noreferrer');
        if (!opened) {
          setOauthError(BROWSER_HINT);
        }
      } else {
        setOauthError(BROWSER_HINT);
      }
    } finally {
      if (mountedRef.current) setOpeningBrowser(false);
    }
  }

  function handleCopyAuthUrl() {
    if (!oauth?.authorization_url) return;
    if (!navigator.clipboard?.writeText) {
      setOauthError(CLIPBOARD_HINT);
      return;
    }
    navigator.clipboard.writeText(oauth.authorization_url).then(() => {
      if (!mountedRef.current) return;
      setCopiedUrl(true);
      window.clearTimeout(copyUrlTimer.current);
      copyUrlTimer.current = window.setTimeout(() => {
        if (mountedRef.current) setCopiedUrl(false);
      }, 2000);
    }).catch(() => {
      if (mountedRef.current) setOauthError(CLIPBOARD_HINT);
    });
  }

  async function openGoogleLoginTerminal() {
    if (!connected || terminalOpening) return;
    setTerminalOpening(true);
    setTerminalMessage(null);
    try {
      const preview = terminalPreview ?? await runtimeApi.nativeLoginTerminal(
        'antigravity',
        projectId ? { project_id: projectId } : {},
      );
      if (!mountedRef.current) return;
      setTerminalPreview(preview);
      if (!preview.supported) {
        setTerminalMessage({
          tone: 'error',
          summary: '当前环境不能直接打开登录终端，请在终端运行 agy acp --login。',
          text: preview.detail || '',
        });
        return;
      }
      const receipt = await runtimeApi.openNativeLoginTerminal('antigravity', {
        ...preview.scope,
        expected: preview,
      });
      if (!mountedRef.current) return;
      setTerminalMessage({ tone: 'info', text: receipt.message });
    } catch (err) {
      if (!mountedRef.current) return;
      setTerminalMessage({ tone: 'error', text: asApiError(err).message });
    } finally {
      if (mountedRef.current) setTerminalOpening(false);
    }
  }

  const localSourceLabel = view?.local_config?.source === 'magpie'
    ? '本机自定义配置文件'
    : view?.local_config?.source === 'environment'
      ? '环境变量'
      : '未检测到本机配置';

  const localEndpointLabel = view?.local_config?.endpoint
    ? view.local_config.endpoint
    : view?.local_config?.endpoint_reason === 'resolved_at_launch'
      ? '本机配置（启动时解析）'
      : '未配置';

  const resolvedText = view
    ? view.resolved === 'google_account'
      ? '当前生效：官方 Google 账号'
      : `当前生效：本机配置（${view.local_config?.models ?? 0} 个模型）`
    : '';

  const phase: AntigravityOAuthPhase = oauth?.phase ?? 'idle';

  return (
    <section className="antigravity-auth-card" aria-label="Antigravity 登录与模型来源">
      <header className="antigravity-auth-header">
        <div>
          <h4>登录与模型来源</h4>
        </div>
        <IconButton
          size="sm"
          label="刷新登录状态"
          icon={<RefreshCw size={16} />}
          busy={loading}
          disabled={!connected || loading || write.locked}
          onClick={() => setReloadTick(value => value + 1)}
        />
      </header>

      {loading && !view && <InlineLoading>正在读取登录方式…</InlineLoading>}
      {readError && !view && (
        <ErrorNotice tone="warning" compact summary="登录方式没有载入，请刷新重试。" detail={readError} />
      )}

      {view && (
        <>
          <div className="antigravity-auth-status" role="status">
            <StatusChip tone={view.resolved === 'google_account' ? 'blue' : 'teal'} dot>
              {resolvedText}
            </StatusChip>
            {view.mode === 'auto' ? (
              <span className="choice-help">自动检测 · 下次启动会话生效</span>
            ) : (
              <span className="antigravity-auth-status-meta">
                <span className="choice-help">下次启动会话生效</span>
                <TextButton
                  className="antigravity-auto-reset"
                  disabled={!connected || write.locked}
                  onClick={() => selectMode('auto')}
                >
                  恢复自动检测
                </TextButton>
              </span>
            )}
          </div>

          <div
            className="segmented fill antigravity-auth-segmented"
            role="radiogroup"
            aria-label="选择 Antigravity 登录方式"
          >
            <button
              type="button"
              role="radio"
              aria-checked={activeChoice === 'google_account'}
              disabled={!connected || write.locked}
              onClick={() => selectMode('google_account')}
            >
              <Cloud size={14} aria-hidden="true" />
              <span>Google 账号登录</span>
            </button>
            <button
              type="button"
              role="radio"
              aria-checked={activeChoice === 'local_api_key'}
              disabled={!connected || write.locked}
              onClick={() => selectMode('local_api_key')}
            >
              <Cpu size={14} aria-hidden="true" />
              <span>使用本机配置</span>
            </button>
          </div>

          {activeChoice === 'google_account' ? (
            <div className="antigravity-inline-oauth" aria-label="Google 账号登录">
              {phase === 'starting' && (
                <div className="antigravity-oauth-progress">
                  <InlineLoading>正在准备登录链接…</InlineLoading>
                  <Button
                    size="sm"
                    variant="quiet"
                    disabled={!connected || oauthBusy}
                    onClick={() => void handleCancelOAuth()}
                  >
                    取消
                  </Button>
                </div>
              )}

              {phase === 'waiting_for_code' && (
                <div className="antigravity-oauth-steps">
                  <div className="antigravity-oauth-step">
                    <span className="antigravity-oauth-step-label">第 1 步：在浏览器中完成 Google 登录</span>
                    <div className="antigravity-oauth-action-row">
                      <Button
                        size="sm"
                        variant="primary"
                        icon={<ExternalLink size={14} />}
                        busy={openingBrowser}
                        disabled={!connected || openingBrowser}
                        onClick={() => void handleOpenBrowser()}
                      >
                        打开 Google 登录页
                      </Button>
                      <Button
                        size="sm"
                        variant="secondary"
                        icon={copiedUrl ? <Check size={14} /> : <Copy size={14} />}
                        disabled={!oauth?.authorization_url}
                        onClick={handleCopyAuthUrl}
                      >
                        {copiedUrl ? '已复制链接' : '复制登录链接'}
                      </Button>
                    </div>
                  </div>

                  <form className="antigravity-oauth-code-form" onSubmit={event => void handleSubmitCode(event)}>
                    <label htmlFor={codeInputId} className="antigravity-oauth-step-label">
                      第 2 步：粘贴回调代码或完整回调链接
                    </label>
                    <div className="antigravity-oauth-code-row">
                      <input
                        id={codeInputId}
                        type="text"
                        value={callbackInput}
                        autoComplete="off"
                        spellCheck={false}
                        autoCapitalize="off"
                        placeholder="回调代码或 https://antigravity.google/oauth-callback?…"
                        disabled={!connected || oauthBusy}
                        onChange={event => {
                          setCallbackInput(event.target.value);
                          setOauthError('');
                        }}
                      />
                      <Button
                        type="submit"
                        size="sm"
                        variant="primary"
                        busy={oauthBusy}
                        disabled={!connected || oauthBusy || !callbackInput.trim()}
                      >
                        完成登录
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="quiet"
                        disabled={!connected || oauthBusy}
                        onClick={() => void handleCancelOAuth()}
                      >
                        取消
                      </Button>
                    </div>
                  </form>
                </div>
              )}

              {phase === 'verifying' && (
                <div className="antigravity-oauth-progress">
                  <InlineLoading>正在验证授权…</InlineLoading>
                  <Button
                    size="sm"
                    variant="quiet"
                    disabled={!connected || oauthBusy}
                    onClick={() => void handleCancelOAuth()}
                  >
                    取消
                  </Button>
                </div>
              )}

              {phase === 'succeeded' && (
                <div className="antigravity-oauth-succeeded">
                  <span className="antigravity-oauth-success-badge" role="status">
                    <CheckCircle2 size={14} aria-hidden="true" />
                    <span>已通过 Google 官方账号登录</span>
                  </span>
                  <div className="antigravity-oauth-secondary-links">
                    <TextButton
                      disabled={!connected || oauthBusy}
                      onClick={() => void handleStartOAuth()}
                    >
                      重新登录
                    </TextButton>
                    <TextButton
                      disabled={!connected || terminalOpening}
                      onClick={() => void openGoogleLoginTerminal()}
                    >
                      在终端中登录
                    </TextButton>
                  </div>
                </div>
              )}

              {(phase === 'idle' || phase === 'failed' || phase === 'cancelled') && (
                <div className="antigravity-oauth-idle">
                  {phase === 'failed' && (
                    <ErrorNotice
                      tone="warning"
                      compact
                      role="alert"
                      summary="Google 账号登录没有完成，请重试。"
                      detail={oauth?.message}
                    />
                  )}
                  {phase === 'cancelled' && (
                    <p className="choice-help">已取消登录。</p>
                  )}
                  <div className="antigravity-oauth-action-row">
                    <Button
                      size="sm"
                      variant="primary"
                      icon={<LogIn size={14} />}
                      busy={oauthBusy}
                      disabled={!connected || oauthBusy}
                      onClick={() => void handleStartOAuth()}
                    >
                      使用 Google 账号登录
                    </Button>
                    <TextButton
                      disabled={!connected || terminalOpening}
                      onClick={() => void openGoogleLoginTerminal()}
                    >
                      {terminalOpening ? '正在打开终端…' : '在终端中登录'}
                    </TextButton>
                  </div>
                </div>
              )}

              {oauthError && (
                <ErrorNotice
                  tone="warning"
                  compact
                  role="alert"
                  summary={OAUTH_HINTS.has(oauthError) ? oauthError : '登录操作没有完成，请重试。'}
                  detail={OAUTH_HINTS.has(oauthError) ? undefined : oauthError}
                />
              )}

              {(oauthError === BROWSER_HINT || oauthError === CLIPBOARD_HINT) && oauth?.authorization_url && (
                <div className="antigravity-oauth-fallback-url">
                  <span className="choice-help">可手动选中并复制以下登录链接：</span>
                  <code className="agent-live-code">{oauth.authorization_url}</code>
                </div>
              )}

              {terminalMessage && (terminalMessage.tone === 'error' ? (
                <ErrorNotice
                  tone="warning"
                  compact
                  role="alert"
                  summary={terminalMessage.summary ?? '登录终端没有打开，请在终端运行 agy acp --login。'}
                  detail={terminalMessage.text}
                />
              ) : (
                <Notice tone="info" compact role="status">
                  {terminalMessage.text}
                </Notice>
              ))}
            </div>
          ) : (
            <div className="antigravity-local-summary" aria-label="本机配置摘要">
              <dl className="settings-facts antigravity-local-facts">
                <div>
                  <dt>配置来源</dt>
                  <dd>{localSourceLabel}</dd>
                </div>
                <div>
                  <dt>API 地址</dt>
                  <dd><code className="agent-live-code" title={localEndpointLabel}>{localEndpointLabel}</code></dd>
                </div>
                <div>
                  <dt>默认模型</dt>
                  <dd>
                    {view.local_config.model ? (
                      <code className="agent-live-code" title={view.local_config.model}>{view.local_config.model}</code>
                    ) : (
                      <span>未指定 · 已发现 <span className="tabular-nums">{view.local_config.models}</span> 个模型</span>
                    )}
                    {view.local_config.model && (
                      <span className="choice-help tabular-nums"> · 共 {view.local_config.models} 个模型</span>
                    )}
                  </dd>
                </div>
                <div>
                  <dt>API 密钥</dt>
                  <dd className="antigravity-local-key">
                    <Lock size={14} aria-hidden="true" />
                    {view.local_config.key_mask ? (
                      <code className="agent-live-mask">{view.local_config.key_mask}</code>
                    ) : (
                      <span>{view.local_config.source === 'none' ? '未检测到密钥' : '由环境变量或本机文件提供（隐藏）'}</span>
                    )}
                  </dd>
                </div>
              </dl>
              {view.local_config.source === 'none' && (
                <Notice tone="info" compact>
                  未检测到本机配置，可切换到上方“Google 账号登录”。
                </Notice>
              )}
            </div>
          )}

          <WriteStatus
            write={write}
            hint={write.error?.code === 'version_conflict' ? (
              <Button
                size="sm"
                className="settings-inline-actions"
                onClick={() => {
                  write.clear();
                  setReloadTick(value => value + 1);
                }}
              >
                刷新最新状态
              </Button>
            ) : undefined}
          />
        </>
      )}
    </section>
  );
}
