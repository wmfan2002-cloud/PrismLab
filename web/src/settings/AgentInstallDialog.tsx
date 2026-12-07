import { useEffect, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { ApiClient, asApiError } from '../api';
import { Button, Modal, ModalFooter, Notice, StatusChip } from '../ui';
import AgentInstallGuides from './AgentInstallGuides';
import { ErrorNotice } from './ErrorNotice';
import { currentPlatform, INTEGRATION } from './labels';
import type { AgentEntry } from './types';

const MISSING_GUIDE = '目录中没有此 Agent 的安装指引，请重新读取或返回配置。';

/** Installation help beside the current draft. Metadata reads neither install nor authorize an Agent. */
export default function AgentInstallDialog({ api, runtime, name, connected, found, blocked = false, checking = false, detectionError, reason, onRecheck, onClose }: {
  api: ApiClient; runtime: string; name: string; connected: boolean; found: boolean; checking?: boolean;
  blocked?: boolean; detectionError?: string; reason?: string | null; onRecheck?: () => void; onClose: () => void;
}) {
  const [agent, setAgent] = useState<AgentEntry | null>(null); const [loading, setLoading] = useState(true); const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0); const [platform, setPlatform] = useState(currentPlatform);
  useEffect(() => {
    let live = true; setLoading(connected); setError('');
    if (!connected) return;
    void api.agentCatalog().then(catalog => {
      if (!live) return;
      const item = catalog.agents.find(item => item.id === runtime);
      setAgent(item ?? null); if (!item) setError(MISSING_GUIDE);
    }).catch(failure => { if (live) setError(asApiError(failure).message); }).finally(() => { if (live) setLoading(false); });
    return () => { live = false; };
  }, [api, runtime, connected, attempt]);
  const detected = found && !checking && !detectionError && connected;
  const ready = detected && !blocked;
  return <Modal title={`${name} · 安装指引`} onClose={onClose} className="agent-install-dialog">
    <div className="modal-body">
      <div className="agent-install-state" role="status"><StatusChip tone={detected ? 'green' : 'muted'}>{checking ? '正在检测…' : detected ? '已检测到入口' : '尚未确认可用入口'}</StatusChip>{agent && <span>{INTEGRATION[agent.integration_status]}</span>}</div>
      {/* Service text (detection failures, not-ready reasons, catalog failures) stays in 「详情」; the visible line is local. */}
      {detectionError ? <ErrorNotice compact role="alert" summary="入口检测没有完成，请重新检测。" detail={detectionError}/>
        : !ready && reason && <ErrorNotice tone="info" compact role="status" summary={detected ? '已找到入口，但暂不能在 Lab 中启动。' : '请按下方指引安装，完成后重新检测。'} detail={reason}/>}
      {!connected && <Notice tone="warning" compact role="status">本地服务未连接，恢复连接后可重新读取和检测。</Notice>}
      {loading && !agent && <p className="choice-help" role="status">正在读取安装指引…</p>}
      {error && <ErrorNotice compact role="alert" summary={error === MISSING_GUIDE ? MISSING_GUIDE : '没有读取到安装指引，请重新读取。'} detail={error}
        action={<Button size="sm" variant="quiet" disabled={!connected || loading} onClick={() => setAttempt(value => value + 1)}>重新读取指引</Button>}/>}
      {agent && <><AgentInstallGuides guides={agent.install_guides} platform={platform} onPlatform={setPlatform}/>{agent.notices?.map(notice => <Notice tone="info" compact key={notice.code}>{notice.message}</Notice>)}</>}
    </div>
    <ModalFooter>
      {onRecheck && <Button icon={<RefreshCw size={14}/>} disabled={!connected || checking} busy={checking} onClick={onRecheck}>重新检测</Button>}
      <Button data-autofocus variant={ready ? 'primary' : 'secondary'} onClick={onClose}>{ready ? '继续配置' : '返回配置'}</Button>
    </ModalFooter>
  </Modal>;
}
