import { useMemo, useRef, useState } from 'react';
import { Button, Field, Modal, ModalFooter, Notice } from '../ui';
import { composingKey } from '../chat/ComposerSelectors';
import { previewChannelModels } from './channelModels';
import type { ChannelModel } from './types';

const STATUS = { new: '新增', duplicate: '重复', invalid: '错误' } as const;

export default function ChannelModelBatch({ models, privateKey, disabled, onClose, onConfirm }: {
  models: ChannelModel[]; privateKey: string; disabled: boolean; onClose: () => void; onConfirm: (models: ChannelModel[]) => void;
}) {
  const [text, setText] = useState(''); const composing = useRef(false);
  const preview = useMemo(() => previewChannelModels(text, models, privateKey), [text, models, privateKey]);
  const ready = !disabled && !preview.errors && preview.additions.length > 0;
  const counts = [['new', preview.additions.length], ['duplicate', preview.duplicates], ['invalid', preview.errors]] as const;
  return <Modal title="批量添加模型" onClose={onClose} closeDisabled={disabled} className="channel-model-batch-modal">
    <div className="modal-body channel-model-batch-body" onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}>
      <Field label="模型 ID · 每行一个">
        <textarea data-autofocus rows={6} value={text} disabled={disabled} spellCheck={false} autoComplete="off" placeholder={'provider/model-one\nprovider/model-two'} onChange={event => setText(event.target.value)} onKeyDown={event => { if (composingKey(event, composing.current)) return; if (event.key === 'Enter') event.stopPropagation(); }}/>
      </Field>
      <div className="channel-model-batch-summary"><div className="channel-model-batch-counts" role="status">{counts.map(([status, count]) => <span key={status} data-status={status} data-empty={count === 0 || undefined}>{STATUS[status]} <strong>{count}</strong></span>)}</div></div>
      {preview.limitProblem && <Notice tone="error" compact>{preview.limitProblem}</Notice>}
      {preview.entries.length > 0 && <ol className="channel-model-batch-preview" aria-label="批量模型预览">{preview.entries.map(entry => <li key={entry.line} className={entry.status === 'invalid' ? 'has-error' : undefined}>
        <span className="channel-model-line">{entry.line}</span><span><code>{entry.sensitive ? '含密钥的内容已隐藏' : entry.id}</code>{entry.reason && <small>{entry.reason}</small>}</span><span className="channel-model-batch-state" data-status={entry.status}>{STATUS[entry.status]}</span>
      </li>)}</ol>}
      {preview.errors > 0 && <p className="settings-field-error" role="alert">请修正全部错误后再加入。</p>}
    </div>
    <ModalFooter><Button onClick={onClose} disabled={disabled}>取消</Button><Button variant="primary" disabled={!ready} onClick={() => { if (ready) onConfirm(preview.additions); }}>加入 {preview.additions.length} 个模型</Button></ModalFooter>
  </Modal>;
}
