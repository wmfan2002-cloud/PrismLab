import { useEffect, useState } from 'react';
import { ArrowUpRight } from 'lucide-react';
import { ApiError, asApiError, type ApiClient } from '../api';
import { Button, InlineLoading, Modal, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import MaterialPreview from '../materials/MaterialPreview';
import type { MaterialRef, MaterialView } from '../materials/types';
import { useLatest } from '../chat/useCommand';
import { isEvidenceAnchorStale } from './PdfEvidenceChip';
import { observeMaterialMeta } from './readerEvidence';
import { evidenceKey, evidenceLocationLabel, type MaterialEvidenceRef } from './types';

const OTHER_CONVERSATION = '此引用属于另一条对话，请在其所属对话中查看。';

/** Only a successful server resolution enables source navigation; neither a rendered quote nor its title is proof. */
export default function EvidenceSourceDialog({ api, projectId, reference, connected, onClose, onFailure, onOpenMaterial }: {
  api: ApiClient; projectId: string; reference: MaterialEvidenceRef; connected: boolean;
  onClose: () => void; onFailure: (error: ApiError) => void; onOpenMaterial?: (value: MaterialRef) => void;
}) {
  const key = evidenceKey(reference); const failure = useLatest(onFailure);
  const [revision, setRevision] = useState(0); const [read, setRead] = useState<{ key: string; material?: MaterialView; text?: string; error?: string } | null>(null);
  useEffect(() => {
    if (!connected) return;
    const controller = new AbortController(); let active = true; setRead(null);
    if (reference.owner.project_id !== projectId || (api.conversationId && reference.owner.conversation_id !== api.conversationId)) { setRead({ key, error: OTHER_CONVERSATION }); return; }
    void Promise.all([api.material(projectId, reference.material.material_id, reference.material.version), api.resolveMaterialEvidence(projectId, reference, controller.signal)]).then(([material, resolved]) => {
      if (!active) return;
      if (material.material_id !== reference.material.material_id || material.version !== reference.material.version || evidenceKey(resolved.reference) !== key) throw new ApiError('evidence_scope_mismatch', '返回的来源与这条引用不一致，请重新核对。', 409);
      observeMaterialMeta(reference.owner, material.material_id, {
        title: material.title,
        latestVersion: material.latest_version,
      });
      setRead({ key, material, text: resolved.text });
    }).catch(error => { if (active) { const next = asApiError(error); setRead({ key, error: next.message }); failure.current(next); } });
    return () => { active = false; controller.abort(); };
  }, [api, projectId, key, connected, revision, failure, reference]);
  const current = read?.key === key ? read : null;
  const stale = current?.material
    ? isEvidenceAnchorStale({
        materialVersion: reference.material.version,
        currentMaterialVersion: current.material.latest_version,
      })
    : false;
  return <Modal title={current?.material?.title ?? '引用来源'} className="evidence-source-dialog" onClose={onClose}>
    <div className="modal-body">
      <div className="evidence-source-actions">
        <span className="evidence-location">{evidenceLocationLabel(reference)}</span>
        {stale && current?.material && (
          <span
            className="pdf-evidence-chip-stale"
            title={`证据来自 v${reference.material.version}，资料当前为 v${current.material.latest_version}`}
          >
            基于旧版 v{reference.material.version}（最新 v{current.material.latest_version}）
          </span>
        )}
        {current?.material && onOpenMaterial && <Button size="sm" icon={<ArrowUpRight size={14}/>} onClick={() => { onOpenMaterial(reference.material); onClose(); }}>打开此资料版本</Button>}
      </div>
      {!connected && <Notice compact tone="warning">连接恢复后才能核对引用来源。</Notice>}
      {connected && !current && <InlineLoading>正在核对这个版本的原文…</InlineLoading>}
      {current?.error && <ErrorNotice tone="error" role="alert" summary={current.error === OTHER_CONVERSATION ? OTHER_CONVERSATION : '来源核对失败，请重试。'} detail={current.error}><Button size="sm" disabled={!connected} onClick={() => setRevision(value => value + 1)}>重新核对来源</Button></ErrorNotice>}
      {current?.material && <><pre className="evidence-resolved-text" tabIndex={0} aria-label="已核对引用原文">{current.text || '（无可提取文字）'}</pre><MaterialPreview api={api} projectId={projectId} material={current.material} connected={connected} onFailure={onFailure} evidenceTarget={reference}/></>}
    </div>
  </Modal>;
}
